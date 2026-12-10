//! The setup window: a green panel with the logo on the left, the steps on the right.
//! Install: Welcome (one click with the defaults) → Customize (folder, shortcuts) → Busy →
//! Done. Update: Busy, then the app starts again. Uninstall: Welcome (keep or delete the
//! data) → Busy → Done. Modify: Customize → Done.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, Image, ImageFormat, PathPromptOptions, SharedString,
    Window, WindowControlArea, div, img, linear_color_stop, linear_gradient, px, relative, rgb,
    rgba,
};
use install::payload::Payload;
use install::{Installed, Options, product};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Install,
    Update,
    Uninstall,
    Modify,
}

/// What this executable is.
#[derive(Debug)]
pub(crate) enum Start {
    /// A setup with the release in it.
    Carries { exe: PathBuf, payload: Payload },
    /// A setup whose payload cannot be read.
    Broken(String),
    /// The uninstaller.
    Bare,
}

#[derive(Clone, Debug, PartialEq)]
enum Page {
    Welcome,
    Customize,
    Busy,
    Done,
    Failed(String),
}

/// Set by the worker thread: the fraction done, the step, and at the end the result.
#[derive(Clone, Debug, Default)]
struct Progress {
    fraction: f32,
    step: String,
    result: Option<Result<(), String>>,
}

pub(crate) struct Setup {
    mode: Mode,
    start: Arc<Start>,
    page: Page,
    dir: PathBuf,
    options: Options,
    /// The installed version, for "Update" wording.
    existing: Option<String>,
    progress: Arc<Mutex<Progress>>,
    /// The bar as drawn, easing toward the reported fraction.
    shown: f32,
    launch: bool,
    delete_data: bool,
    /// The data folder and the pointer a move left, for the uninstall pages.
    data: Option<(PathBuf, Option<PathBuf>)>,
    /// The app is running from the folder: the step waits for the user to exit it.
    blocked: bool,
    logo: Arc<Image>,
}

const ICONS: &str = "Segoe MDL2 Assets";
const UI: &str = "Segoe UI";

// The app's dark theme and its green accent.
fn surface() -> Hsla {
    rgb(0x131416).into()
}
fn card() -> Hsla {
    rgb(0x1e1f22).into()
}
fn card_hover() -> Hsla {
    rgb(0x26282c).into()
}
fn line() -> Hsla {
    rgb(0x393b40).into()
}
fn text() -> Hsla {
    rgb(0xdfe1e5).into()
}
fn muted() -> Hsla {
    rgb(0x989ba2).into()
}
fn accent() -> Hsla {
    rgb(0x1f7a61).into()
}
fn bright() -> Hsla {
    rgb(0x3fbf98).into()
}
fn danger() -> Hsla {
    rgb(0xf75464).into()
}

fn glyph(code: &'static str, size: f32, color: Hsla) -> gpui::Div {
    div()
        .font_family(ICONS)
        .text_size(px(size))
        .text_color(color)
        .child(code)
}

