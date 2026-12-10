use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use domain::{BatteryFacts, Event, EventKind, Fingerprint, Sample, Timestamp, Trigger};
use platform::notify::{PowerEvent, PowerSource};
use store::{Batch, Db, DbError, Registered};

use crate::fake::{FakeBattery, FakeClock, FakeProvider, World};
use crate::{Collector, Config, History, HistoryState, Snapshot};

/// Long enough for threads to react on a loaded machine; tests wait for conditions, not for
/// this long.
const PATIENCE: Duration = Duration::from_secs(10);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir()
            .join("litebrisk-battery-collector-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Snapshots as they arrive, and a way to wait for one.
#[derive(Default)]
struct Seen {
    snapshots: Mutex<Vec<Arc<Snapshot>>>,
    arrived: Condvar,
}

impl Seen {
    fn publish(self: &Arc<Self>) -> impl Fn(Arc<Snapshot>) + Send + 'static {
        let seen = self.clone();
        move |snapshot| {
            seen.snapshots.lock().unwrap().push(snapshot);
            seen.arrived.notify_all();
        }
    }

    fn until(&self, what: &str, test: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        let deadline = std::time::Instant::now() + PATIENCE;
        let mut snapshots = self.snapshots.lock().unwrap();
        loop {
            if let Some(found) = snapshots.iter().rev().find(|s| test(s)) {
                return found.clone();
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!left.is_zero(), "no snapshot where {what}");
            snapshots = self.arrived.wait_timeout(snapshots, left).unwrap().0;
        }
    }

    fn count(&self) -> usize {
        self.snapshots.lock().unwrap().len()
    }
}

/// A database that can be told to fail.
struct Flaky {
    db: Db,
    failing: Arc<AtomicBool>,
}

impl History for Flaky {
    fn register(
        &self,
        facts: &BatteryFacts,
        fingerprint: Fingerprint,
        seen: Timestamp,
    ) -> Result<Registered, DbError> {
        self.db.register(facts, fingerprint, seen)
    }

    fn write(&self, batch: &Batch) -> Result<(), DbError> {
        if self.failing.load(Ordering::Acquire) {
            return Err(DbError::Stopped);
        }
        self.db.write(batch)
    }

    fn forget_usage_before(&self, before: Timestamp) -> Result<(), DbError> {
        History::forget_usage_before(&self.db, before)
    }
}

fn quick() -> Config {
    Config {
        poll_every: Duration::from_millis(10),
        keep_every: Duration::from_secs(3_600),
        write_after: Duration::from_secs(3_600),
        battery_timeout: Duration::from_secs(3_600),
        fallback_every: Duration::from_millis(50),
        information_every: Duration::from_secs(3_600),
        max_unwritten: 600,
        usage_every: Duration::from_secs(3_600),
    }
}

struct Run {
    world: Arc<World>,
    seen: Arc<Seen>,
    db: Db,
    collector: Option<Collector>,
    _dir: TempDir,
}

impl Run {
    fn start(batteries: Vec<FakeBattery>, config: Config) -> Self {
        let dir = TempDir::new();
        let db = Db::open(&dir.0.join("history.sqlite3")).unwrap();
        Self::with_history(batteries, config, dir, db.clone(), Ok(Box::new(db)))
    }

    fn with_history(
        batteries: Vec<FakeBattery>,
        config: Config,
        dir: TempDir,
        db: Db,
        history: Result<Box<dyn History>, String>,
    ) -> Self {
        let world = World::new(batteries);
        let seen = Arc::new(Seen::default());
        let collector = Collector::start(
            Box::new(FakeProvider(world.clone())),
            history,
            FakeClock::new(),
            config,
            seen.publish(),
        )
        .unwrap();
        seen.until("the battery is read", |s| {
            !s.batteries.is_empty() || s.problem.is_some()
        });
        Self {
            world,
            seen,
            db,
            collector: Some(collector),
            _dir: dir,
        }
    }

    fn collector(&self) -> &Collector {
        self.collector.as_ref().unwrap()
    }

