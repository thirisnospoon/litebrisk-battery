//! Updates in the window (docs/adr/0010-updates.md): a check when the user has turned it
//! on, a line when a newer version is out, the download on their click, and the setup
//! started on "Install and restart".

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
    relative,
};
use store::Level;
use update::{Release, Version};

use super::Shell;
use crate::format;
use crate::text;
use crate::widgets::{choice, primary_button};

/// The first check waits this long after start, so it never competes with starting up.
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Default)]
pub(super) enum UpdateState {
    #[default]
    Nothing,
    Available(Release),
    Downloading {
        release: Release,
        got: u64,
        total: u64,
        cancel: Arc<AtomicBool>,
    },
    Ready {
        version: Version,
        path: PathBuf,
        page: Option<String>,
    },
    Installing,
    Problem {
        message: String,
        page: Option<String>,
    },
}

#[derive(Debug)]
pub(super) struct Updates {
    pub(super) state: UpdateState,
    dir: PathBuf,
    started: Instant,
    checking: bool,
}

impl Updates {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            state: UpdateState::Nothing,
            dir,
            started: Instant::now(),
            checking: false,
        }
    }
}

enum Download {
    Progress(u64, u64),
    Done(Result<PathBuf, String>),
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Whether a check is due: on, idle, a minute after start, and a day after the last one
/// (or the clock moved back).
fn due(enabled: bool, checking: bool, uptime: Duration, last: Option<i64>, now: i64) -> bool {
    enabled
        && !checking
        && uptime >= FIRST_CHECK
        && last.is_none_or(|at| now < at || now - at >= CHECK_EVERY.as_secs() as i64)
}

impl Shell {
    /// At start: drops stale downloads and offers one that is ready, checked again first.
    pub(super) fn start_updates(&mut self, cx: &mut Context<Self>) {
        let dir = self.updates.dir.clone();
        let found = cx.background_executor().spawn(async move {
            update::clean(&dir);
            let (_, path) = update::ready(&dir)?;
            update::verify_file(&path).ok().map(|v| (v, path))
        });
        cx.spawn(async move |this, cx| {
            if let Some((version, path)) = found.await {
                let _ = this.update(cx, |this, cx| {
                    if matches!(this.updates.state, UpdateState::Nothing) {
                        this.updates.state = UpdateState::Ready {
                            version,
                            path,
                            page: None,
                        };
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Called with each reading: cheap, and the only clock the check needs.
    pub(super) fn maybe_check_updates(&mut self, cx: &mut Context<Self>) {
        let idle = matches!(
            self.updates.state,
            UpdateState::Nothing | UpdateState::Problem { .. }
        );
        if idle
            && due(
                self.settings.check_updates,
                self.updates.checking,
                self.updates.started.elapsed(),
                self.settings.update_checked_at,
                unix_now(),
            )
        {
            self.check_updates(cx);
        }
    }

    pub(super) fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.updates.checking {
            return;
        }
        self.updates.checking = true;
        let now = unix_now();
        self.change_settings(|s| s.update_checked_at = Some(now), cx);
        let check = cx
            .background_executor()
            .spawn(async move { update::check(&AtomicBool::new(false)) });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                this.updates.checking = false;
                match result {
                    Ok(Some(release)) => {
                        this.log.write(
                            Level::Info,
                            &format!("update: {} available", release.version),
                        );
                        this.updates.state = UpdateState::Available(release);
                        cx.notify();
                    }
                    Ok(None) => {}
                    // Quiet: the next check is tomorrow. The log keeps the kind of failure.
                    Err(e) => this
                        .log
                        .write(Level::Warn, &format!("update: check failed ({})", kind(&e))),
                }
            });
        })
        .detach();
    }

    fn download_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(release) = std::mem::take(&mut self.updates.state) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = mpsc::unbounded();
        let (dir, job, stop) = (self.updates.dir.clone(), release.clone(), cancel.clone());
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = update::download(&job, &dir, &stop, &mut |got, total| {
                let _ = progress_tx.unbounded_send(Download::Progress(got, total));
            });
            let _ = tx.unbounded_send(Download::Done(result.map_err(|e| e.to_string())));
        });
        self.updates.state = UpdateState::Downloading {
            total: release.setup.size,
            release,
            got: 0,
            cancel,
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Some(message) = rx.next().await {
                let done = this
                    .update(cx, |this, cx| this.download_message(message, cx))
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn download_message(&mut self, message: Download, cx: &mut Context<Self>) -> bool {
        let UpdateState::Downloading {
            release,
            got,
            total,
            cancel,
        } = &mut self.updates.state
        else {
            return true;
        };
        match message {
            Download::Progress(g, t) => {
                (*got, *total) = (g, t);
                cx.notify();
                false
            }
            Download::Done(result) => {
                let page = Some(release.page.clone());
                let version = release.version;
                let cancelled = cancel.load(Ordering::Relaxed);
                self.updates.state = match result {
                    Ok(path) => {
                        self.log
                            .write(Level::Info, &format!("update: {version} downloaded"));
                        UpdateState::Ready {
                            version,
                            path,
                            page,
                        }
                    }
                    Err(_) if cancelled => UpdateState::Nothing,
                    Err(message) => {
                        self.log.write(Level::Warn, "update: download failed");
                        UpdateState::Problem { message, page }
                    }
                };
                cx.notify();
                true
            }
        }
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready { path, page, .. } = std::mem::take(&mut self.updates.state) else {
            return;
        };
        self.updates.state = UpdateState::Installing;
        cx.notify();
        let checked = cx.background_executor().spawn({
            let path = path.clone();
            async move {
                let version = update::verify_file(&path)?;
                let installed =
                    std::env::current_exe().is_ok_and(|exe| install::is_installed_exe(&exe));
                Ok::<_, update::UpdateError>((version, installed))
            }
        });
        cx.spawn(async move |this, cx| {
            let checked = checked.await;
            let _ = this.update(cx, |this, cx| match checked {
                Ok((_, true)) => match start_setup(&path) {
                    Ok(()) => {
                        this.log.write(Level::Info, "update: setup started");
                        this.stop();
                        cx.quit();
                    }
                    Err(e) => {
                        this.updates.state = UpdateState::Problem {
                            message: text::setup_did_not_start(&e),
                            page,
                        };
                        cx.notify();
                    }
                },
                // A copy that was not installed by the setup: the release page has the zip.
                Ok((_, false)) => {
                    if let Some(page) = &page {
                        cx.open_url(page);
                    }
                    this.updates.state = UpdateState::Problem {
                        message: text::NOT_INSTALLED.to_owned(),
                        page,
                    };
                    cx.notify();
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&path);
                    this.updates.state = UpdateState::Problem {
                        message: e.to_string(),
                        page,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn update_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let (message, progress): (String, Option<f32>) = match &self.updates.state {
            UpdateState::Nothing => return None,
            UpdateState::Available(r) => (text::update_available(r.version), None),
            UpdateState::Downloading {
                release,
                got,
                total,
                ..
            } => (
                text::downloading(
                    release.version,
                    &format::bytes(*got),
                    &format::bytes(*total),
                ),
                Some(if *total > 0 {
                    *got as f32 / *total as f32
                } else {
                    0.
                }),
            ),
            UpdateState::Ready { version, .. } => (text::update_ready(*version), None),
            UpdateState::Installing => (text::STARTING_SETUP.to_owned(), None),
            UpdateState::Problem { message, .. } => (message.clone(), None),
        };
        let page = match &self.updates.state {
            UpdateState::Available(r) => Some(r.page.clone()),
            UpdateState::Ready { page, .. } | UpdateState::Problem { page, .. } => page.clone(),
            _ => None,
        };
        let mut buttons = div().flex().flex_none().items_center().gap(px(4.));
        if let Some(page) = page {
            buttons = buttons.child(choice(
                "update-notes",
                text::WHATS_NEW,
                false,
                &t,
                move |_, _, cx| {
                    cx.open_url(&page);
                },
            ));
        }
        buttons = match &self.updates.state {
            UpdateState::Available(_) => buttons
                .child(choice(
                    "update-later",
                    text::LATER,
                    false,
                    &t,
                    cx.listener(|this, _, _, cx| {
                        this.updates.state = UpdateState::Nothing;
                        cx.notify();
                    }),
                ))
                .child(primary_button(
                    "update-download",
                    text::DOWNLOAD,
                    &t,
                    cx.listener(|this, _, _, cx| {
                        this.download_update(cx);
                    }),
                )),
            UpdateState::Downloading { cancel, .. } => {
                let cancel = cancel.clone();
                buttons.child(choice(
                    "update-cancel",
                    text::CANCEL,
                    false,
                    &t,
                    move |_, _, _| {
                        cancel.store(true, Ordering::Relaxed);
                    },
                ))
            }
            UpdateState::Ready { .. } => buttons
                .child(choice(
                    "update-later",
                    text::LATER,
                    false,
                    &t,
                    cx.listener(|this, _, _, cx| {
                        this.updates.state = UpdateState::Nothing;
                        cx.notify();
                    }),
                ))
                .child(primary_button(
                    "update-install",
                    text::INSTALL_AND_RESTART,
                    &t,
                    cx.listener(|this, _, _, cx| {
                        this.install_update(cx);
                    }),
                )),
            UpdateState::Problem { .. } => buttons.child(choice(
                "update-dismiss",
                text::DISMISS,
                false,
                &t,
                cx.listener(|this, _, _, cx| {
                    this.updates.state = UpdateState::Nothing;
                    cx.notify();
                }),
            )),
            UpdateState::Nothing | UpdateState::Installing => buttons,
        };
        let problem = matches!(self.updates.state, UpdateState::Problem { .. });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(16.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(if problem { t.warning_bg } else { t.selected })
                .text_color(if problem { t.warning } else { t.text })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(message))
                        .child(buttons),
                )
                .when_some(progress, |d, fraction| {
                    d.child(
                        div().h(px(4.)).w_full().rounded_full().bg(t.divider).child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(t.fill)
                                .w(relative(fraction.clamp(0., 1.))),
                        ),
                    )
                })
                .into_any_element(),
        )
    }
}

/// The class of a failure for the log: no URLs, paths or server text.
fn kind(e: &update::UpdateError) -> &'static str {
    match e {
        update::UpdateError::Network(platform::http::HttpError::Status(_)) => "status",
        update::UpdateError::Network(platform::http::HttpError::Io(_)) => "network",
        update::UpdateError::Network(_) => "request",
        update::UpdateError::Feed => "feed",
        update::UpdateError::Unverified => "unverified",
        update::UpdateError::Disk(_) => "disk",
    }
}

/// Starts the checked setup with `--update <this pid>`, so it waits for the app to exit.
/// It must outlive the app, so it is not put in the app's job object; it gets only the
/// environment Windows programs need.
fn start_setup(path: &std::path::Path) -> std::io::Result<()> {
    let mut command = std::process::Command::new(path);
    command
        .arg("--update")
        .arg(std::process::id().to_string())
        .env_clear();
    for name in [
        "SystemRoot",
        "SystemDrive",
        "windir",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "USERNAME",
        "HOMEDRIVE",
        "HOMEPATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if let Some(dir) = path.parent() {
        command.current_dir(dir);
    }
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_is_due_once_a_day_and_only_when_on() {
        let day = CHECK_EVERY.as_secs() as i64;
        let up = Duration::from_secs(120);
        assert!(!due(false, false, up, None, 1_000_000));
        assert!(!due(true, true, up, None, 1_000_000));
        assert!(!due(true, false, Duration::from_secs(5), None, 1_000_000));
        assert!(due(true, false, up, None, 1_000_000));
        assert!(!due(true, false, up, Some(1_000_000), 1_000_000 + day - 1));
        assert!(due(true, false, up, Some(1_000_000), 1_000_000 + day));
        assert!(
            due(true, false, up, Some(1_000_000), 999_000),
            "the clock moved back"
        );
    }
}
