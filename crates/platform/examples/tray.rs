//! Shows a tray icon for a while and prints what the user does with it, to check the icon,
//! its tooltip and its menu by hand.
//!
//! `cargo run -p platform --example tray [-- SECONDS]`

use std::time::Duration;

use platform::tray::{MenuItem, Tray};

fn main() {
    let seconds = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30u64)
        .min(600);
    let menu = vec![
        MenuItem {
            id: 1,
            label: "Open".into(),
        },
        MenuItem {
            id: 2,
            label: "Exit".into(),
        },
    ];
    let tray = match Tray::new("Battery: reading…", menu, |event| {
        println!("event: {event:?}")
    }) {
        Ok(tray) => tray,
        Err(e) => {
            eprintln!("cannot create the tray icon: {e}");
            std::process::exit(1);
        }
    };
    std::thread::sleep(Duration::from_millis(200));
    println!("icon shown: {}", tray.shown());
    tray.set_tooltip("Battery: 98%, plugged in, not charging");
    println!("showing the icon for {seconds} s; click it or open its menu");
    std::thread::sleep(Duration::from_secs(seconds));
}
