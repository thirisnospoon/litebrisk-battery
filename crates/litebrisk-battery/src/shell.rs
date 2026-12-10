//! The main window: navigation on the left, the current place on the right.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use collector::{Collector, HistoryState, Snapshot};
use domain::Program;
use domain::Timestamp;
use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, img,
    prelude::FluentBuilder, px,
};
use platform::mode::{ModeWatch, PowerMode};
use platform::tray::{MenuItem, Tray, TrayEvent};
use platform::window::VisibilityWatch;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use store::{Db, Level, Log, Settings, SettingsWriter};

use crate::apps::{self, Apps, BusyRow, Period, Recorded};
use crate::chart::{self, Chart};
use crate::live::Receiver;
use crate::model::{self, Empty, HealthCard, Model, Notice, Overview};
use crate::theme::{Theme, UI_FONT};
use crate::widgets::{
    battery_gauge, capacity_bar, charge_chart, choice, figure, nav_item, primary_button, secondary,
    share_bar, switch, title,
};
use crate::{
    FocusNext, FocusPrevious, ShowDiagnostics, ShowHealth, ShowHistory, ShowOverview, ShowProfiles,
    ShowSettings, text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Overview,
    Health,
    History,
    Profiles,
    Diagnostics,
    /// Kept at the foot of the navigation, apart from the five places.
    Settings,
}

impl Place {
    pub(crate) const ALL: [Place; 5] = [
        Place::Overview,
        Place::Health,
        Place::History,
        Place::Profiles,
        Place::Diagnostics,
    ];

    fn label(self) -> &'static str {
        match self {
            Place::Overview => text::OVERVIEW,
            Place::Health => text::HEALTH,
            Place::History => text::HISTORY,
            Place::Profiles => text::PROFILES,
            Place::Diagnostics => text::DIAGNOSTICS,
            Place::Settings => text::SETTINGS,
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Place::Overview => "Ctrl+1",
            Place::Health => "Ctrl+2",
            Place::History => "Ctrl+3",
            Place::Profiles => "Ctrl+4",
            Place::Diagnostics => "Ctrl+5",
            Place::Settings => "Ctrl+,",
        }
    }
}

/// What the app opened before its window.
pub(crate) struct Started {
    pub(crate) log: Arc<Log>,
    pub(crate) lock: store::FolderLock,
    /// For the views that read the history; `None` when it could not be opened.
    pub(crate) db: Option<Db>,
    pub(crate) settings: Settings,
    pub(crate) settings_file: std::path::PathBuf,
    /// Why the settings file was not used, when it was not.
    pub(crate) settings_problem: Option<String>,
    /// The collector, or why it could not start.
    pub(crate) collector: Result<Collector, String>,
    pub(crate) snapshots: Receiver,
}

pub(crate) struct Shell {
    theme: Theme,
    place: Place,
    model: Model,
    notices: Vec<Notice>,
    /// The history state last logged, so a change is logged once.
    history: Option<std::mem::Discriminant<HistoryState>>,
    /// Shared only with the visibility watch, both on the window's thread.
    collector: Option<Rc<Collector>>,
    start_failure: Option<String>,
    log: Arc<Log>,
    /// Decoded once: GPUI decodes an encoded image again on every frame it is drawn in,
    /// which cost the window about 50 ms of CPU per redraw.
    logo: Option<Arc<RenderImage>>,
    focus: FocusHandle,
    db: Option<Db>,
    period: Period,
    apps: Apps,
    busy: Vec<BusyRow>,
    /// Counts the questions asked of the database, so an answer that arrives after a newer
    /// question was asked is dropped.
    asked: u64,
    /// When the programs list was last asked for; it is asked again at most once a minute.
    asked_at: Option<Instant>,
    /// The notification area icon; `None` when it could not be added, and then closing the
    /// window ends the app.
    tray: Option<Tray>,
    tooltip: String,
    hwnd: Option<std::num::NonZeroIsize>,
    /// Programs the user asked not to be told about (docs/adr/0004-app-usage.md).
    ignored: HashSet<Program>,
    /// When each program was last the subject of a notification.
    notified: HashMap<Program, Timestamp>,
    settings: Settings,
    settings_problem: Option<String>,
    settings_writer: Arc<SettingsWriter>,
    /// Counts settings changes, so an older save never replaces a newer one.
    settings_changes: u64,
    power_mode: ModeState,
    on_ac: Option<bool>,
    /// Whether the window can be seen; pages ask the database only then.
    shown: Rc<Cell<bool>>,
    /// The charge over the last day; `None` until the first answer.
    charge: Option<Chart>,
    charge_asked: u64,
    charge_at: Option<Instant>,
    _mode_watch: Option<ModeWatch>,
    _visibility: Option<VisibilityWatch>,
    _appearance: Subscription,
    _lock: store::FolderLock,
}

