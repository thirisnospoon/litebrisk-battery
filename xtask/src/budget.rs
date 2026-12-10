//! The budget of the release build (docs/budget.md): size, startup, idle memory, idle CPU.
//!
//! Startup is measured from outside, from the system's creation time of the process to the
//! moment its main window is visible. The first frame follows within a few milliseconds;
//! measuring it exactly needs a probe inside the app, which does not exist yet.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use crate::{APP, Failure};

const MB: f64 = 1024.0 * 1024.0;
/// How long the app sits before idle memory and CPU are taken.
const SETTLE: Duration = Duration::from_secs(5);
/// How long idle CPU is measured.
const IDLE_WINDOW: Duration = Duration::from_secs(10);
/// How long the app sits after its window is hidden before CPU is measured again.
const HIDDEN_SETTLE: Duration = Duration::from_secs(2);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

struct Limit {
    key: &'static str,
    unit: &'static str,
    max: f64,
}

const LIMITS: [Limit; 5] = [
    Limit {
        key: "exe_size",
        unit: "MB",
        max: 20.0,
    },
    Limit {
        key: "start",
        unit: "ms",
        max: 500.0,
    },
    Limit {
        key: "idle_private_working_set",
        unit: "MB",
        max: 80.0,
    },
    // 20 ms of CPU in 10 s: 0.2% of one core.
    Limit {
        key: "idle_cpu",
        unit: "ms/10s",
        max: 20.0,
    },
    // The window hidden, as when it is closed to the tray.
    Limit {
        key: "hidden_cpu",
        unit: "ms/10s",
        max: 20.0,
    },
];

pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    let options = Options::parse(args)?;
    if options.build {
        build()?;
    }
    let exe = options
        .exe
        .unwrap_or_else(|| crate::root().join(format!("target/release/{APP}.exe")));
    let size = std::fs::metadata(&exe)
        .map_err(|e| {
            Failure::Broken(format!(
                "cannot read {}: {e} (build it, or pass --build)",
                exe.display()
            ))
        })?
        .len();

    let mut starts = Vec::new();
    for _ in 0..options.runs {
        let mut app = Launched::start(&exe)?;
        starts.push(app.wait_for_window()?);
    }
    let mut app = Launched::start(&exe)?;
    app.wait_for_window()?;
    std::thread::sleep(SETTLE);
    let idle_cpu = quiet_cpu(&app, "idle")?;
    let memory = platform::process::memory(app.child.id()).map_err(broken("memory"))?;

    if platform::process::hide_windows(app.child.id()) == 0 {
        return Err(Failure::Broken(
            "the app has no visible window to hide".into(),
        ));
    }
    std::thread::sleep(HIDDEN_SETTLE);
    let hidden_cpu = quiet_cpu(&app, "hidden")?;
    let hidden_memory = platform::process::memory(app.child.id()).map_err(broken("memory"))?;
    drop(app);

    starts.sort_by(f64::total_cmp);
    let measured = [
        ("exe_size", size as f64 / MB),
        ("start", starts[starts.len() / 2]),
        (
            "idle_private_working_set",
            memory.private_working_set as f64 / MB,
        ),
        ("idle_cpu", idle_cpu),
        ("hidden_cpu", hidden_cpu),
    ];

    println!("{:<26} {:>10} {:>10}  unit", "", "measured", "limit");
    let mut over = Vec::new();
    for (key, value) in measured {
        let Some(limit) = LIMITS.iter().find(|l| l.key == key) else {
            continue;
        };
        let mark = if value > limit.max {
            over.push(key);
            "  OVER"
        } else {
            ""
        };
        println!(
            "{key:<26} {value:>10.1} {:>10.1}  {}{mark}",
            limit.max, limit.unit
        );
    }
    println!(
        "\nstart: median of {} launches: {:?} ms",
        starts.len(),
        starts.iter().map(|s| s.round()).collect::<Vec<_>>()
    );
    println!(
        "idle working set (shared pages included): {:.1} MB",
        memory.working_set as f64 / MB
    );
    println!(
        "hidden private working set: {:.1} MB",
        hidden_memory.private_working_set as f64 / MB
    );

    if over.is_empty() {
        Ok(())
    } else {
        Err(Failure::Check(format!(
            "budget exceeded: {}",
            over.join(", ")
        )))
    }
}