impl Setup {
    pub(crate) fn new(
        mode: Mode,
        start: Start,
        installed: Option<Installed>,
        cx: &mut Context<Self>,
    ) -> Self {
        let dir = installed
            .as_ref()
            .map(|i| i.dir.clone())
            .or_else(install::default_dir)
            .unwrap_or_else(|| PathBuf::from(r"C:\Litebrisk Battery"));
        let page = match (&start, mode) {
            (Start::Broken(e), _) => {
                Page::Failed(format!("This setup is damaged ({e}). Download it again."))
            }
            (Start::Bare, Mode::Install | Mode::Update) => {
                Page::Failed("This setup carries nothing to install. Download it again.".into())
            }
            (_, Mode::Modify) if installed.is_none() => {
                Page::Failed(format!("{} is not installed.", product::NAME))
            }
            (_, Mode::Uninstall) if installed.is_none() => Page::Done,
            (_, Mode::Modify) => Page::Customize,
            _ => Page::Welcome,
        };
        let data = installed
            .as_ref()
            .and_then(|i| install::data_folder(&i.dir));
        let mut setup = Self {
            mode,
            start: Arc::new(start),
            page,
            options: installed
                .as_ref()
                .map_or_else(Options::default, |i| i.options),
            existing: installed.map(|i| i.version),
            dir,
            progress: Arc::default(),
            shown: 0.,
            launch: true,
            delete_data: false,
            data,
            blocked: false,
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../assets/litebrisk-battery.png").to_vec(),
            )),
        };
        if mode == Mode::Update && setup.page == Page::Welcome {
            setup.begin(cx);
        }
        setup
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.blocked = !install::running_in(&self.dir).is_empty();
        if self.blocked {
            self.page = if self.mode == Mode::Modify {
                Page::Customize
            } else {
                Page::Welcome
            };
            cx.notify();
            return;
        }
        self.page = Page::Busy;
        self.shown = 0.;
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = Progress {
            step: "Starting".into(),
            ..Progress::default()
        };
        let (mode, dir, options, start, progress) = (
            self.mode,
            self.dir.clone(),
            self.options,
            self.start.clone(),
            self.progress.clone(),
        );
        let delete = self.delete_data.then(|| self.data.clone()).flatten();
        std::thread::spawn(move || {
            let report = |fraction: f32, step: &str| {
                let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
                p.fraction = fraction;
                p.step = step.to_owned();
            };
            let result = match (mode, start.as_ref()) {
                (Mode::Install | Mode::Update, Start::Carries { exe, payload }) => {
                    crate::install_here(exe, payload, &dir, options, &report)
                }
                (Mode::Modify, _) => install::modify(&dir, options).map_err(|e| e.to_string()),
                (Mode::Uninstall, _) => install::uninstall(&dir, &report)
                    .and_then(|()| match &delete {
                        Some((folder, pointer)) => {
                            report(0.95, "Deleting the data folder");
                            install::delete_data(folder, pointer.as_deref())
                        }
                        None => Ok(()),
                    })
                    .map_err(|e| e.to_string()),
                _ => Err("This setup carries nothing to install.".into()),
            };
            progress.lock().unwrap_or_else(|e| e.into_inner()).result = Some(result);
        });
        // Redraws only while the work runs: the bar eases toward the reported fraction.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let going = this.update(cx, |this, cx| this.tick(cx)).unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// One frame of the busy page; false when the work is over.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Progress {
            fraction, result, ..
        } = self
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.shown += (fraction - self.shown) * 0.2;
        if let Some(result) = result.filter(|_| self.shown > 0.98) {
            self.shown = 1.;
            self.page = match result {
                Ok(()) => Page::Done,
                Err(e) => Page::Failed(e),
            };
            if self.mode == Mode::Update && self.page == Page::Done {
                crate::launch(&self.dir);
                cx.quit();
            }
        }
        cx.notify();
        self.page == Page::Busy
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Install here".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    // A parent folder gets its own app folder, as installers do.
                    this.dir = if p
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(product::NAME))
                    {
                        p
                    } else {
                        p.join(product::NAME)
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Install && self.launch && self.page == Page::Done {
            crate::launch(&self.dir);
        }
        window.remove_window();
        cx.quit();
    }

    fn version(&self) -> String {
        match self.mode {
            Mode::Install | Mode::Update => env!("CARGO_PKG_VERSION").to_owned(),
            _ => self.existing.clone().unwrap_or_default(),
        }
    }

    fn panel(&self) -> impl IntoElement {
        let line_text = match self.mode {
            Mode::Install if self.existing.is_some() => {
                "Your history and settings stay as they are."
            }
            Mode::Install | Mode::Update => {
                "See how your battery is doing and make it last longer."
            }
            Mode::Uninstall => "Your battery history stays unless you choose otherwise.",
            Mode::Modify => "Change where the app's shortcuts are.",
        };
        let circle = |size: f32, x: f32, y: f32, color: u32| {
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .size(px(size))
                .rounded_full()
                .bg(rgba(color))
        };
        div()
            .relative()
            .w(px(260.))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(linear_gradient(
                160.,
                linear_color_stop(rgb(0x1f7a61), 0.),
                linear_color_stop(rgb(0x0c2e25), 1.),
            ))
            .child(circle(240., -90., -80., 0x3fbf9833))
            .child(circle(200., 130., 300., 0x9be8cf22))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .h(px(40.))
                    .occlude()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .absolute()
                    .left(px(32.))
                    .right(px(24.))
                    .top(px(96.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(img(self.logo.clone()).size(px(72.)))
                    .child(
                        div()
                            .text_size(px(28.))
                            .line_height(px(34.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui::white())
                            .child(product::NAME),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(21.))
                            .text_color(rgba(0xffffffcc))
                            .child(line_text),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(32.))
                    .bottom(px(24.))
                    .flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgba(0xffffff22))
                            .text_size(px(12.))
                            .text_color(gpui::white())
                            .child(self.version()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgba(0xffffff99))
                            .child("MIT or Apache-2.0"),
                    ),
            )
    }

    fn caption(&self) -> impl IntoElement {
        let button =
            |id: &'static str, area: WindowControlArea, code: &'static str, hover: Hsla| {
                div()
                    .id(id)
                    .occlude()
                    .w(px(46.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(area)
                    .hover(move |s| s.bg(hover))
                    .child(glyph(code, 10., muted()))
            };
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(32.))
            .flex()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .occlude()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(button(
                "min",
                WindowControlArea::Min,
                "\u{E921}",
                card_hover(),
            ))
            .child(button(
                "close",
                WindowControlArea::Close,
                "\u{E8BB}",
                rgb(0xc42b1c).into(),
            ))
    }

    fn primary(
        id: &'static str,
        label: &'static str,
        tone: Hsla,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(36.))
            .px(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(tone)
            .hover(|s| s.opacity(0.9))
            .active(|s| s.opacity(0.8))
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    fn secondary(
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(36.))
            .px(px(16.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(muted())
            .hover(|s| s.text_color(text()).bg(card()))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    fn switch(on: bool) -> impl IntoElement {
        div()
            .w(px(36.))
            .h(px(20.))
            .rounded_full()
            .flex_none()
            .p(px(3.))
            .flex()
            .when(on, |d| d.justify_end().bg(accent()))
            .when(!on, |d| d.bg(line()))
            .child(div().size(px(14.)).rounded_full().bg(gpui::white()))
    }

    fn toggle_card(
        id: &'static str,
        code: &'static str,
        title: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: fn(&mut Options),
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(card())
            .border_1()
            .border_color(if on {
                rgba(0x3fbf9855)
            } else {
                rgba(0x00000000)
            })
            .cursor_pointer()
            .hover(|s| s.bg(card_hover()))
            .child(glyph(code, 16., if on { bright() } else { muted() }))
            .child(
                div()
                    .flex_1()
                    .text_size(px(14.))
                    .text_color(text())
                    .child(title),
            )
            .child(div().text_size(px(12.)).text_color(muted()).child(if on {
                "On"
            } else {
                "Off"
            }))
            .child(Self::switch(on))
            .on_click(cx.listener(move |this, _, _, cx| {
                flip(&mut this.options);
                cx.notify();
            }))
    }

    fn checkbox(
        id: &'static str,
        on: bool,
        label: SharedString,
        note: Option<SharedString>,
        cx: &mut Context<Self>,
        flip: fn(&mut Self),
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_start()
            .gap(px(10.))
            .cursor_pointer()
            .child(
                div()
                    .mt(px(1.))
                    .size(px(18.))
                    .flex_none()
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(on, |d| {
                        d.bg(accent()).child(glyph("\u{E73E}", 11., gpui::white()))
                    })
                    .when(!on, |d| d.border_1().border_color(muted())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).text_color(text()).child(label))
                    .when_some(note, |d, note| {
                        d.child(div().text_size(px(12.)).text_color(muted()).child(note))
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                flip(this);
                cx.notify();
            }))
    }

    fn heading(title: impl Into<SharedString>, sub: impl Into<SharedString>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text())
                    .child(title.into()),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(muted())
                    .child(sub.into()),
            )
    }

    fn blocked_note(&self) -> Option<impl IntoElement> {
        self.blocked.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(rgba(0xf754641f))
                .child(glyph("\u{E7BA}", 14., danger()))
                .child(div().text_size(px(14.)).text_color(text()).child(format!(
                    "{} is running. Exit it from its icon in the notification area, then try again.",
                    product::NAME
                )))
        })
    }

    fn welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let dir = self.dir.display().to_string();
        let (title, sub, go): (String, String, &'static str) = match self.mode {
            Mode::Uninstall => (
                format!("Uninstall {}", product::NAME),
                format!("Removes the app from {dir}, its shortcuts and its entry in Apps."),
                "Uninstall",
            ),
            Mode::Update => (
                format!("Update to {}", env!("CARGO_PKG_VERSION")),
                format!("{} is still running from {dir}.", product::NAME),
                "Update",
            ),
            _ if self.existing.is_some() => (
                format!("Update to {}", env!("CARGO_PKG_VERSION")),
                format!(
                    "{} {} is installed in {dir}. The update replaces its files.",
                    product::NAME,
                    self.existing.clone().unwrap_or_default()
                ),
                "Update",
            ),
            _ => (
                "Ready to install".to_owned(),
                format!(
                    "Goes to {dir} for your account only: no administrator rights, no restart."
                ),
                "Install",
            ),
        };
        let uninstall = self.mode == Mode::Uninstall;
        let mut summary: Vec<(&'static str, &'static str)> = Vec::new();
        if !uninstall {
            if self.options.start_menu {
                summary.push(("\u{E71D}", "Shortcut in the Start menu"));
            }
            if self.options.desktop {
                summary.push(("\u{E7F4}", "Shortcut on the desktop"));
            }
            summary.push((
                "\u{E8B7}",
                "History and settings in your profile, never in the app's folder",
            ));
        }
        let data_note: Option<SharedString> = self
            .data
            .as_ref()
            .map(|(folder, _)| folder.display().to_string().into());
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(20.))
            .child(Self::heading(title, sub))
            .when(!summary.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .children(summary.into_iter().map(|(code, label)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(rgba(0x1f7a6133))
                                        .child(glyph(code, 13., bright())),
                                )
                                .child(div().text_size(px(14.)).text_color(text()).child(label))
                        })),
                )
            })
            .when(uninstall, |d| {
                d.child(Self::checkbox(
                    "delete-data",
                    self.delete_data,
                    "Also delete the battery history and settings".into(),
                    data_note,
                    cx,
                    |s| {
                        s.delete_data = !s.delete_data;
                    },
                ))
            })
            .children(self.blocked_note())
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(self.mode == Mode::Install, |d| {
                        d.child(Self::secondary(
                            "customize",
                            "Customize",
                            cx,
                            |this, _, cx| {
                                this.page = Page::Customize;
                                cx.notify();
                            },
                        ))
                    })
                    .child(div().flex_1())
                    .child(Self::secondary("cancel", "Cancel", cx, |_, window, cx| {
                        window.remove_window();
                        cx.quit();
                    }))
                    .child(Self::primary(
                        "go",
                        go,
                        if uninstall {
                            rgb(0xc62828).into()
                        } else {
                            accent()
                        },
                        cx,
                        |this, _, cx| this.begin(cx),
                    )),
            )
            .into_any_element()
    }

    fn customize(&self, cx: &mut Context<Self>) -> AnyElement {
        let modify = self.mode == Mode::Modify;
        let go = if modify {
            "Apply"
        } else if self.existing.is_some() {
            "Update"
        } else {
            "Install"
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(16.))
            .child(Self::heading(
                if modify { "Change the shortcuts" } else { "Customize" },
                "This can be changed later in Settings › Apps › Installed apps › Litebrisk Battery › Modify.",
            ))
            .when(!modify && self.existing.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(card())
                        .child(glyph("\u{E8B7}", 15., muted()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_size(px(14.))
                                .text_color(text())
                                .child(self.dir.display().to_string()),
                        )
                        .child(
                            div()
                                .id("change-dir")
                                .px(px(12.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(bright())
                                .bg(rgba(0x1f7a6133))
                                .hover(|s| s.bg(rgba(0x1f7a6155)))
                                .child("Change")
                                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(Self::toggle_card(
                        "opt-start",
                        "\u{E71D}",
                        "Shortcut in the Start menu",
                        self.options.start_menu,
                        cx,
                        |o| o.start_menu = !o.start_menu,
                    ))
                    .child(Self::toggle_card(
                        "opt-desktop",
                        "\u{E7F4}",
                        "Shortcut on the desktop",
                        self.options.desktop,
                        cx,
                        |o| o.desktop = !o.desktop,
                    )),
            )
            .children(self.blocked_note())
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(!modify, |d| {
                        d.child(Self::secondary("back", "Back", cx, |this, _, cx| {
                            this.page = Page::Welcome;
                            cx.notify();
                        }))
                    })
                    .child(div().flex_1())
                    .child(Self::primary("go2", go, accent(), cx, |this, _, cx| this.begin(cx))),
            )
            .into_any_element()
    }

    fn busy(&self) -> AnyElement {
        let step = self
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .step
            .clone();
        let title = match self.mode {
            Mode::Install if self.existing.is_some() => "Updating",
            Mode::Install => "Installing",
            Mode::Update => "Updating",
            Mode::Uninstall => "Removing",
            Mode::Modify => "Applying",
        };
        let percent = (self.shown * 100.).round().clamp(0., 100.);
        div()
            .flex()
            .flex_col()
            .size_full()
            .justify_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(text())
                            .child(format!("{percent}%")),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(8.))
                    .w_full()
                    .rounded_full()
                    .bg(card())
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(self.shown.max(0.02)))
                            .rounded_full()
                            .bg(linear_gradient(
                                90.,
                                linear_color_stop(accent(), 0.),
                                linear_color_stop(bright(), 1.),
                            )),
                    ),
            )
            .child(div().text_size(px(14.)).text_color(muted()).child(step))
            .into_any_element()
    }

    fn done(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, sub): (String, String) = match self.mode {
            Mode::Install | Mode::Update if self.existing.is_some() => (
                "Updated".into(),
                format!("{} {} is ready.", product::NAME, env!("CARGO_PKG_VERSION")),
            ),
            Mode::Install | Mode::Update => (
                "Installed".into(),
                format!("Find {} in the Start menu.", product::NAME),
            ),
            Mode::Uninstall if self.existing.is_none() => (
                "Nothing to remove".into(),
                format!("{} is not installed for this account.", product::NAME),
            ),
            Mode::Uninstall => (
                format!("{} is removed", product::NAME),
                match (&self.data, self.delete_data) {
                    (_, true) => "Its history and settings are deleted too.".into(),
                    (Some((folder, _)), false) => format!(
                        "Your battery history and settings stay in {} for a later install. Delete the folder to remove them.",
                        folder.display()
                    ),
                    (None, false) => {
                        "Your battery history and settings stay for a later install.".into()
                    }
                },
            ),
            Mode::Modify => ("Saved".into(), "The shortcuts are updated.".into()),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(20.))
            .child(div().flex_1())
            .child(
                div()
                    .size(px(56.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent())
                    .child(glyph("\u{E73E}", 24., gpui::white())),
            )
            .child(Self::heading(title, sub))
            .when(self.mode == Mode::Install, |d| {
                d.child(Self::checkbox(
                    "launch",
                    self.launch,
                    format!("Open {} now", product::NAME).into(),
                    None,
                    cx,
                    |s| s.launch = !s.launch,
                ))
            })
            .child(div().flex_1())
            .child(div().flex().child(div().flex_1()).child(Self::primary(
                "finish",
                "Finish",
                accent(),
                cx,
                |this, window, cx| {
                    this.finish(window, cx);
                },
            )))
            .into_any_element()
    }

    fn failed(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        let can_retry =
            matches!(self.start.as_ref(), Start::Carries { .. }) || self.mode != Mode::Install;
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(16.))
            .child(div().flex_1())
            .child(
                div()
                    .size(px(56.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0xf7546426))
                    .child(glyph("\u{E783}", 24., danger())),
            )
            .child(Self::heading("Setup could not finish", message.to_owned()))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1())
                    .child(Self::secondary(
                        "close-fail",
                        "Close",
                        cx,
                        |_, window, cx| {
                            window.remove_window();
                            cx.quit();
                        },
                    ))
                    .when(can_retry, |d| {
                        d.child(Self::primary(
                            "retry",
                            "Try again",
                            accent(),
                            cx,
                            |this, _, cx| {
                                this.begin(cx);
                            },
                        ))
                    }),
            )
            .into_any_element()
    }
}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page.clone() {
            Page::Welcome => self.welcome(cx),
            Page::Customize => self.customize(cx),
            Page::Busy => self.busy(),
            Page::Done => self.done(cx),
            Page::Failed(e) => self.failed(&e, cx),
        };
        div()
            .size_full()
            .flex()
            .bg(surface())
            .font_family(UI)
            .text_color(text())
            .child(self.panel())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.caption())
                    .child(
                        div()
                            .size_full()
                            .pt(px(48.))
                            .pb(px(24.))
                            .px(px(32.))
                            .child(page),
                    ),
            )
    }
}