impl Shell {
    pub(crate) fn new(started: Started, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Started {
            log,
            lock,
            db,
            settings,
            settings_file,
            settings_problem,
            collector,
            mut snapshots,
        } = started;
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_theme(window, cx);
        });
        let focus = cx.focus_handle();
        window.focus(&focus);
        let (collector, start_failure) = match collector {
            Ok(c) => (Some(Rc::new(c)), None),
            Err(e) => (None, Some(e)),
        };
        // Polling runs only while the window can be seen.
        let shown = Rc::new(Cell::new(true));
        let visibility = collector.as_ref().and_then(|c| {
            let weak: Weak<Collector> = Rc::downgrade(c);
            let hwnd = hwnd(window)?;
            let flag = shown.clone();
            VisibilityWatch::start(hwnd, move |visible| {
                flag.set(visible);
                if let Some(c) = weak.upgrade() {
                    c.set_visible(visible);
                }
            })
            .inspect_err(|_| log.write(Level::Warn, "window: visibility watch failed"))
            .ok()
        });
        cx.spawn(async move |this, cx| {
            while let Some(snapshot) = snapshots.next().await {
                if this
                    .update(cx, |this, cx| this.show(&snapshot, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // The collector writes what it holds when it stops; the window closing is the last
        // moment that is certain to run, so it stops here, on the way out.
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, _| this.close()).unwrap_or(true)
        });
        let (tray_events, mut tray_inbox) = futures::channel::mpsc::unbounded();
        let tray = Tray::new(
            text::APP,
            vec![
                MenuItem {
                    id: MENU_OPEN,
                    label: text::TRAY_OPEN.into(),
                },
                MenuItem {
                    id: MENU_EXIT,
                    label: text::TRAY_EXIT.into(),
                },
            ],
            move |event| {
                let _ = tray_events.unbounded_send(event);
            },
        )
        .inspect_err(|_| log.write(Level::Warn, "tray: icon failed"))
        .ok();
        cx.spawn(async move |this, cx| {
            while let Some(event) = futures::StreamExt::next(&mut tray_inbox).await {
                if this
                    .update(cx, |this, cx| this.tray_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        if let Some(db) = db.clone() {
            let since = now().unix_ms() - NOTIFY_AGAIN_AFTER.as_millis() as i64;
            let remembered = cx.background_executor().spawn(async move {
                Ok::<_, store::DbError>((
                    db.ignored_programs()?,
                    db.notified_since(Timestamp::from_unix_ms(since))?,
                ))
            });
            cx.spawn(async move |this, cx| {
                if let Ok((ignored, notified)) = remembered.await {
                    let _ = this.update(cx, |this, _| {
                        this.ignored.extend(ignored);
                        this.notified.extend(notified);
                    });
                }
            })
            .detach();
        }
        let (mode_events, mut mode_inbox) = futures::channel::mpsc::unbounded();
        let mode_watch = ModeWatch::start(move |_| {
            let _ = mode_events.unbounded_send(());
        })
        .inspect_err(|_| log.write(Level::Warn, "power mode: watch failed"))
        .ok();
        cx.spawn(async move |this, cx| {
            while futures::StreamExt::next(&mut mode_inbox).await.is_some() {
                if this.update(cx, |this, cx| this.read_mode(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let hwnd = hwnd(window);
        let mut shell = Self {
            theme: Theme::for_system(window.appearance()),
            place: Place::Overview,
            model: model::model(None),
            notices: Vec::new(),
            history: None,
            collector,
            start_failure,
            log,
            logo: logo(),
            focus,
            apps: if db.is_some() {
                Apps::Loading
            } else {
                Apps::NoHistory
            },
            db,
            period: Period::default(),
            busy: Vec::new(),
            asked: 0,
            asked_at: None,
            tray,
            tooltip: String::new(),
            hwnd,
            ignored: HashSet::new(),
            notified: HashMap::new(),
            settings,
            settings_problem,
            settings_writer: Arc::new(SettingsWriter::new(settings_file)),
            settings_changes: 0,
            power_mode: ModeState::default(),
            on_ac: None,
            charge: None,
            charge_asked: 0,
            shown,
            charge_at: None,
            _mode_watch: mode_watch,
            _visibility: visibility,
            _appearance: appearance,
            _lock: lock,
        };
        shell.apply_theme(window, cx);
        shell
    }

    /// The window's close button: hides the window while the tray icon is there, so the app
    /// keeps watching; otherwise the app ends. Returns whether the window may close.
    fn close(&mut self) -> bool {
        if let (Some(tray), Some(hwnd)) = (&self.tray, self.hwnd)
            && self.settings.keep_in_tray
            && tray.shown()
        {
            platform::window::hide(hwnd);
            return false;
        }
        self.stop();
        true
    }

    fn tray_event(&mut self, event: TrayEvent, cx: &mut Context<Self>) {
        match event {
            TrayEvent::Activate | TrayEvent::Menu(MENU_OPEN) => self.open_window(),
            TrayEvent::Notification => {
                self.go(Place::History, cx);
                self.open_window();
            }
            TrayEvent::Menu(MENU_EXIT) => {
                self.stop();
                cx.quit();
            }
            TrayEvent::Menu(_) => {}
        }
    }

    fn open_window(&self) {
        if let Some(hwnd) = self.hwnd {
            platform::window::restore(hwnd);
        }
    }

    /// Tells the user about programs keeping the laptop busy on battery: once per program in
    /// [`NOTIFY_AGAIN_AFTER`], never about one they turned off.
    fn notify_busy(&mut self, snapshot: &Snapshot, cx: &mut Context<Self>) {
        let Some(tray) = &self.tray else { return };
        if !self.settings.busy_notifications {
            return;
        }
        let now = now();
        for heavy in &snapshot.heavy {
            // A notification "in the future" means the clock was set back; it does not hold
            // the next one back.
            let recent = |at: &Timestamp| {
                let ago = now.unix_ms() - at.unix_ms();
                (0..NOTIFY_AGAIN_AFTER.as_millis() as i64).contains(&ago)
            };
            if self.ignored.contains(&heavy.program)
                || self.notified.get(&heavy.program).is_some_and(recent)
            {
                continue;
            }
            let name = apps::name(&heavy.program);
            tray.notify(
                &text::busy_title(name),
                &format!(
                    "{} {}",
                    text::busy(name, heavy.readings, heavy.cores),
                    text::BUSY_HINT
                ),
            );
            self.notified.insert(heavy.program.clone(), now);
            self.log.write(Level::Info, "notified: busy program");
            if let Some(db) = self.db.clone() {
                let program = heavy.program.clone();
                // Best effort: losing it means at most one repeated notification after a
                // restart.
                cx.background_executor()
                    .spawn(async move { db.set_notified(&program, now) })
                    .detach();
            }
        }
    }

    fn set_ignored(&mut self, program: Program, ignored: bool, cx: &mut Context<Self>) {
        let changed = if ignored {
            self.ignored.insert(program.clone())
        } else {
            self.ignored.remove(&program)
        };
        if !changed {
            return;
        }
        if let Some(db) = self.db.clone() {
            let saved = cx
                .background_executor()
                .spawn(async move { db.set_ignored(&program, ignored) });
            cx.spawn(async move |this, cx| {
                if let Err(e) = saved.await {
                    let _ = this.update(cx, |this, _| {
                        this.log.write(
                            Level::Warn,
                            &format!("history: ignore list ({})", e.class()),
                        );
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn stop(&mut self) {
        self._visibility = None;
        if let Some(collector) = self.collector.take() {
            drop(collector);
            self.log.write(Level::Info, "stop");
        }
    }

    fn show(&mut self, snapshot: &Snapshot, cx: &mut Context<Self>) {
        let history = std::mem::discriminant(&snapshot.history);
        if self.history != Some(history) {
            let line = match snapshot.history {
                HistoryState::Saving => "history: saving",
                HistoryState::Unavailable(_) => "history: unavailable",
                HistoryState::Failing(_) => "history: writes failing",
            };
            let level = if self.history.is_none() && line == "history: saving" {
                Level::Info
            } else {
                Level::Warn
            };
            self.log.write(level, line);
            self.history = Some(history);
        }
        let model = model::model(Some(snapshot));
        let notices = model::notices(Some(snapshot));
        let busy = apps::busy(&snapshot.heavy);
        self.notify_busy(snapshot, cx);
        if snapshot.on_ac != self.on_ac {
            self.on_ac = snapshot.on_ac;
            cx.notify();
        }
        let tooltip = match &model {
            Model::Ready { overview, .. } => text::tooltip(overview.percent, overview.state),
            Model::Empty(_) => text::APP.to_owned(),
        };
        if tooltip != self.tooltip {
            if let Some(tray) = &self.tray {
                tray.set_tooltip(&tooltip);
            }
            self.tooltip = tooltip;
        }
        if model != self.model || notices != self.notices || busy != self.busy {
            self.model = model;
            self.notices = notices;
            self.busy = busy;
            cx.notify();
        }
        if !self.shown.get() {
            return;
        }
        if self.place == Place::Overview
            && self
                .charge_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
        {
            self.ask_charge(cx);
        }
        if self.place == Place::History
            && self
                .asked_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
        {
            self.ask_apps(cx);
        }
    }

    /// Asks the database for the programs list of the chosen period, off the window's thread.
    fn ask_apps(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.asked += 1;
        self.asked_at = Some(Instant::now());
        let asked = self.asked;
        let period = self.period;
        let answer = cx.background_executor().spawn(async move {
            let to = collector::Clock::now(&collector::SystemClock);
            let from = domain::Timestamp::from_unix_ms(
                to.unix_ms()
                    .saturating_sub(period.length().as_millis() as i64),
            );
            Ok::<_, store::DbError>(Recorded {
                totals: db.app_totals(from, to, apps::LISTED)?,
                span_ms: db.usage_span(from, to)?,
                used_mwh: db.discharged(from, to)?,
            })
        });
        cx.spawn(async move |this, cx| {
            let recorded = answer.await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                let apps = match recorded {
                    Ok(recorded) => apps::apps(&recorded),
                    Err(e) => {
                        this.log
                            .write(Level::Warn, &format!("history: programs ({})", e.class()));
                        Apps::Failed(e.to_string())
                    }
                };
                if apps != this.apps {
                    this.apps = apps;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_period(&mut self, period: Period, cx: &mut Context<Self>) {
        if self.period != period {
            self.period = period;
            self.ask_apps(cx);
            cx.notify();
        }
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = Theme::for_system(window.appearance());
        set_title_bar(window, &self.theme);
        // GPUI repaints the title bar from the system setting right after it reports the
        // change, so set it again once that message is handled.
        cx.spawn_in(window, async move |this, cx| {
            let _ = this.update_in(cx, |this, window, _| set_title_bar(window, &this.theme));
        })
        .detach();
        cx.notify();
    }

    fn go(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            if place == Place::History {
                self.ask_apps(cx);
            }
            if place == Place::Overview {
                self.ask_charge(cx);
            }
            cx.notify();
        }
    }

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .w(px(220.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(8.))
            .pb(px(8.))
            .child(
                div()
                    .h(px(52.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when_some(self.logo.clone(), |d, logo| {
                        d.child(img(logo).size(px(24.)).flex_none())
                    })
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text::APP),
                    ),
            )
            .children(Place::ALL.into_iter().map(|place| {
                nav_item(
                    place.label(),
                    place.label(),
                    place.shortcut(),
                    self.place == place,
                    t,
                    cx.listener(move |this, _, _, cx| this.go(place, cx)),
                )
            }))
            .child(div().flex_1())
            .child(nav_item(
                text::SETTINGS,
                text::SETTINGS,
                Place::Settings.shortcut(),
                self.place == Place::Settings,
                t,
                cx.listener(|this, _, _, cx| this.go(Place::Settings, cx)),
            ))
    }

    fn page(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let body = match (self.place, &self.model) {
            (Place::History, _) => self.history_page(cx),
            (Place::Profiles, _) => placeholder(t, text::PROFILES, text::PROFILES_EMPTY),
            (Place::Diagnostics, _) => placeholder(t, text::DIAGNOSTICS, text::DIAGNOSTICS_EMPTY),
            (Place::Settings, _) => self.settings_page(cx),
            (place, Model::Empty(empty)) => self.empty(place, empty),
            (Place::Overview, Model::Ready { overview, .. }) => div()
                .flex()
                .flex_col()
                .child(overview_page(t, overview, self.charge_section()))
                .child(self.mode_section(cx))
                .into_any_element(),
            (Place::Health, Model::Ready { health, .. }) => health_page(t, health),
        };
        div()
            // One scroll position per place, so each page opens at its top.
            .id(self.place.label())
            .size_full()
            .overflow_y_scroll()
            .px(px(32.))
            .py(px(24.))
            // Lines of prose stay short enough to read.
            .child(div().max_w(px(720.)).child(body))
            .into_any_element()
    }

    fn empty(&self, place: Place, empty: &Empty) -> AnyElement {
        let t = &self.theme;
        let page = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title(place.label()));
        match (empty, &self.start_failure) {
            (_, Some(failure)) => page
                .child(problem(t, format!("{}: {failure}.", text::START_FAILED)))
                .child(secondary(t, text::RETRY_HINT)),
            (Empty::Reading, None) => page.child(secondary(t, text::READING)),
            (Empty::NoBattery, None) => page
                .child(div().pt(px(8.)).child(text::NO_BATTERY))
                .child(secondary(t, text::NO_BATTERY_HINT)),
            (Empty::Failed(why), None) => page
                .child(problem(t, format!("{}: {why}.", text::READ_FAILED)))
                .child(secondary(t, text::RETRY_HINT)),
        }
        .into_any_element()
    }

    fn history_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let periods = div()
            .flex()
            .gap(px(4.))
            .children(Period::ALL.into_iter().map(|p| {
                choice(
                    p.label(),
                    p.label(),
                    self.period == p,
                    t,
                    cx.listener(move |this, _, _, cx| this.choose_period(p, cx)),
                )
            }));
        let list: AnyElement = match &self.apps {
            Apps::Loading => secondary(t, text::READING).into_any_element(),
            Apps::NoHistory => secondary(t, text::APPS_NO_HISTORY).into_any_element(),
            Apps::Failed(why) => {
                problem(t, format!("{}: {why}.", text::APPS_FAILED)).into_any_element()
            }
            Apps::Ready { summary: None, .. } => div().child(text::APPS_EMPTY).into_any_element(),
            Apps::Ready {
                summary: Some(summary),
                rows,
            } => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().child(summary.clone()))
                .child(div().flex().flex_col().children(rows.iter().map(|r| {
                    div()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .w(px(200.))
                                .flex_none()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(r.name.clone()),
                        )
                        .child(share_bar(t, r.permille))
                        .child(
                            div()
                                .w(px(56.))
                                .flex_none()
                                .text_right()
                                .child(format!("{}%", (r.permille + 5) / 10)),
                        )
                        .child(secondary(t, r.detail.clone()))
                })))
                .child(secondary(t, text::APPS_NOTE))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(title(text::HISTORY))
            .when(!self.busy.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(text::BUSY_NOW),
                        )
                        .children(self.busy.iter().enumerate().map(|(i, b)| {
                            let ignored = self.ignored.contains(&b.program);
                            let program = b.program.clone();
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(div().flex_1().child(b.line.clone()))
                                .child(choice(
                                    SharedString::from(format!("ignore-{i}")),
                                    if ignored {
                                        text::NOTIFY_AGAIN
                                    } else {
                                        text::DONT_NOTIFY
                                    },
                                    false,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        this.set_ignored(program.clone(), !ignored, cx)
                                    }),
                                ))
                        })),
                )
            })
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text::APPS),
                    )
                    .child(periods),
            )
            .child(list)
            .child(div().pt(px(8.)).flex().child(primary_button(
                "windows-usage",
                text::APPS_WINDOWS,
                t,
                |_, _, cx| cx.open_url(WINDOWS_BATTERY_USAGE),
            )))
            .child(div().pt(px(16.)).child(secondary(t, text::HISTORY_EMPTY)))
            .into_any_element()
    }

    /// Asks the database for the charge over the last day, off the window's thread.
    fn ask_charge(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.charge_asked += 1;
        self.charge_at = Some(Instant::now());
        let asked = self.charge_asked;
        let answer = cx.background_executor().spawn(async move {
            let to = now();
            let from =
                Timestamp::from_unix_ms(to.unix_ms().saturating_sub(
                    chart::SPAN.as_millis() as i64 + chart::BUCKET.as_millis() as i64,
                ));
            let points = db.charge_points(from, to, chart::BUCKET)?;
            Ok::<_, store::DbError>(chart::chart(&points, to.unix_ms()))
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if this.charge_asked != asked {
                    return;
                }
                let chart = match answer {
                    Ok(chart) => chart,
                    Err(e) => {
                        this.log.write(
                            Level::Warn,
                            &format!("history: charge chart ({})", e.class()),
                        );
                        Chart::default()
                    }
                };
                if this.charge.as_ref() != Some(&chart) {
                    this.charge = Some(chart);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn charge_section(&self) -> AnyElement {
        let t = &self.theme;
        let Some(chart) = &self.charge else {
            return div().into_any_element();
        };
        let body = if chart.is_empty() {
            div()
                .h(px(40.))
                .child(secondary(t, text::CHART_EMPTY))
                .into_any_element()
        } else {
            charge_chart(t, chart.clone()).into_any_element()
        };
        div()
            .pt(px(8.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text::LAST_DAY),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(10.)).rounded(px(2.)).bg(t.plugged))
                            .child(secondary(t, text::PLUGGED_IN_LEGEND)),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    /// Reads the power mode off the window's thread; the answer replaces what is shown.
    fn read_mode(&mut self, cx: &mut Context<Self>) {
        self.power_mode.asked += 1;
        let asked = self.power_mode.asked;
        let read = cx.background_executor().spawn(async move {
            (
                platform::mode::current().ok().flatten(),
                platform::mode::can_change(),
            )
        });
        cx.spawn(async move |this, cx| {
            let (mode, can_change) = read.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.power_mode;
                if state.asked != asked {
                    return;
                }
                if state.mode != mode || state.can_change != can_change {
                    // A change from elsewhere ends what Undo and the readback refer to.
                    if state.mode.is_some() && state.pending.is_none() {
                        state.previous = None;
                        state.did_not_hold = None;
                    }
                    state.mode = mode;
                    state.can_change = can_change;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Sets the power mode and reads it back (docs/adr/0006-power-mode.md).
    fn choose_mode(&mut self, mode: PowerMode, undo: bool, cx: &mut Context<Self>) {
        let state = &mut self.power_mode;
        if state.mode == Some(mode) || state.pending.is_some() {
            return;
        }
        let before = state.mode;
        state.pending = Some(mode);
        state.asked += 1;
        let asked = state.asked;
        let written = cx.background_executor().spawn(async move {
            platform::mode::set(mode)?;
            platform::mode::current()
        });
        cx.spawn(async move |this, cx| {
            let result = written.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.power_mode;
                state.pending = None;
                match result {
                    Ok(now) => {
                        if state.asked == asked {
                            state.mode = now;
                        }
                        state.did_not_hold = (now != Some(mode)).then_some(mode);
                        state.previous = if undo || now != Some(mode) {
                            None
                        } else {
                            before
                        };
                        this.log.write(
                            Level::Info,
                            if now == Some(mode) {
                                "power mode: changed"
                            } else {
                                "power mode: change did not hold"
                            },
                        );
                    }
                    Err(e) => {
                        state.did_not_hold = Some(mode);
                        this.log.write(
                            Level::Warn,
                            &format!("power mode: set failed ({:?})", e.kind()),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn mode_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let state = &self.power_mode;
        let Some(current) = state.mode else {
            return div().into_any_element();
        };
        let buttons = div()
            .flex()
            .gap(px(4.))
            .children(PowerMode::ALL.into_iter().map(|m| {
                let label = text::power_mode(m);
                if state.can_change {
                    choice(
                        label,
                        label,
                        current == m,
                        t,
                        cx.listener(move |this, _, _, cx| this.choose_mode(m, false, cx)),
                    )
                } else {
                    choice(label, label, current == m, t, |_, _, _| {})
                }
            }));
        let source = match self.on_ac {
            Some(true) => text::MODE_ON_AC,
            Some(false) => text::MODE_ON_BATTERY,
            None => text::MODE_SOURCE_UNKNOWN,
        };
        div()
            .pt(px(24.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text::POWER_MODE),
                    )
                    .child(buttons),
            )
            .child(secondary(t, source))
            .when_some(state.did_not_hold, |d, m| {
                d.child(problem(t, text::mode_did_not_hold(m, state.mode)))
            })
            .when_some(state.previous, |d, previous| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(secondary(t, text::mode_changed_from(previous)))
                        .child(choice(
                            "mode-undo",
                            text::UNDO,
                            false,
                            t,
                            cx.listener(move |this, _, _, cx| this.choose_mode(previous, true, cx)),
                        )),
                )
            })
            .when(!state.can_change, |d| {
                d.child(secondary(t, text::MODE_READ_ONLY))
                    .child(div().flex().child(choice(
                        "mode-settings",
                        text::OPEN_POWER_SETTINGS,
                        false,
                        t,
                        |_, _, cx| cx.open_url(WINDOWS_POWER_SETTINGS),
                    )))
            })
            .into_any_element()
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        self.settings_changes += 1;
        let generation = self.settings_changes;
        let settings = self.settings.clone();
        let writer = self.settings_writer.clone();
        let saved = cx
            .background_executor()
            .spawn(async move { writer.save(generation, &settings) });
        cx.spawn(async move |this, cx| {
            let result = saved.await;
            let _ = this.update(cx, |this, cx| {
                let problem = match result {
                    Ok(_) => None,
                    Err(e) => {
                        this.log.write(Level::Warn, "settings: cannot save");
                        Some(format!("{}.", crate::format::sentence(&e.to_string())))
                    }
                };
                if problem != this.settings_problem {
                    this.settings_problem = problem;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let s = &self.settings;
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(title(text::SETTINGS))
            .when_some(self.settings_problem.clone(), |d, p| d.child(problem(t, p)))
            .child(switch(
                "keep-in-tray",
                text::KEEP_IN_TRAY,
                text::KEEP_IN_TRAY_NOTE,
                s.keep_in_tray,
                t,
                cx.listener(|this, _, _, cx| {
                    this.change_settings(|s| s.keep_in_tray = !s.keep_in_tray, cx)
                }),
            ))
            .child(switch(
                "busy-notifications",
                text::BUSY_NOTIFICATIONS,
                text::BUSY_NOTIFICATIONS_NOTE,
                s.busy_notifications,
                t,
                cx.listener(|this, _, _, cx| {
                    this.change_settings(|s| s.busy_notifications = !s.busy_notifications, cx)
                }),
            ))
            .into_any_element()
    }

    fn notice_bars(&self) -> impl Iterator<Item = gpui::Div> + '_ {
        let t = self.theme;
        self.notices.iter().map(move |n| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(16.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(t.warning_bg)
                .text_color(t.warning)
                .child(SharedString::from(n.message.clone()))
                .child(div().text_size(px(12.)).child(n.hint))
        })
    }
}

fn now() -> Timestamp {
    collector::Clock::now(&collector::SystemClock)
}

const MENU_OPEN: u32 = 1;
const MENU_EXIT: u32 = 2;
/// A program is the subject of a notification at most this often (docs/adr/0004-app-usage.md).
const NOTIFY_AGAIN_AFTER: Duration = Duration::from_secs(3 * 3600);

/// The Windows power mode as last read, and what the user did with it.
#[derive(Debug, Default)]
struct ModeState {
    mode: Option<PowerMode>,
    can_change: bool,
    /// A mode being written now.
    pending: Option<PowerMode>,
    /// The mode before the user's last change, for Undo.
    previous: Option<PowerMode>,
    /// A mode the user picked that Windows did not keep.
    did_not_hold: Option<PowerMode>,
    /// Counts reads, so an older answer never replaces a newer one.
    asked: u64,
}

const WINDOWS_POWER_SETTINGS: &str = "ms-settings:powersleep";

/// The Settings page where Windows shows its own per-app battery use.
const WINDOWS_BATTERY_USAGE: &str = "ms-settings:batterysaver-usagedetails";

/// The logo for the navigation, decoded from the PNG built into the binary. `None` only if
/// that PNG were broken, which the tests rule out.
fn logo() -> Option<Arc<RenderImage>> {
    let png = include_bytes!("../../../assets/litebrisk-battery-64.png");
    let mut frame = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    // GPUI draws BGRA.
    for pixel in frame.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

fn hwnd(window: &Window) -> Option<std::num::NonZeroIsize> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd),
        _ => None,
    }
}

/// The title bar is drawn by Windows; failing to color it leaves it in the system's color,
/// which is cosmetic, so the error is dropped.
fn set_title_bar(window: &Window, theme: &Theme) {
    if let Some(hwnd) = hwnd(window) {
        let _ = platform::window::set_dark_title_bar(hwnd, theme.is_dark);
    }
}

fn problem(t: &Theme, message: String) -> gpui::Div {
    div()
        .mt(px(8.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(t.error_bg)
        .text_color(t.error)
        .child(message)
}

fn placeholder(t: &Theme, name: &'static str, body: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(title(name))
        .child(div().pt(px(8.)).child(text::NOT_YET))
        .child(secondary(t, body))
        .into_any_element()
}

fn overview_page(t: &Theme, overview: &Overview, chart: AnyElement) -> AnyElement {
    let percent = overview
        .percent
        .map_or_else(|| text::UNKNOWN.to_owned(), |p| format!("{p}%"));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(title(text::OVERVIEW))
        .child(
            div()
                .pt(px(16.))
                .pb(px(16.))
                .flex()
                .items_center()
                .gap(px(24.))
                .child(battery_gauge(t, overview.percent, overview.charging))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(40.))
                                .line_height(px(44.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(percent),
                        )
                        .child(
                            div()
                                .text_size(px(16.))
                                .text_color(t.text_muted)
                                .child(overview.state),
                        ),
                ),
        )
        .child(chart)
        .child(
            div().flex().flex_col().children(
                overview
                    .rows
                    .iter()
                    .map(|r| figure(t, r.label, r.value.clone(), r.note)),
            ),
        )
        .into_any_element()
}

fn health_page(t: &Theme, cards: &[HealthCard]) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(title(text::HEALTH))
        .children(cards.iter().map(|card| {
            div()
                .pt(px(16.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(16.))
                        .child(
                            div()
                                .text_size(px(40.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(
                                    card.health
                                        .clone()
                                        .unwrap_or_else(|| text::UNKNOWN.to_owned()),
                                ),
                        )
                        .child(div().text_size(px(16.)).child(card.title.clone())),
                )
                .when_some(card.capacity_permille, |d, permille| {
                    d.child(
                        div()
                            .pt(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(capacity_bar(t, permille))
                            .child(secondary(t, text::capacity_bar_note(permille))),
                    )
                })
                .when(!card.note.is_empty(), |d| {
                    d.child(div().pb(px(8.)).child(secondary(t, card.note)))
                })
                .children(
                    card.rows
                        .iter()
                        .map(|r| figure(t, r.label, r.value.clone(), r.note)),
                )
        }))
        .into_any_element()
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ShowOverview, _, cx| this.go(Place::Overview, cx)))
            .on_action(cx.listener(|this, _: &ShowHealth, _, cx| this.go(Place::Health, cx)))
            .on_action(cx.listener(|this, _: &ShowHistory, _, cx| this.go(Place::History, cx)))
            .on_action(cx.listener(|this, _: &ShowProfiles, _, cx| this.go(Place::Profiles, cx)))
            .on_action(
                cx.listener(|this, _: &ShowDiagnostics, _, cx| this.go(Place::Diagnostics, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowSettings, _, cx| this.go(Place::Settings, cx)))
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .size_full()
            .flex()
            .font_family(UI_FONT)
            .text_size(px(14.))
            .bg(t.frame)
            .text_color(t.text)
            .child(self.nav(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .py(px(6.))
                    .pr(px(6.))
                    .children(self.notice_bars())
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(t.bg)
                            .border_1()
                            .border_color(t.divider.opacity(if t.is_dark { 0.4 } else { 1. }))
                            .child(self.page(cx)),
                    ),
            )
    }
}

/// The window that opens instead of the shell when the data folder cannot be used.
pub(crate) struct StartupError {
    theme: Theme,
    failure: Failure,
    _appearance: Subscription,
}

/// Why the app could not start, and what the user can do about it.
pub(crate) struct Failure {
    pub(crate) title: &'static str,
    pub(crate) message: String,
    pub(crate) hint: &'static str,
}

impl StartupError {
    pub(crate) fn new(failure: Failure, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::for_system(window.appearance());
            set_title_bar(window, &this.theme);
            cx.notify();
        });
        let theme = Theme::for_system(window.appearance());
        set_title_bar(window, &theme);
        Self {
            theme,
            failure,
            _appearance: appearance,
        }
    }
}

impl Render for StartupError {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(32.))
            .font_family(UI_FONT)
            .text_size(px(14.))
            .bg(t.bg)
            .text_color(t.text)
            .child(title(self.failure.title))
            .child(problem(t, self.failure.message.clone()))
            .child(secondary(t, self.failure.hint))
            .child(div().pt(px(16.)).flex().child(primary_button(
                "close",
                text::CLOSE,
                t,
                cx.listener(|_, _, _, cx| cx.quit()),
            )))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_built_in_logo_decodes() {
        let logo = super::logo().expect("the logo PNG decodes");
        assert_eq!(logo.size(0).width.0, 64);
    }
}