    /// Stops the collector, which writes what is pending.
    fn stop(&mut self) {
        self.collector.take();
    }

    fn samples(&self) -> Vec<Sample> {
        let all = (
            Timestamp::from_unix_ms(i64::MIN),
            Timestamp::from_unix_ms(i64::MAX),
        );
        let mut samples = Vec::new();
        for battery in self.db.batteries().unwrap() {
            samples.extend(self.db.samples(battery.id, all.0, all.1, 10_000).unwrap());
        }
        samples
    }

    fn events(&self) -> Vec<Event> {
        let all = (
            Timestamp::from_unix_ms(i64::MIN),
            Timestamp::from_unix_ms(i64::MAX),
        );
        self.db.events(all.0, all.1, 10_000).unwrap()
    }

    fn kinds(&self) -> Vec<EventKind> {
        self.events().into_iter().map(|e| e.kind).collect()
    }

    fn set_capacity(&self, capacity: u32) {
        self.world
            .update(|s| s.batteries[0].status.capacity = Some(capacity));
    }
}

#[test]
fn a_run_records_its_start_the_battery_and_its_stop() {
    let mut run = Run::start(vec![FakeBattery::new("1")], quick());
    let snapshot = run.seen.until("one battery", |s| s.batteries.len() == 1);
    let view = &snapshot.batteries[0];
    assert_eq!(view.health.map(|h| h.permille()), Some(1_019));
    assert_eq!(view.latest.remaining, Some(50_000));
    assert_eq!(snapshot.history, HistoryState::Saving);
    run.stop();

    assert_eq!(
        run.kinds(),
        [
            EventKind::Started,
            EventKind::BatteryAdded,
            EventKind::Stopped
        ]
    );
    let samples = run.samples();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].trigger, Trigger::Start);
}

#[test]
fn a_known_battery_is_not_added_again() {
    let dir = TempDir::new();
    let path = dir.0.join("history.sqlite3");
    for _ in 0..2 {
        let db = Db::open(&path).unwrap();
        let mut run = Run::with_history(
            vec![FakeBattery::new("1")],
            quick(),
            TempDir::new(),
            db.clone(),
            Ok(Box::new(db)),
        );
        run.stop();
    }
    let db = Db::open(&path).unwrap();
    let all = (
        Timestamp::from_unix_ms(i64::MIN),
        Timestamp::from_unix_ms(i64::MAX),
    );
    let added = db
        .events(all.0, all.1, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == EventKind::BatteryAdded)
        .count();
    assert_eq!(added, 1);
    assert_eq!(db.batteries().unwrap().len(), 1);
}

#[test]
fn while_hidden_a_change_wakes_the_watch_and_is_written_at_once() {
    let run = Run::start(vec![FakeBattery::new("1")], quick());
    run.set_capacity(49_000);
    run.seen.until("the new capacity", |s| {
        s.batteries[0].latest.remaining == Some(49_000)
    });
    // Written without waiting for a stop.
    let deadline = std::time::Instant::now() + PATIENCE;
    while run.samples().len() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "the reading was not written"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let samples = run.samples();
    assert_eq!(samples[1].trigger, Trigger::Wait);
    assert_eq!(samples[1].remaining, Some(49_000));
}

#[test]
fn a_change_smaller_than_the_band_does_not_wake_anything() {
    let run = Run::start(vec![FakeBattery::new("1")], quick());
    let before = run.seen.count();
    // 0.5% of 61,140 mWh is 305 mWh.
    run.set_capacity(49_800);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(run.seen.count(), before);
}

#[test]
fn while_hidden_nothing_polls() {
    let run = Run::start(vec![FakeBattery::new("1")], quick());
    std::thread::sleep(Duration::from_millis(300));
    // Polling every 10 ms would have read the battery about 30 times.
    assert!(run.world.waits() <= 2, "{} waits", run.world.waits());
    assert_eq!(run.samples().len(), 1);
    assert!(run.seen.count() <= 2, "{} snapshots", run.seen.count());
}