struct Options {
    build: bool,
    exe: Option<PathBuf>,
    runs: usize,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, Failure> {
        let mut options = Options {
            build: false,
            exe: None,
            runs: 5,
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--build" => options.build = true,
                "--exe" => {
                    options.exe = Some(
                        args.next()
                            .ok_or_else(|| Failure::Usage("--exe needs a path".into()))?
                            .into(),
                    )
                }
                "--runs" => {
                    let value = args
                        .next()
                        .ok_or_else(|| Failure::Usage("--runs needs a number".into()))?;
                    options.runs = value
                        .parse()
                        .ok()
                        .filter(|&n| (1..=50).contains(&n))
                        .ok_or_else(|| {
                            Failure::Usage(format!("--runs takes 1 to 50, got `{value}`"))
                        })?;
                }
                other => {
                    return Err(Failure::Usage(format!(
                        "unknown option `{other}` for budget"
                    )));
                }
            }
        }
        Ok(options)
    }
}

/// Tries at most this many 10 s windows for one without input to the app.
const QUIET_TRIES: usize = 4;

/// Milliseconds of CPU the app uses in [`IDLE_WINDOW`] while nobody uses it.
///
/// On a desktop where someone is working, the app's window can open under their pointer or
/// take their keys, and drawing hover states is work done for input, not idle cost. A window
/// with input over the app or to it is measured again; if every try had input, the lowest
/// is reported and said to be disturbed.
fn quiet_cpu(app: &Launched, what: &str) -> Result<f64, Failure> {
    let pid = app.child.id();
    let mut lowest = f64::INFINITY;
    for _ in 0..QUIET_TRIES {
        let before = platform::process::cpu_time(&app.child).map_err(broken("CPU time"))?;
        let end = Instant::now() + IDLE_WINDOW;
        let mut last = platform::process::user_input(pid).ok();
        let mut disturbed = false;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
            let now = platform::process::user_input(pid).ok();
            if let (Some(a), Some(b)) = (last, now) {
                let input = a.last_input_ms != b.last_input_ms || a.cursor != b.cursor;
                disturbed |= input && (b.over_process || b.process_in_front);
            }
            last = now;
        }
        let after = platform::process::cpu_time(&app.child).map_err(broken("CPU time"))?;
        let ms = after.saturating_sub(before).as_secs_f64() * 1000.0;
        if !disturbed {
            return Ok(ms);
        }
        lowest = lowest.min(ms);
    }
    println!("{what} CPU: every window had input to the app; the lowest is shown");
    Ok(lowest)
}

fn build() -> Result<(), Failure> {
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "--locked", "--package", APP])
        .current_dir(crate::root())
        .status()
        .map_err(|e| Failure::Broken(format!("cannot run cargo build: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::Broken("the release build failed".into()))
    }
}

/// A launched copy of the app, killed when dropped.
struct Launched {
    child: Child,
    started: SystemTime,
}

impl Launched {
    fn start(exe: &std::path::Path) -> Result<Self, Failure> {
        // The app's own data folder stays untouched: measured runs keep their history in a
        // folder of their own, removed by the next run.
        let data = std::env::temp_dir().join("litebrisk-battery-budget");
        let _ = std::fs::remove_dir_all(&data);
        let child = Command::new(exe)
            .env("LITEBRISK_BATTERY_DATA", &data)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Failure::Broken(format!("cannot start {}: {e}", exe.display())))?;
        let started = platform::process::start_time(&child).map_err(broken("start time"))?;
        Ok(Launched { child, started })
    }

    /// Milliseconds from process creation to a visible window.
    fn wait_for_window(&mut self) -> Result<f64, Failure> {
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(Failure::Broken(format!(
                    "the app exited during startup ({status})"
                )));
            }
            if platform::process::has_visible_window(self.child.id()) {
                let elapsed = SystemTime::now()
                    .duration_since(self.started)
                    .unwrap_or_default();
                return Ok(elapsed.as_secs_f64() * 1000.0);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(Failure::Broken(format!(
            "no window within {} s",
            LAUNCH_TIMEOUT.as_secs()
        )))
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn broken(what: &'static str) -> impl Fn(std::io::Error) -> Failure {
    move |e| Failure::Broken(format!("cannot read the app's {what}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, Failure> {
        Options::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn options_have_defaults() {
        let o = parse(&[]).unwrap();
        assert!(!o.build && o.exe.is_none() && o.runs == 5);
    }

    #[test]
    fn options_are_read() {
        let o = parse(&["--build", "--runs", "3", "--exe", "a.exe"]).unwrap();
        assert!(o.build);
        assert_eq!(o.runs, 3);
        assert_eq!(o.exe, Some(PathBuf::from("a.exe")));
    }

    #[test]
    fn bad_options_are_usage_errors() {
        for args in [
            &["--runs"][..],
            &["--runs", "0"],
            &["--runs", "x"],
            &["--exe"],
            &["--fast"],
        ] {
            assert!(matches!(parse(args), Err(Failure::Usage(_))), "{args:?}");
        }
    }
}
