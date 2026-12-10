//! `history.sqlite3`: one connection on one thread (docs/adr/0003-storage.md).

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use domain::{
    AppTotal, AppUsage, BatteryFacts, BatteryId, ChargeState, Event, EventKind, Fingerprint,
    Program, Sample, Timestamp, Trigger,
};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, params};

/// Schema versions in order; `PRAGMA user_version` counts how many have been applied.
const MIGRATIONS: &[&str] = &[include_str!("schema/1.sql"), include_str!("schema/2.sql")];

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("cannot open {}: {error}", path.display())]
    Open {
        path: PathBuf,
        error: rusqlite::Error,
    },
    #[error(
        "{} is damaged or is not a database. Move it out of the data folder to start a new \
         history",
        path.display()
    )]
    Damaged { path: PathBuf },
    #[error(
        "{} was written by a newer version of Litebrisk Battery (schema {found}; this version \
         knows up to {known}). Install the newer version",
        path.display()
    )]
    NewerSchema {
        path: PathBuf,
        found: i64,
        known: i64,
    },
    #[error("the history could not be saved: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the history database has stopped")]
    Stopped,
}

impl DbError {
    /// A short name for the kind of failure, for the log: no paths, no messages.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Open { .. } => "open",
            Self::Damaged { .. } => "damaged",
            Self::NewerSchema { .. } => "newer-schema",
            Self::Sqlite(_) => "sqlite",
            Self::Stopped => "stopped",
        }
    }

    /// The data itself is what the database refused, so writing it again will fail again.
    pub fn is_refused_data(&self) -> bool {
        matches!(
            self,
            Self::Sqlite(e) if e.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
        )
    }
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// The history database. Cheap to share: every call queues a job for the database thread
/// and waits for its answer, so call it from a worker thread, never from the UI thread.
#[derive(Debug, Clone)]
pub struct Db {
    jobs: mpsc::Sender<Job>,
}

/// A battery's row, and whether this call created it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registered {
    pub id: BatteryId,
    pub new: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBattery {
    pub id: BatteryId,
    pub fingerprint: Fingerprint,
    pub facts: BatteryFacts,
    pub first_seen: Timestamp,
    pub last_seen: Timestamp,
}

/// Readings and events written in one transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub samples: Vec<(BatteryId, Sample)>,
    pub events: Vec<Event>,
    pub usage: Vec<AppUsage>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty() && self.events.is_empty() && self.usage.is_empty()
    }
}

/// The last reading of a battery in one interval of a chart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChargePoint {
    pub battery: BatteryId,
    /// The interval's number: its start divided by the interval's length.
    pub bucket: i64,
    pub remaining: u32,
    pub full: u32,
    pub on_ac: bool,
}

/// How long programs' work is kept (docs/adr/0004-app-usage.md).
pub const USAGE_KEPT: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);

