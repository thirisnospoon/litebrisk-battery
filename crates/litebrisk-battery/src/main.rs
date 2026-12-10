//! Litebrisk Battery: see how your laptop battery is doing and make it last longer.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod chart;
mod format;
mod live;
mod model;
mod shell;
mod text;
mod theme;
mod widgets;

use std::sync::Arc;

use collector::{Collector, Config, History, SystemClock, SystemProvider};
use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
    actions, px, size,
};
use store::{DataFolder, Db, Environment, FolderLock, Level, LockError, Log, Settings, Source};

use crate::shell::{Failure, Shell, Started, StartupError};

actions!(
    shell,
    [
        FocusNext,
        FocusPrevious,
        ShowOverview,
        ShowHealth,
        ShowHistory,
        ShowProfiles,
        ShowDiagnostics,
        ShowSettings
    ]
);

/// Finds the data folder, takes it for this copy of the app, opens the log and the history
/// and starts reading the battery. All of it is local and quick. A history that cannot be
/// opened does not stop the app: readings are then shown and not kept.
fn start() -> Result<Started, Failure> {
    let folder_failure = |message: String| Failure {
        title: text::FOLDER_PROBLEM,
        message: format!("{}.", format::sentence(&message)),
        hint: text::FOLDER_HINT,
    };
    let folder =
        DataFolder::resolve(&Environment::current()).map_err(|e| folder_failure(e.to_string()))?;
    let lock = acquire_lock(&folder).map_err(|e| match e {
        LockError::InUse => Failure {
            title: text::RUNNING,
            message: text::running(folder.root()),
            hint: text::RUNNING_HINT,
        },
        LockError::Io(_) => folder_failure(e.to_string()),
    })?;
    let log = Arc::new(Log::open(&folder.logs_dir()).map_err(|e| folder_failure(e.to_string()))?);
    let source = match folder.source() {
        Source::Default => "default",
        Source::Portable => "portable",
        Source::Moved => "moved",
        Source::Override => "override",
    };
    log.write(
        Level::Info,
        &format!("start {} folder={source}", env!("CARGO_PKG_VERSION")),
    );
    let settings_file = folder.settings_file();
    let (settings, settings_problem) = match Settings::load(&settings_file) {
        Ok(loaded) => {
            if loaded.problem.is_some() {
                log.write(Level::Warn, "settings: invalid file kept aside");
            }
            (loaded.settings, loaded.problem.map(|p| p.to_string()))
        }
        Err(e) => {
            log.write(Level::Warn, "settings: cannot read");
            (
                Settings::default(),
                Some(format!("{}.", format::sentence(&e.to_string()))),
            )
        }
    };
    let (db, history) = match Db::open(&folder.database_file()) {
        Ok(db) => (Some(db.clone()), Ok(Box::new(db) as Box<dyn History>)),
        Err(e) => {
            log.write(Level::Error, &format!("database: {}", e.class()));
            (None, Err(e.to_string()))
        }
    };
    let (publish, snapshots) = live::publisher();
    let collector = Collector::start(
        Box::new(SystemProvider),
        history,
        Arc::new(SystemClock),
        Config::default(),
        publish,
    )
    .map_err(|e| {
        log.write(
            Level::Error,
            &format!("collector: start failed ({:?})", e.kind()),
        );
        e.to_string()
    });
    Ok(Started {
        log,
        lock,
        db,
        settings,
        settings_file,
        settings_problem,
        collector,
        snapshots,
        updates_dir: folder.root().join("updates"),
    })
}

/// Takes the data folder, waiting up to a second for a copy that is closing to let go of it,
/// so that closing the app and starting it again right away works.
fn acquire_lock(folder: &DataFolder) -> Result<FolderLock, LockError> {
    let mut tries = 0;
    loop {
        match FolderLock::acquire(folder) {
            Err(LockError::InUse) if tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

fn main() {
    let start = start();
    Application::new().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("tab", FocusNext, None),
            KeyBinding::new("shift-tab", FocusPrevious, None),
            KeyBinding::new("ctrl-1", ShowOverview, None),
            KeyBinding::new("ctrl-2", ShowHealth, None),
            KeyBinding::new("ctrl-3", ShowHistory, None),
            KeyBinding::new("ctrl-4", ShowProfiles, None),
            KeyBinding::new("ctrl-5", ShowDiagnostics, None),
            KeyBinding::new("ctrl-,", ShowSettings, None),
        ]);
        let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(720.0), px(480.0))),
            titlebar: Some(TitlebarOptions {
                title: Some(text::APP.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let opened = match start {
            Ok(started) => cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| Shell::new(started, window, cx))
                })
                .map(|_| ()),
            Err(failure) => cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| StartupError::new(failure, window, cx))
                })
                .map(|_| ()),
        };
        if let Err(error) = opened {
            eprintln!("cannot open the main window: {error:#}");
            cx.quit();
        }
    });
}