#[test]
fn while_visible_it_polls_but_keeps_only_changes() {
    let mut run = Run::start(vec![FakeBattery::new("1")], quick());
    run.world.notify(PowerEvent::Source(PowerSource::Battery));
    run.collector().set_visible(true);
    run.seen
        .until("a poll", |s| s.batteries[0].latest.trigger == Trigger::Poll);
    // Polls keep coming; how fast depends on the system timer and the load.
    let polls_before = run.seen.count();
    let deadline = std::time::Instant::now() + PATIENCE;
    while run.seen.count() <= polls_before + 3 {
        assert!(std::time::Instant::now() < deadline, "polling stopped");
        std::thread::sleep(Duration::from_millis(5));
    }

    run.world.update(|s| {
        let status = &mut s.batteries[0].status;
        status.power_online = true;
        status.discharging = false;
        status.charging = true;
        status.rate = Some(30_000);
    });
    run.world.notify(PowerEvent::Source(PowerSource::Ac));
    run.seen
        .until("charging", |s| s.batteries[0].latest.rate == Some(30_000));
    run.collector().set_visible(false);
    run.stop();

    let samples = run.samples();
    assert!(
        samples
            .iter()
            .all(|s| s.trigger != Trigger::Poll || s.power_online)
    );
    assert!(samples.len() <= 4, "{} samples kept", samples.len());
    assert!(samples.iter().any(|s| s.power_online));
    let kinds = run.kinds();
    assert_eq!(kinds.iter().filter(|k| **k == EventKind::OnAc).count(), 1);
    assert!(
        !kinds.contains(&EventKind::OnBattery),
        "the initial source is not an event"
    );
}

#[test]
fn suspend_stops_the_watches_and_resume_lists_the_batteries_again() {
    let mut run = Run::start(vec![FakeBattery::new("1")], quick());
    run.world.notify(PowerEvent::Suspend);
    run.world.notify(PowerEvent::Suspend);
    run.world.notify(PowerEvent::Resume);
    run.world.notify(PowerEvent::Resume);
    run.seen.until("a resume reading", |s| {
        s.batteries[0].latest.trigger == Trigger::Resume
    });
    run.stop();
    assert_eq!(
        run.kinds(),
        [
            EventKind::Started,
            EventKind::BatteryAdded,
            EventKind::Suspend,
            EventKind::Resume,
            EventKind::Stopped
        ]
    );
    assert_eq!(
        run.samples().last().map(|s| s.trigger),
        Some(Trigger::Resume)
    );
}

#[test]
fn a_replaced_battery_is_a_new_battery() {
    let mut run = Run::start(vec![FakeBattery::new("1")], quick());
    run.world.update(|s| {
        let battery = &mut s.batteries[0];
        battery.tag += 1;
        battery.serial = "2".into();
    });
    let first = run.db.batteries().unwrap()[0].id;
    run.seen.until("the new battery", |s| {
        s.batteries.len() == 1 && s.batteries[0].id != Some(first)
    });
    run.stop();
    let events = run.events();
    let removed: Vec<_> = events
        .iter()
        .filter(|e| e.kind == EventKind::BatteryRemoved)
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].battery, Some(first));
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == EventKind::BatteryAdded)
            .count(),
        2
    );
    assert_eq!(run.db.batteries().unwrap().len(), 2);
}

#[test]
fn a_removed_battery_leaves_the_snapshot() {
    let mut run = Run::start(vec![FakeBattery::new("1")], quick());
    run.world.update(|s| s.batteries[0].present = false);
    run.seen.until("no battery", |s| s.batteries.is_empty());
    run.stop();
    assert!(run.kinds().contains(&EventKind::BatteryRemoved));
}

#[test]
fn a_driver_that_ignores_waits_is_read_on_a_timer_instead_of_spinning() {
    let mut battery = FakeBattery::new("1");
    battery.ignores_waits = true;
    let run = Run::start(vec![battery], quick());
    std::thread::sleep(Duration::from_millis(400));
    // Three strikes, then one read every 50 ms: about 11. Spinning would be thousands.
    let waits = run.world.waits();
    assert!((3..=20).contains(&waits), "{waits} waits");
    run.set_capacity(40_000);
    run.seen.until("the timer read", |s| {
        s.batteries[0].latest.remaining == Some(40_000)
    });
}

