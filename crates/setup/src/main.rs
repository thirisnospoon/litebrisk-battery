//! The setup: `litebrisk-battery-<version>-setup.exe` carries the release and installs or
//! updates the app for the current user. The same exe without the release, copied into the
//! install folder as `uninstall.exe`, removes it, or with `--modify` changes the shortcuts
//! (docs/adr/0009-installer.md).
//!
//! - `--silent` installs or uninstalls without a window, with the current options or the
//!   defaults. An uninstall keeps the data folder.
//! - `--update <pid>` waits for that process (the app that downloaded the update) to exit,
//!   installs over the current install and starts the app again.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use install::payload::Payload;
use install::{Installed, Options, product};

use crate::ui::{Mode, Setup, Start};

/// How long an update waits for the app to exit before it says so.
const APP_EXIT: Duration = Duration::from_secs(30);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| {
        args.iter()
            .position(|a| a == f)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let exe = std::env::current_exe().ok();
    remove_old_temp_copies(exe.as_deref());
    let payload = exe.as_deref().map(install::payload::find);
    let installed = install::installed();

    let start = match payload {
        Some(Err(e)) => Start::Broken(e.to_string()),
        Some(Ok(Some(payload))) if !flag("--uninstall") && !flag("--modify") => {
            let Some(exe) = exe else {
                return;
            };
            Start::Carries { exe, payload }
        }
        _ => Start::Bare,
    };
    let mode = match (&start, flag("--modify")) {
        (_, true) => Mode::Modify,
        (Start::Carries { .. }, _) if value("--update").is_some() => Mode::Update,
        (Start::Carries { .. } | Start::Broken(_), _) => Mode::Install,
        (Start::Bare, _) => Mode::Uninstall,
    };

    if mode == Mode::Uninstall
        && let Some(installed) = &installed
        && relaunched_from_temp(&installed.dir, &args)
    {
        return;
    }

    if mode == Mode::Update
        && let Some(pid) = value("--update").and_then(|p| p.parse::<u32>().ok())
    {
        // The app quits right after starting this; a copy that does not is waited for.
        platform::install::wait_for_exit(pid, APP_EXIT);
    }

    if flag("--silent") {
        std::process::exit(silent(mode, &start, installed.as_ref()));
    }
    show(mode, start, installed);
}

const TEMP_COPY: &str = "litebrisk-battery-uninstall-";

/// The uninstaller cannot delete the folder it runs from, so it runs from a temporary copy.
/// Asking Windows to delete that copy at the next restart needs administrator rights, so
/// the next run of any setup deletes it instead. True when this process handed over to it.
fn relaunched_from_temp(dir: &Path, args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let temp = std::env::temp_dir();
    if exe.starts_with(&temp) {
        return false;
    }
    if !exe.parent().is_some_and(|p| same_dir(p, dir)) {
        return false;
    }
    let copy = temp.join(format!("{TEMP_COPY}{}.exe", std::process::id()));
    std::fs::copy(&exe, &copy).is_ok()
        && std::process::Command::new(&copy).args(args).spawn().is_ok()
}

/// Deletes the uninstaller copies earlier uninstalls left in the temp folder. One still
/// running cannot be deleted and stays for the next time.
fn remove_old_temp_copies(own: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.take(10_000).filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if name.starts_with(TEMP_COPY) && name.ends_with(".exe") && own != Some(path.as_path()) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn silent(mode: Mode, start: &Start, installed: Option<&Installed>) -> i32 {
    let quiet = |_: f32, _: &str| {};
    let result = match (mode, start) {
        (Mode::Install | Mode::Update, Start::Carries { exe, payload }) => {
            let dir = installed
                .map(|i| i.dir.clone())
                .or_else(install::default_dir);
            let options = installed.map_or_else(Options::default, |i| i.options);
            match dir {
                Some(dir) if install::running_in(&dir).is_empty() => {
                    install_here(exe, payload, &dir, options, &quiet)
                }
                _ => return 1,
            }
        }
        (Mode::Uninstall, _) => match installed {
            Some(i) if install::running_in(&i.dir).is_empty() => {
                install::uninstall(&i.dir, &quiet).map_err(|e| e.to_string())
            }
            Some(_) => return 1,
            None => Ok(()),
        },
        _ => return 1,
    };
    i32::from(result.is_err())
}

fn install_here(
    exe: &Path,
    payload: &Payload,
    dir: &Path,
    options: Options,
    report: &dyn Fn(f32, &str),
) -> Result<(), String> {
    install::install(
        exe,
        payload,
        dir,
        env!("CARGO_PKG_VERSION"),
        options,
        report,
    )
    .map_err(|e| e.to_string())
}

/// Starts the installed app.
fn launch(dir: &Path) {
    let home = std::env::var_os("USERPROFILE").map_or_else(|| dir.to_path_buf(), PathBuf::from);
    let _ = std::process::Command::new(dir.join(product::EXE))
        .current_dir(home)
        .spawn();
}

fn show(mode: Mode, start: Start, installed: Option<Installed>) {
    Application::new().run(move |cx: &mut App| {
        let (mut w, mut h) = (760f32, 480f32);
        if let Some(display) = cx.primary_display() {
            let b = display.bounds().size;
            w = w.min(f32::from(b.width) - 40.).max(600.);
            h = h.min(f32::from(b.height) - 80.).max(420.);
        }
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let title = if mode == Mode::Uninstall {
            format!("Uninstall {}", product::NAME)
        } else {
            format!("{} Setup", product::NAME)
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            is_resizable: false,
            ..Default::default()
        };
        let opened = cx.open_window(options, move |_, cx| {
            cx.new(|cx| Setup::new(mode, start, installed, cx))
        });
        if opened.is_err() {
            cx.quit();
            return;
        }
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}
