//! The main window: navigation on the left, the current place on the right.

use std::rc::{Rc, Weak};
use std::sync::Arc;

use collector::{Collector, HistoryState, Snapshot};
use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    RenderImage, SharedString, Styled, Subscription, Window, div, img, prelude::FluentBuilder, px,
};
use platform::window::VisibilityWatch;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use store::{Level, Log};

use crate::live::Receiver;
use crate::model::{self, Empty, HealthCard, Model, Notice, Overview};
use crate::theme::{Theme, UI_FONT};
use crate::widgets::{figure, nav_item, primary_button, secondary, title};
use crate::{
    FocusNext, FocusPrevious, ShowDiagnostics, ShowHealth, ShowHistory, ShowOverview, ShowProfiles,
    text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Overview,
    Health,
    History,
    Profiles,
    Diagnostics,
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
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Place::Overview => "Ctrl+1",
            Place::Health => "Ctrl+2",
            Place::History => "Ctrl+3",
            Place::Profiles => "Ctrl+4",
            Place::Diagnostics => "Ctrl+5",
        }
    }
}

/// What the app opened before its window.
pub(crate) struct Started {
    pub(crate) log: Arc<Log>,
    pub(crate) lock: store::FolderLock,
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
    _visibility: Option<VisibilityWatch>,
    _appearance: Subscription,
    _lock: store::FolderLock,
}

impl Shell {
    pub(crate) fn new(started: Started, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Started {
            log,
            lock,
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
        let visibility = collector.as_ref().and_then(|c| {
            let weak: Weak<Collector> = Rc::downgrade(c);
            let hwnd = hwnd(window)?;
            VisibilityWatch::start(hwnd, move |shown| {
                if let Some(c) = weak.upgrade() {
                    c.set_visible(shown);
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
            let _ = weak.update(cx, |this, _| this.stop());
            true
        });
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
            _visibility: visibility,
            _appearance: appearance,
            _lock: lock,
        };
        shell.apply_theme(window, cx);
        shell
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
        if model != self.model || notices != self.notices {
            self.model = model;
            self.notices = notices;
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
    }

    fn page(&self) -> AnyElement {
        let t = &self.theme;
        let body = match (self.place, &self.model) {
            (Place::History, _) => placeholder(t, text::HISTORY, text::HISTORY_EMPTY),
            (Place::Profiles, _) => placeholder(t, text::PROFILES, text::PROFILES_EMPTY),
            (Place::Diagnostics, _) => placeholder(t, text::DIAGNOSTICS, text::DIAGNOSTICS_EMPTY),
            (place, Model::Empty(empty)) => self.empty(place, empty),
            (Place::Overview, Model::Ready { overview, .. }) => overview_page(t, overview),
            (Place::Health, Model::Ready { health, .. }) => health_page(t, health),
        };
        div()
            .size_full()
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

fn overview_page(t: &Theme, overview: &Overview) -> AnyElement {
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
                .pb(px(8.))
                .flex()
                .items_baseline()
                .gap(px(16.))
                .child(
                    div()
                        .text_size(px(40.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(percent),
                )
                .child(div().text_size(px(16.)).child(overview.state)),
        )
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
                            .child(self.page()),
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