#[test]
fn a_driver_that_wakes_on_every_change_is_not_taken_for_a_broken_one() {
    let mut battery = FakeBattery::new("1");
    battery.wakes_on_any_change = true;
    let mut run = Run::start(vec![battery], quick());
    // A change made before the watch's first wait would be its starting point, not a wake.
    let deadline = std::time::Instant::now() + PATIENCE;
    while run.world.waits() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the watch never waited"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Changes inside the 305 mWh band, slower than a spinning driver, each waking the watch.
    for (i, capacity) in [49_950, 49_900, 49_850, 49_800].into_iter().enumerate() {
        run.world.update(|s| {
            let status = &mut s.batteries[0].status;
            status.capacity = Some(capacity);
            status.rate = Some(-7_000 - i as i32);
        });
        std::thread::sleep(Duration::from_millis(1_100));
    }
    let waits = run.world.waits();
    assert!(waits >= 5, "{waits} waits: the watch did not wake");
    // Still waiting in the driver, not on the 50 ms timer: one leaving the band is seen.
    run.set_capacity(49_000);
    run.seen.until("the change", |s| {
        s.batteries[0].latest.remaining == Some(49_000)
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(run.world.waits() <= waits + 2, "fell back to the timer");
    run.stop();
    // Only the start and the band crossing are kept.
    let kept: Vec<_> = run.samples().iter().map(|s| s.remaining).collect();
    assert_eq!(kept, [Some(50_000), Some(49_000)]);
}

#[test]
fn failing_writes_keep_readings_in_memory_and_record_the_gap() {
    let dir = TempDir::new();
    let db = Db::open(&dir.0.join("history.sqlite3")).unwrap();
    let failing = Arc::new(AtomicBool::new(true));
    let flaky = Flaky {
        db: db.clone(),
        failing: failing.clone(),
    };
    let config = Config {
        max_unwritten: 3,
        ..quick()
    };
    let mut run = Run::with_history(
        vec![FakeBattery::new("1")],
        config,
        dir,
        db,
        Ok(Box::new(flaky)),
    );
    for (i, capacity) in [48_000, 46_000, 44_000, 42_000, 40_000]
        .into_iter()
        .enumerate()
    {
        run.set_capacity(capacity);
        run.seen.until("the reading", |s| {
            s.batteries[0].latest.remaining == Some(capacity)
        });
        let snapshot = run
            .seen
            .until("failing", |s| matches!(s.history, HistoryState::Failing(_)));
        assert!(!snapshot.batteries.is_empty(), "reading {i}");
    }
    failing.store(false, Ordering::Release);
    run.set_capacity(38_000);
    run.seen.until("saving again", |s| {
        s.history == HistoryState::Saving && s.batteries[0].latest.remaining == Some(38_000)
    });
    run.stop();

    let samples = run.samples();
    assert!(samples.len() <= 4, "{} samples", samples.len());
    assert_eq!(samples.last().and_then(|s| s.remaining), Some(38_000));
    let dropped: Vec<_> = run
        .events()
        .into_iter()
        .filter(|e| e.kind == EventKind::SamplesDropped)
        .collect();
    assert_eq!(dropped.len(), 1);
    let count: usize = dropped[0].detail.as_deref().unwrap().parse().unwrap();
    assert!(count >= 3, "{count} dropped");
}

#[test]
fn without_a_database_readings_are_still_shown() {
    let dir = TempDir::new();
    let db = Db::open(&dir.0.join("unused.sqlite3")).unwrap();
    let run = Run::with_history(
        vec![FakeBattery::new("1")],
        quick(),
        dir,
        db,
        Err("history.sqlite3 is damaged".into()),
    );
    let snapshot = run.seen.until("a battery", |s| !s.batteries.is_empty());
    assert_eq!(
        snapshot.history,
        HistoryState::Unavailable("history.sqlite3 is damaged".into())
    );
    assert_eq!(snapshot.batteries[0].id, None);
    run.set_capacity(40_000);
    run.seen.until("the change", |s| {
        s.batteries[0].latest.remaining == Some(40_000)
    });
}

#[test]
fn batteries_that_cannot_be_listed_are_reported() {
    let dir = TempDir::new();
    let db = Db::open(&dir.0.join("history.sqlite3")).unwrap();
    let world = World::new(vec![FakeBattery::new("1")]);
    world.update(|s| s.list_fails = true);
    let seen = Arc::new(Seen::default());
    let collector = Collector::start(
        Box::new(FakeProvider(world)),
        Ok(Box::new(db)),
        FakeClock::new(),
        quick(),
        seen.publish(),
    )
    .unwrap();
    let snapshot = seen.until("a problem", |s| s.problem.is_some());
    assert!(snapshot.batteries.is_empty());
    drop(collector);
}

fn busy_reading(teams_ms: u64) -> crate::ProcessReading {
    crate::ProcessReading {
        processes: vec![platform::usage::ProcessTimes {
            pid: 7,
            created: 70,
            name: "ms-teams.exe".into(),
            cpu: Some(Duration::from_millis(teams_ms)),
        }],
        gpu: None,
        busy: None,
    }
}

#[test]
fn programs_are_read_on_battery_written_and_a_busy_one_is_reported() {
    let config = Config {
        usage_every: Duration::from_millis(100),
        write_after: Duration::ZERO,
        ..quick()
    };
    let mut run = Run::start(vec![FakeBattery::new("1")], config);
    // A program that keeps two cores busy, read after read.
    let feeder = {
        let world = run.world.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let handle = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            while !stopped.load(Ordering::Acquire) {
                let ms = started.elapsed().as_millis() as u64 * 2;
                world.update(|s| s.processes = Some(busy_reading(ms)));
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        (stop, handle)
    };
    run.world.notify(PowerEvent::Source(PowerSource::Battery));
    let snapshot = run.seen.until("a busy program", |s| !s.heavy.is_empty());
    let heavy = &snapshot.heavy[0];
    assert_eq!(heavy.program, domain::Program::Named("ms-teams.exe".into()));
    assert!(heavy.readings >= 5);
    assert!(
        heavy.cores > 1.2 && heavy.cores < 3.0,
        "{} cores",
        heavy.cores
    );

    // On AC nothing is read and the report ends.
    run.world.notify(PowerEvent::Source(PowerSource::Ac));
    run.seen
        .until("no busy program on AC", |s| s.heavy.is_empty());
    let reads = run.world.lock_reads();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(run.world.lock_reads(), reads, "read on AC");
    feeder.0.store(true, Ordering::Release);
    feeder.1.join().unwrap();
    run.stop();

    let all = (
        Timestamp::from_unix_ms(0),
        Timestamp::from_unix_ms(i64::MAX),
    );
    let totals = run.db.app_totals(all.0, all.1, 10).unwrap();
    assert_eq!(
        totals[0].program,
        domain::Program::Named("ms-teams.exe".into())
    );
    assert!(totals[0].cpu_ms > 0);
}

#[test]
fn a_failing_process_reading_leaves_a_gap_and_nothing_else() {
    let config = Config {
        usage_every: Duration::from_millis(20),
        ..quick()
    };
    let mut run = Run::start(vec![FakeBattery::new("1")], config);
    run.world.notify(PowerEvent::Source(PowerSource::Battery));
    let deadline = std::time::Instant::now() + PATIENCE;
    while run.world.lock_reads() < 5 {
        assert!(std::time::Instant::now() < deadline, "processes not read");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(run.seen.until("a snapshot", |_| true).heavy.is_empty());
    run.stop();
    let all = (
        Timestamp::from_unix_ms(0),
        Timestamp::from_unix_ms(i64::MAX),
    );
    assert!(run.db.app_totals(all.0, all.1, 10).unwrap().is_empty());
}
