//! Runs the collector on this machine for a while and prints every snapshot, to check it
//! against real batteries and notifications.
//!
//! `cargo run -p collector --example collect -- DATABASE [SECONDS] [--visible]`
//!
//! DATABASE is a file the history is written to; use a scratch path, not the app's own.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use collector::{Collector, Config, SystemClock, SystemProvider};
use domain::Timestamp;
use store::Db;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: collect DATABASE [SECONDS] [--visible]");
        std::process::exit(2);
    };
    let rest: Vec<String> = args.collect();
    let seconds = rest
        .iter()
        .find_map(|a| a.parse::<u64>().ok())
        .unwrap_or(30)
        .min(3_600);
    let visible = rest.iter().any(|a| a == "--visible");

    let db = Db::open(&path);
    let history = match &db {
        Ok(db) => Ok(Box::new(db.clone()) as Box<dyn collector::History>),
        Err(e) => Err(e.to_string()),
    };
    let collector = Collector::start(
        Box::new(SystemProvider),
        history,
        Arc::new(SystemClock),
        Config::default(),
        |snapshot| {
            for b in &snapshot.batteries {
                let s = &b.latest;
                println!(
                    "{:?} {:?} online={} remaining={:?} full={:?} rate={:?} mV={:?} health={:?}",
                    s.trigger,
                    s.state,
                    s.power_online,
                    s.remaining,
                    s.full_charged,
                    s.rate,
                    s.voltage_mv,
                    b.health.map(|h| h.permille()),
                );
            }
            println!(
                "  on_ac={:?} saver={:?} history={:?} problem={:?}",
                snapshot.on_ac, snapshot.battery_saver, snapshot.history, snapshot.problem
            );
        },
    );
    let collector = match collector {
        Ok(collector) => collector,
        Err(e) => {
            eprintln!("cannot start: {e}");
            std::process::exit(1);
        }
    };
    collector.set_visible(visible);
    std::thread::sleep(Duration::from_secs(seconds));
    drop(collector);

    if let Ok(db) = db {
        let all = (
            Timestamp::from_unix_ms(0),
            Timestamp::from_unix_ms(i64::MAX),
        );
        for battery in db.batteries().unwrap_or_default() {
            let samples = db
                .samples(battery.id, all.0, all.1, 100_000)
                .unwrap_or_default();
            println!("battery {:?}: {} samples stored", battery.id, samples.len());
        }
        for event in db.events(all.0, all.1, 1_000).unwrap_or_default() {
            println!("event {:?} {:?}", event.kind, event.detail);
        }
    }
}