impl Db {
    /// Opens or creates the database and brings its schema up to date, on the database
    /// thread. Blocks until that is done.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (opened, result) = mpsc::sync_channel(1);
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("database".into())
            .spawn(move || {
                let mut conn = match open(&path) {
                    Ok(conn) => {
                        let _ = opened.send(Ok(()));
                        conn
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                // Ends when every `Db` is dropped, after the jobs already queued.
                while let Ok(job) = queue.recv() {
                    job(&mut conn);
                }
            })
            .map_err(|_| DbError::Stopped)?;
        result.recv().map_err(|_| DbError::Stopped)??;
        Ok(Self { jobs })
    }

    /// Runs `f` on the database thread and waits for its result.
    fn call<R, F>(&self, f: F) -> Result<R, DbError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, DbError> + Send + 'static,
    {
        let (reply, answer) = mpsc::sync_channel(1);
        self.jobs
            .send(Box::new(move |conn| {
                let _ = reply.send(f(conn));
            }))
            .map_err(|_| DbError::Stopped)?;
        answer.recv().map_err(|_| DbError::Stopped)?
    }

    /// Finds the battery with this fingerprint or adds it, and moves its last-seen time
    /// forward to `seen`.
    pub fn register(
        &self,
        facts: &BatteryFacts,
        fingerprint: Fingerprint,
        seen: Timestamp,
    ) -> Result<Registered, DbError> {
        let facts = facts.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let hex = fingerprint.to_hex();
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT id FROM batteries WHERE fingerprint = ?1",
                    [&hex],
                    |r| r.get(0),
                )
                .optional()?;
            let registered = match existing {
                Some(id) => {
                    tx.execute(
                        "UPDATE batteries SET last_seen_ms = max(last_seen_ms, ?2) WHERE id = ?1",
                        params![id, seen.unix_ms()],
                    )?;
                    Registered {
                        id: BatteryId(id),
                        new: false,
                    }
                }
                None => {
                    tx.execute(
                        "INSERT INTO batteries (fingerprint, manufacturer, device_name, chemistry,
                             relative, designed_capacity, first_seen_ms, last_seen_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                        params![
                            hex,
                            facts.manufacturer,
                            facts.device_name,
                            facts.chemistry,
                            facts.relative,
                            facts.designed_capacity,
                            seen.unix_ms(),
                        ],
                    )?;
                    Registered {
                        id: BatteryId(tx.last_insert_rowid()),
                        new: true,
                    }
                }
            };
            tx.commit()?;
            Ok(registered)
        })
    }

    /// Writes the batch in one transaction: all of it or none of it. A reading at the same
    /// millisecond as one already stored for that battery is skipped; that happens only
    /// when the clock was set back.
    pub fn write(&self, batch: &Batch) -> Result<(), DbError> {
        if batch.is_empty() {
            return Ok(());
        }
        let batch = batch.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            {
                let mut insert_sample = tx.prepare_cached(
                    "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state,
                         remaining, full_charged, rate, voltage_mv, cycle_count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT (battery_id, at_ms) DO NOTHING",
                )?;
                let mut seen = tx.prepare_cached(
                    "UPDATE batteries SET last_seen_ms = max(last_seen_ms, ?2) WHERE id = ?1",
                )?;
                for (battery, s) in &batch.samples {
                    insert_sample.execute(params![
                        battery.0,
                        s.at.unix_ms(),
                        trigger_name(s.trigger),
                        s.power_online,
                        state_name(s.state),
                        s.remaining,
                        s.full_charged,
                        s.rate,
                        s.voltage_mv,
                        s.cycle_count,
                    ])?;
                    seen.execute(params![battery.0, s.at.unix_ms()])?;
                }
                let mut insert_event = tx.prepare_cached(
                    "INSERT INTO events (at_ms, kind, battery_id, detail) VALUES (?1, ?2, ?3, ?4)",
                )?;
                for e in &batch.events {
                    insert_event.execute(params![
                        e.at.unix_ms(),
                        event_name(e.kind),
                        e.battery.map(|b| b.0),
                        e.detail,
                    ])?;
                }
                let mut insert_usage = tx.prepare_cached(
                    "INSERT INTO app_usage (at_ms, span_ms, program, cpu_ms, gpu_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (at_ms, program) DO NOTHING",
                )?;
                for u in &batch.usage {
                    insert_usage.execute(params![
                        u.at.unix_ms(),
                        u.span_ms,
                        u.program.key(),
                        u.cpu_ms,
                        u.gpu_ms,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Every battery ever seen, oldest first.
    pub fn batteries(&self) -> Result<Vec<StoredBattery>, DbError> {
        self.call(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id, fingerprint, manufacturer, device_name, chemistry, relative,
                     designed_capacity, first_seen_ms, last_seen_ms
                 FROM batteries ORDER BY first_seen_ms, id",
            )?;
            let rows = stmt.query_map([], battery_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// A battery's readings from `from` up to, not including, `to`, oldest first, at most
    /// `limit` of them.
    pub fn samples(
        &self,
        battery: BatteryId,
        from: Timestamp,
        to: Timestamp,
        limit: usize,
    ) -> Result<Vec<Sample>, DbError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.call(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT at_ms, trigger, power_online, state, remaining, full_charged, rate,
                     voltage_mv, cycle_count
                 FROM samples WHERE battery_id = ?1 AND at_ms >= ?2 AND at_ms < ?3
                 ORDER BY at_ms LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![battery.0, from.unix_ms(), to.unix_ms(), limit],
                sample_row,
            )?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Events from `from` up to, not including, `to`, in the order they happened, at most
    /// `limit` of them.
    pub fn events(
        &self,
        from: Timestamp,
        to: Timestamp,
        limit: usize,
    ) -> Result<Vec<Event>, DbError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.call(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT at_ms, kind, battery_id, detail FROM events
                 WHERE at_ms >= ?1 AND at_ms < ?2 ORDER BY at_ms, id LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![from.unix_ms(), to.unix_ms(), limit], event_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

impl Db {
    /// For each battery and each `bucket` long interval from `from` up to `to`, the last
    /// reading with a charge in it. At most one row per battery and interval, so a day of
    /// readings every 2 s comes back as a few hundred rows.
    pub fn charge_points(
        &self,
        from: Timestamp,
        to: Timestamp,
        bucket: Duration,
    ) -> Result<Vec<ChargePoint>, DbError> {
        let bucket = i64::try_from(bucket.as_millis()).unwrap_or(i64::MAX).max(1);
        self.call(move |conn| {
            // SQLite takes the bare columns from the row that has the max().
            let mut stmt = conn.prepare_cached(
                "SELECT battery_id, at_ms / ?3 AS k, max(at_ms), remaining, full_charged,
                     power_online
                 FROM samples
                 WHERE at_ms >= ?1 AND at_ms < ?2 AND remaining IS NOT NULL
                     AND full_charged > 0
                 GROUP BY battery_id, k ORDER BY k, battery_id",
            )?;
            let rows = stmt.query_map(params![from.unix_ms(), to.unix_ms(), bucket], |r| {
                Ok(ChargePoint {
                    battery: BatteryId(r.get(0)?),
                    bucket: r.get(1)?,
                    remaining: r.get(3)?,
                    full: r.get(4)?,
                    on_ac: r.get(5)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Programs' work from `from` up to, not including, `to`, the most first, at most
    /// `limit` of them.
    pub fn app_totals(
        &self,
        from: Timestamp,
        to: Timestamp,
        limit: usize,
    ) -> Result<Vec<AppTotal>, DbError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.call(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT program, sum(cpu_ms), sum(coalesce(gpu_ms, 0)) FROM app_usage
                 WHERE at_ms >= ?1 AND at_ms < ?2 GROUP BY program
                 ORDER BY sum(cpu_ms) + sum(coalesce(gpu_ms, 0)) DESC, program LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![from.unix_ms(), to.unix_ms(), limit], |row| {
                let key: String = row.get(0)?;
                Ok(AppTotal {
                    program: Program::from_key(&key).ok_or_else(|| unknown_text(0, "program"))?,
                    cpu_ms: row.get::<_, i64>(1)?.max(0) as u64,
                    gpu_ms: row.get::<_, i64>(2)?.max(0) as u64,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// How long programs' work was recorded from `from` up to `to`: the time on battery
    /// that the totals cover.
    pub fn usage_span(&self, from: Timestamp, to: Timestamp) -> Result<u64, DbError> {
        self.call(move |conn| {
            let ms: Option<i64> = conn
                .prepare_cached(
                    "SELECT sum(span_ms) FROM
                     (SELECT DISTINCT at_ms, span_ms FROM app_usage WHERE at_ms >= ?1 AND at_ms < ?2)",
                )?
                .query_row(params![from.unix_ms(), to.unix_ms()], |r| r.get(0))?;
            Ok(ms.unwrap_or(0).max(0) as u64)
        })
    }

    /// Energy the batteries gave on battery power from `from` up to `to`, in mWh: the drops
    /// in remaining capacity between readings, rises (a recalibration) not subtracted.
    pub fn discharged(&self, from: Timestamp, to: Timestamp) -> Result<u64, DbError> {
        self.call(move |conn| {
            let mwh: Option<i64> = conn
                .prepare_cached(
                    "SELECT sum(drop_mwh) FROM (
                         SELECT lag(remaining) OVER (PARTITION BY battery_id ORDER BY at_ms)
                                - remaining AS drop_mwh, power_online
                         FROM samples s JOIN batteries b ON b.id = s.battery_id
                         WHERE b.relative = 0 AND at_ms >= ?1 AND at_ms < ?2)
                     WHERE drop_mwh > 0 AND power_online = 0",
                )?
                .query_row(params![from.unix_ms(), to.unix_ms()], |r| r.get(0))?;
            Ok(mwh.unwrap_or(0).max(0) as u64)
        })
    }

    /// Deletes programs' work recorded before `before`; returns how many rows went.
    pub fn forget_usage_before(&self, before: Timestamp) -> Result<usize, DbError> {
        self.call(move |conn| {
            Ok(conn
                .prepare_cached("DELETE FROM app_usage WHERE at_ms < ?1")?
                .execute(params![before.unix_ms()])?)
        })
    }

    /// Deletes every record of programs' work, for the Storage view.
    pub fn forget_all_usage(&self) -> Result<(), DbError> {
        self.call(|conn| {
            conn.execute("DELETE FROM app_usage", [])?;
            Ok(())
        })
    }

    /// The programs the user asked not to be told about.
    pub fn ignored_programs(&self) -> Result<Vec<Program>, DbError> {
        self.call(|conn| {
            let mut stmt =
                conn.prepare_cached("SELECT program FROM ignored_programs ORDER BY program")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows
                .filter_map(Result::ok)
                .filter_map(|k| Program::from_key(&k))
                .collect())
        })
    }

    /// When the user was last told about each program, for those told about since `since`.
    pub fn notified_since(&self, since: Timestamp) -> Result<Vec<(Program, Timestamp)>, DbError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT program, at_ms FROM notified_programs WHERE at_ms >= ?1 ORDER BY program",
            )?;
            let rows = stmt.query_map(params![since.unix_ms()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            Ok(rows
                .filter_map(Result::ok)
                .filter_map(|(k, at)| Some((Program::from_key(&k)?, Timestamp::from_unix_ms(at))))
                .collect())
        })
    }

    pub fn set_notified(&self, program: &Program, at: Timestamp) -> Result<(), DbError> {
        let key = program.key().to_owned();
        self.call(move |conn| {
            conn.prepare_cached(
                "INSERT INTO notified_programs (program, at_ms) VALUES (?1, ?2)
                 ON CONFLICT (program) DO UPDATE SET at_ms = excluded.at_ms",
            )?
            .execute(params![key, at.unix_ms()])?;
            Ok(())
        })
    }

    pub fn set_ignored(&self, program: &Program, ignored: bool) -> Result<(), DbError> {
        let key = program.key().to_owned();
        self.call(move |conn| {
            if ignored {
                conn.prepare_cached(
                    "INSERT INTO ignored_programs (program) VALUES (?1) ON CONFLICT DO NOTHING",
                )?
                .execute(params![key])?;
            } else {
                conn.prepare_cached("DELETE FROM ignored_programs WHERE program = ?1")?
                    .execute(params![key])?;
            }
            Ok(())
        })
    }
}

fn battery_row(row: &Row<'_>) -> rusqlite::Result<StoredBattery> {
    let hex: String = row.get(1)?;
    Ok(StoredBattery {
        id: BatteryId(row.get(0)?),
        fingerprint: Fingerprint::from_hex(&hex).ok_or_else(|| unknown_text(1, "fingerprint"))?,
        facts: BatteryFacts {
            manufacturer: row.get(2)?,
            device_name: row.get(3)?,
            chemistry: row.get(4)?,
            relative: row.get(5)?,
            designed_capacity: row.get(6)?,
        },
        first_seen: Timestamp::from_unix_ms(row.get(7)?),
        last_seen: Timestamp::from_unix_ms(row.get(8)?),
    })
}

fn sample_row(row: &Row<'_>) -> rusqlite::Result<Sample> {
    let trigger: String = row.get(1)?;
    let state: String = row.get(3)?;
    Ok(Sample {
        at: Timestamp::from_unix_ms(row.get(0)?),
        trigger: parse_trigger(&trigger).ok_or_else(|| unknown_text(1, "trigger"))?,
        power_online: row.get(2)?,
        state: parse_state(&state).ok_or_else(|| unknown_text(3, "state"))?,
        remaining: row.get(4)?,
        full_charged: row.get(5)?,
        rate: row.get(6)?,
        voltage_mv: row.get(7)?,
        cycle_count: row.get(8)?,
    })
}

fn event_row(row: &Row<'_>) -> rusqlite::Result<Event> {
    let kind: String = row.get(1)?;
    Ok(Event {
        at: Timestamp::from_unix_ms(row.get(0)?),
        kind: parse_event(&kind).ok_or_else(|| unknown_text(1, "event kind"))?,
        battery: row.get::<_, Option<i64>>(2)?.map(BatteryId),
        detail: row.get(3)?,
    })
}

fn unknown_text(column: usize, what: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        rusqlite::types::Type::Text,
        format!("unknown {what}").into(),
    )
}

// The names stored in the database. Each `match` is exhaustive, so a new variant does not
// compile until it has a name; the schema's CHECK lists must gain it in a migration.

fn trigger_name(t: Trigger) -> &'static str {
    match t {
        Trigger::Start => "start",
        Trigger::Wait => "wait",
        Trigger::Poll => "poll",
        Trigger::Resume => "resume",
        Trigger::PowerChange => "power_change",
    }
}

fn parse_trigger(text: &str) -> Option<Trigger> {
    Some(match text {
        "start" => Trigger::Start,
        "wait" => Trigger::Wait,
        "poll" => Trigger::Poll,
        "resume" => Trigger::Resume,
        "power_change" => Trigger::PowerChange,
        _ => return None,
    })
}

fn state_name(s: ChargeState) -> &'static str {
    match s {
        ChargeState::Charging => "charging",
        ChargeState::Discharging => "discharging",
        ChargeState::PluggedNotCharging => "plugged_not_charging",
        ChargeState::Full => "full",
        ChargeState::Unknown => "unknown",
    }
}

fn parse_state(text: &str) -> Option<ChargeState> {
    Some(match text {
        "charging" => ChargeState::Charging,
        "discharging" => ChargeState::Discharging,
        "plugged_not_charging" => ChargeState::PluggedNotCharging,
        "full" => ChargeState::Full,
        "unknown" => ChargeState::Unknown,
        _ => return None,
    })
}

fn event_name(k: EventKind) -> &'static str {
    match k {
        EventKind::Started => "started",
        EventKind::Stopped => "stopped",
        EventKind::Suspend => "suspend",
        EventKind::Resume => "resume",
        EventKind::OnAc => "on_ac",
        EventKind::OnBattery => "on_battery",
        EventKind::SaverOn => "saver_on",
        EventKind::SaverOff => "saver_off",
        EventKind::BatteryAdded => "battery_added",
        EventKind::BatteryRemoved => "battery_removed",
        EventKind::SchemeChanged => "scheme_changed",
        EventKind::SamplesDropped => "samples_dropped",
    }
}

fn parse_event(text: &str) -> Option<EventKind> {
    Some(match text {
        "started" => EventKind::Started,
        "stopped" => EventKind::Stopped,
        "suspend" => EventKind::Suspend,
        "resume" => EventKind::Resume,
        "on_ac" => EventKind::OnAc,
        "on_battery" => EventKind::OnBattery,
        "saver_on" => EventKind::SaverOn,
        "saver_off" => EventKind::SaverOff,
        "battery_added" => EventKind::BatteryAdded,
        "battery_removed" => EventKind::BatteryRemoved,
        "scheme_changed" => EventKind::SchemeChanged,
        "samples_dropped" => EventKind::SamplesDropped,
        _ => return None,
    })
}

fn open(path: &Path) -> Result<Connection, DbError> {
    let open_error = |error| DbError::Open {
        path: path.to_path_buf(),
        error,
    };
    let mut conn = Connection::open(path).map_err(open_error)?;
    let damaged = |error: rusqlite::Error| match error.sqlite_error_code() {
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => DbError::Damaged {
            path: path.to_path_buf(),
        },
        _ => open_error(error),
    };
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(open_error)?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(damaged)?;
    let known = MIGRATIONS.len() as i64;
    if !(0..=known).contains(&version) {
        return Err(DbError::NewerSchema {
            path: path.to_path_buf(),
            found: version,
            known,
        });
    }
    let journal: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))
        .map_err(damaged)?;
    if !journal.eq_ignore_ascii_case("wal") {
        return Err(open_error(rusqlite::Error::InvalidQuery));
    }
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(open_error)?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(open_error)?;
    for (applied, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        let tx = conn.transaction().map_err(open_error)?;
        tx.execute_batch(sql).map_err(damaged)?;
        tx.pragma_update(None, "user_version", applied as i64 + 1)
            .map_err(open_error)?;
        tx.commit().map_err(open_error)?;
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn facts() -> BatteryFacts {
        BatteryFacts {
            manufacturer: Some("BYD".into()),
            device_name: Some("L22B3PG1".into()),
            chemistry: Some("LiP".into()),
            relative: false,
            designed_capacity: Some(60_000),
        }
    }

    fn sample(at: i64) -> Sample {
        Sample {
            at: Timestamp::from_unix_ms(at),
            trigger: Trigger::Wait,
            power_online: false,
            state: ChargeState::Discharging,
            remaining: Some(50_000),
            full_charged: Some(61_140),
            rate: Some(-7_500),
            voltage_mv: Some(16_100),
            cycle_count: Some(215),
        }
    }

    fn event(at: i64, kind: EventKind) -> Event {
        Event {
            at: Timestamp::from_unix_ms(at),
            kind,
            battery: None,
            detail: None,
        }
    }

    fn all() -> (Timestamp, Timestamp) {
        (
            Timestamp::from_unix_ms(i64::MIN),
            Timestamp::from_unix_ms(i64::MAX),
        )
    }

    #[test]
    fn a_new_database_gets_the_current_schema_and_reopens() {
        let dir = TestDir::new();
        let path = dir.path().join("history.sqlite3");
        drop(Db::open(&path).unwrap());
        let db = Db::open(&path).unwrap();
        assert!(db.batteries().unwrap().is_empty());
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
    }

    #[test]
    fn a_battery_is_registered_once_and_its_last_seen_only_moves_forward() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let fp = Fingerprint::of(&facts(), Some("1"), None);
        let first = db
            .register(&facts(), fp, Timestamp::from_unix_ms(1_000))
            .unwrap();
        assert!(first.new);
        let again = db
            .register(&facts(), fp, Timestamp::from_unix_ms(5_000))
            .unwrap();
        assert_eq!((again.id, again.new), (first.id, false));
        db.register(&facts(), fp, Timestamp::from_unix_ms(2_000))
            .unwrap();

        let other = Fingerprint::of(&facts(), Some("2"), None);
        let replaced = db
            .register(&facts(), other, Timestamp::from_unix_ms(6_000))
            .unwrap();
        assert!(replaced.new);
        assert_ne!(replaced.id, first.id);

        let stored = db.batteries().unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].fingerprint, fp);
        assert_eq!(stored[0].facts, facts());
        assert_eq!(stored[0].first_seen, Timestamp::from_unix_ms(1_000));
        assert_eq!(stored[0].last_seen, Timestamp::from_unix_ms(5_000));
    }

    #[test]
    fn samples_and_events_round_trip_and_read_by_range() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), None, None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let mut unknown = sample(30);
        unknown.remaining = None;
        unknown.rate = None;
        unknown.cycle_count = None;
        unknown.state = ChargeState::PluggedNotCharging;
        unknown.trigger = Trigger::PowerChange;
        let batch = Batch {
            samples: vec![(id, sample(10)), (id, sample(20)), (id, unknown)],
            events: vec![
                event(5, EventKind::Started),
                Event {
                    battery: Some(id),
                    detail: Some("381b4222-f694-41f0-9685-ff5bb260df2e".into()),
                    ..event(25, EventKind::SchemeChanged)
                },
            ],
            usage: Vec::new(),
        };
        db.write(&batch).unwrap();

        let (from, to) = all();
        assert_eq!(
            db.samples(id, from, to, 100).unwrap(),
            [sample(10), sample(20), unknown]
        );
        assert_eq!(db.events(from, to, 100).unwrap(), batch.events);
        let middle = db
            .samples(
                id,
                Timestamp::from_unix_ms(20),
                Timestamp::from_unix_ms(30),
                100,
            )
            .unwrap();
        assert_eq!(middle, [sample(20)]);
        assert_eq!(db.samples(id, from, to, 1).unwrap(), [sample(10)]);
        assert_eq!(
            db.batteries().unwrap()[0].last_seen,
            Timestamp::from_unix_ms(30)
        );
    }

    #[test]
    fn a_batch_with_a_refused_row_writes_nothing() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), None, None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let unknown_battery = BatteryId(id.0 + 1);
        let batch = Batch {
            samples: vec![(id, sample(1)), (unknown_battery, sample(2))],
            events: vec![event(1, EventKind::Started)],
            usage: Vec::new(),
        };
        let error = db.write(&batch).unwrap_err();
        assert!(error.is_refused_data(), "{error}");
        let too_long = Batch {
            samples: Vec::new(),
            events: vec![Event {
                detail: Some("x".repeat(65)),
                ..event(1, EventKind::SchemeChanged)
            }],
            usage: Vec::new(),
        };
        assert!(db.write(&too_long).unwrap_err().is_refused_data());

        let (from, to) = all();
        assert!(db.samples(id, from, to, 10).unwrap().is_empty());
        assert!(db.events(from, to, 10).unwrap().is_empty());
    }

    #[test]
    fn a_reading_at_the_same_millisecond_is_skipped_not_an_error() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), None, None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let mut later = sample(10);
        later.remaining = Some(1);
        db.write(&Batch {
            samples: vec![(id, sample(10))],
            events: Vec::new(),
            usage: Vec::new(),
        })
        .unwrap();
        db.write(&Batch {
            samples: vec![(id, later)],
            events: Vec::new(),
            usage: Vec::new(),
        })
        .unwrap();
        let (from, to) = all();
        assert_eq!(db.samples(id, from, to, 10).unwrap(), [sample(10)]);
    }

    #[test]
    fn writes_from_many_threads_all_land() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), None, None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let db = db.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let batch = Batch {
                            samples: vec![(id, sample(t * 1_000 + i))],
                            events: Vec::new(),
                            usage: Vec::new(),
                        };
                        db.write(&batch).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let (from, to) = all();
        assert_eq!(db.samples(id, from, to, 1_000).unwrap().len(), 400);
    }

    #[test]
    fn a_database_from_a_newer_version_is_left_alone() {
        let dir = TestDir::new();
        let path = dir.path().join("history.sqlite3");
        drop(Db::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            Db::open(&path),
            Err(DbError::NewerSchema { found: 99, .. })
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_file_that_is_not_a_database_is_reported_and_kept() {
        let dir = TestDir::new();
        let path = dir.path().join("history.sqlite3");
        let junk = vec![0x5A; 8192];
        std::fs::write(&path, &junk).unwrap();
        assert!(matches!(Db::open(&path), Err(DbError::Damaged { .. })));
        assert_eq!(std::fs::read(&path).unwrap(), junk);
    }

    #[test]
    fn the_schema_rejects_what_it_should() {
        let dir = TestDir::new();
        let path = dir.path().join("history.sqlite3");
        drop(Db::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO batteries (id, fingerprint, relative, first_seen_ms, last_seen_ms)
             VALUES (1, '0123456789abcdef', 0, 0, 0)",
            [],
        )
        .unwrap();
        let refused = [
            "INSERT INTO batteries (fingerprint, relative, first_seen_ms, last_seen_ms)
             VALUES ('short', 0, 0, 0)",
            "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state)
             VALUES (1, 1, 'guess', 0, 'unknown')",
            "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state)
             VALUES (1, 1, 'poll', 0, 'empty')",
            "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state, remaining)
             VALUES (1, 1, 'poll', 0, 'unknown', -1)",
            "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state, remaining)
             VALUES (1, 1, 'poll', 0, 'unknown', 'full')",
            "INSERT INTO samples (battery_id, at_ms, trigger, power_online, state, rate)
             VALUES (1, 1, 'poll', 0, 'unknown', 2147483648)",
            "INSERT INTO events (at_ms, kind) VALUES (1, 'reboot')",
        ];
        for sql in refused {
            assert!(conn.execute(sql, []).is_err(), "{sql}");
        }
    }

    #[test]
    fn every_variant_is_stored_and_read_back() {
        // Writing each variant through the database also checks it against the CHECK lists.
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("history.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), None, None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let triggers = [
            Trigger::Start,
            Trigger::Wait,
            Trigger::Poll,
            Trigger::Resume,
            Trigger::PowerChange,
        ];
        let states = [
            ChargeState::Charging,
            ChargeState::Discharging,
            ChargeState::PluggedNotCharging,
            ChargeState::Full,
            ChargeState::Unknown,
        ];
        let kinds = [
            EventKind::Started,
            EventKind::Stopped,
            EventKind::Suspend,
            EventKind::Resume,
            EventKind::OnAc,
            EventKind::OnBattery,
            EventKind::SaverOn,
            EventKind::SaverOff,
            EventKind::BatteryAdded,
            EventKind::BatteryRemoved,
            EventKind::SchemeChanged,
            EventKind::SamplesDropped,
        ];
        let mut batch = Batch::default();
        for (i, (trigger, state)) in triggers.iter().zip(states).enumerate() {
            let mut s = sample(i as i64);
            s.trigger = *trigger;
            s.state = state;
            batch.samples.push((id, s));
        }
        for (i, kind) in kinds.iter().enumerate() {
            batch.events.push(event(i as i64, *kind));
        }
        db.write(&batch).unwrap();
        let (from, to) = all();
        let samples: Vec<_> = db.samples(id, from, to, 100).unwrap();
        assert_eq!(
            samples,
            batch.samples.iter().map(|(_, s)| *s).collect::<Vec<_>>()
        );
        assert_eq!(db.events(from, to, 100).unwrap(), batch.events);
        assert_eq!(parse_trigger("guess"), None);
        assert_eq!(parse_state(""), None);
        assert_eq!(parse_event("STARTED"), None);
    }

    fn usage(at: i64, program: Program, cpu_ms: u32, gpu_ms: Option<u32>) -> AppUsage {
        AppUsage {
            at: Timestamp::from_unix_ms(at),
            span_ms: 60_000,
            program,
            cpu_ms,
            gpu_ms,
        }
    }

    #[test]
    fn programs_add_up_over_a_period_and_old_ones_are_forgotten() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let chrome = Program::Named("chrome.exe".into());
        let teams = Program::Named("ms-teams.exe".into());
        db.write(&Batch {
            usage: vec![
                usage(60_000, chrome.clone(), 30_000, Some(1_000)),
                usage(60_000, teams.clone(), 5_000, None),
                usage(60_000, Program::System, 2_000, None),
                usage(120_000, chrome.clone(), 40_000, Some(0)),
                usage(120_000, Program::Others, 1_000, None),
                // The same minute again, as after a clock set back: skipped.
                usage(120_000, chrome.clone(), 99_999, None),
            ],
            ..Batch::default()
        })
        .unwrap();
        let all = (
            Timestamp::from_unix_ms(0),
            Timestamp::from_unix_ms(i64::MAX),
        );
        let totals = db.app_totals(all.0, all.1, 10).unwrap();
        assert_eq!(totals[0].program, chrome);
        assert_eq!((totals[0].cpu_ms, totals[0].gpu_ms), (70_000, 1_000));
        assert_eq!(totals[1].program, teams);
        assert_eq!(totals.len(), 4);
        assert_eq!(db.app_totals(all.0, all.1, 1).unwrap().len(), 1);
        assert_eq!(db.usage_span(all.0, all.1).unwrap(), 120_000);
        assert_eq!(
            db.app_totals(Timestamp::from_unix_ms(100_000), all.1, 10)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            db.forget_usage_before(Timestamp::from_unix_ms(100_000))
                .unwrap(),
            3
        );
        assert_eq!(db.usage_span(all.0, all.1).unwrap(), 60_000);
        db.forget_all_usage().unwrap();
        assert!(db.app_totals(all.0, all.1, 10).unwrap().is_empty());
    }

    #[test]
    fn a_program_name_too_long_is_refused_whole() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let long = Program::Named("x".repeat(65));
        let e = db
            .write(&Batch {
                usage: vec![usage(1, long, 1, None)],
                ..Batch::default()
            })
            .unwrap_err();
        assert!(e.is_refused_data(), "{e}");
    }

    #[test]
    fn discharge_counts_drops_on_battery_only() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), Some("1"), None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let at = |ms: i64, remaining: u32, online: bool| {
            let mut s = sample(ms);
            s.remaining = Some(remaining);
            s.power_online = online;
            (id, s)
        };
        db.write(&Batch {
            samples: vec![
                at(1_000, 50_000, false),
                at(2_000, 49_000, false),
                // A recalibration upwards is not negative use.
                at(3_000, 49_500, false),
                at(4_000, 48_500, false),
                // Charging adds nothing.
                at(5_000, 50_000, true),
                at(6_000, 49_900, false),
            ],
            ..Batch::default()
        })
        .unwrap();
        let all = (
            Timestamp::from_unix_ms(0),
            Timestamp::from_unix_ms(i64::MAX),
        );
        assert_eq!(db.discharged(all.0, all.1).unwrap(), 2_100);
    }

    #[test]
    fn ignored_programs_are_kept_once() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let teams = Program::Named("ms-teams.exe".into());
        db.set_ignored(&teams, true).unwrap();
        db.set_ignored(&teams, true).unwrap();
        assert_eq!(db.ignored_programs().unwrap(), vec![teams.clone()]);
        db.set_ignored(&teams, false).unwrap();
        assert!(db.ignored_programs().unwrap().is_empty());
    }

    #[test]
    fn notification_times_are_kept_per_program() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let teams = Program::Named("ms-teams.exe".into());
        let code = Program::Named("code.exe".into());
        db.set_notified(&teams, Timestamp::from_unix_ms(1_000))
            .unwrap();
        db.set_notified(&teams, Timestamp::from_unix_ms(9_000))
            .unwrap();
        db.set_notified(&code, Timestamp::from_unix_ms(2_000))
            .unwrap();
        assert_eq!(
            db.notified_since(Timestamp::from_unix_ms(5_000)).unwrap(),
            vec![(teams, Timestamp::from_unix_ms(9_000))]
        );
        assert_eq!(
            db.notified_since(Timestamp::from_unix_ms(0)).unwrap().len(),
            2
        );
    }

    #[test]
    fn charge_points_keep_the_last_reading_of_each_interval() {
        let dir = TestDir::new();
        let db = Db::open(&dir.path().join("h.sqlite3")).unwrap();
        let id = db
            .register(
                &facts(),
                Fingerprint::of(&facts(), Some("1"), None),
                Timestamp::from_unix_ms(0),
            )
            .unwrap()
            .id;
        let at = |ms: i64, remaining: Option<u32>, online: bool| {
            let mut s = sample(ms);
            s.remaining = remaining;
            s.power_online = online;
            (id, s)
        };
        db.write(&Batch {
            samples: vec![
                at(1_000, Some(50_000), false),
                at(9_000, Some(49_000), false),
                at(12_000, Some(48_000), true),
                // No charge in it: left out, the interval keeps the reading before.
                at(15_000, None, true),
                at(31_000, Some(47_000), false),
            ],
            ..Batch::default()
        })
        .unwrap();
        let points = db
            .charge_points(
                Timestamp::from_unix_ms(0),
                Timestamp::from_unix_ms(40_000),
                Duration::from_secs(10),
            )
            .unwrap();
        let summary: Vec<_> = points
            .iter()
            .map(|p| (p.bucket, p.remaining, p.on_ac))
            .collect();
        assert_eq!(
            summary,
            [(0, 49_000, false), (1, 48_000, true), (3, 47_000, false)]
        );
        assert!(points.iter().all(|p| p.battery == id && p.full == 61_140));
    }
}
