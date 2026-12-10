//! Prints what this machine reports about its batteries and power settings, and checks
//! whether the battery driver honours a status wait or answers at once.
//!
//! `cargo run -p platform --example probe [-- --wait-ms N]`
//!
//! Serial numbers and unique ids are shown only as present or absent.

use std::time::Instant;

use platform::battery::{self, Battery, Cancel, Wait};
use platform::power::{self, Setting};

fn main() {
    let wait_ms = std::env::args()
        .skip_while(|a| a != "--wait-ms")
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000u32)
        .min(120_000);

    match power::system_status() {
        Ok(s) => println!("system: {s:?}"),
        Err(e) => println!("system: error {e}"),
    }

    let paths = match battery::list() {
        Ok(paths) => paths,
        Err(e) => {
            println!("batteries: cannot list: {e}");
            return;
        }
    };
    println!("batteries: {}", paths.len());
    for (i, path) in paths.iter().enumerate() {
        println!("\n[{i}]");
        let b = match Battery::open(path) {
            Ok(b) => b,
            Err(e) => {
                println!("  open: {e}");
                continue;
            }
        };
        println!("  information: {:?}", b.information());
        println!("  status: {:?}", b.status());
        println!("  device name: {:?}", b.device_name());
        println!("  manufacturer: {:?}", b.manufacturer());
        println!("  serial number: {}", presence(&b.serial_number()));
        println!("  unique id: {}", presence(&b.unique_id()));
        println!("  temperature (0.1 K): {:?}", b.temperature_decikelvin());
        println!("  manufacture date: {:?}", b.manufacture_date());
        println!("  estimated seconds: {:?}", b.estimated_seconds());

        let Ok(now) = b.status() else { continue };
        let capacity = now.capacity.unwrap_or(0);
        let wait = Wait {
            timeout_ms: wait_ms,
            power_state: Battery::power_state_flags(&now),
            low: capacity.saturating_sub(1),
            high: capacity.saturating_add(1),
        };
        let started = Instant::now();
        let result = b.waiter().and_then(|mut w| w.wait(wait, &Cancel::new()?));
        println!(
            "  wait for a change of more than 1 unit, up to {wait_ms} ms: returned after {} ms with {result:?}",
            started.elapsed().as_millis()
        );
    }

    println!();
    let active = power::active_scheme();
    match power::schemes() {
        Ok(schemes) => {
            for s in schemes {
                let mark = if active.as_ref().is_ok_and(|a| *a == s.guid) {
                    "*"
                } else {
                    " "
                };
                println!("scheme {mark} {:?} {:?}", s.guid, s.name);
            }
        }
        Err(e) => println!("schemes: error {e}"),
    }
    if let Ok(active) = active {
        for setting in Setting::ALL {
            println!("  {setting:?}: {:?}", power::read(&active, setting));
        }
    }
    println!(
        "power mode: {:?}, can change: {}",
        platform::mode::read(None),
        platform::mode::can_change()
    );
}

fn presence(value: &Result<Option<String>, battery::Error>) -> &'static str {
    match value {
        Ok(Some(_)) => "reported",
        Ok(None) => "not reported",
        Err(_) => "error",
    }
}
