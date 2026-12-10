//! `history.sqlite3`: one connection on one thread (docs/adr/0003-storage.md).

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use domain::{
    BatteryFacts, BatteryId, ChargeState, Event, EventKind, Fingerprint, Sample, Timestamp, Trigger,
};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, params};

/// Schema versions in order; `PRAGMA user_version` counts how many have been applied.
const MIGRATIONS: &[&str] = &[include_str!("schema/1.sql")];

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
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty() && self.events.is_empty()
    }
}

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
        };
        let error = db.write(&batch).unwrap_err();
        assert!(error.is_refused_data(), "{error}");
        let too_long = Batch {
            samples: Vec::new(),
            events: vec![Event {
                detail: Some("x".repeat(65)),
                ..event(1, EventKind::SchemeChanged)
            }],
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
        })
        .unwrap();
        db.write(&Batch {
            samples: vec![(id, later)],
            events: Vec::new(),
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
}
