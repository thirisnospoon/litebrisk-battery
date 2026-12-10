//! Colors and fonts. Surfaces and text are the family's (Litebrisk LLM, Litebrisk IDE); the
//! accent is the logo's green. Text colors keep 4.5:1 contrast against the backgrounds they
//! are used on.

use gpui::{Hsla, WindowAppearance, rgb};

pub(crate) const UI_FONT: &str = "Segoe UI";

#[derive(Debug, Clone, Copy)]
pub(crate) struct Theme {
    pub(crate) is_dark: bool,
    /// The window behind the panels: a little darker than everything on it.
    pub(crate) frame: Hsla,
    /// The panels and the content in them.
    pub(crate) bg: Hsla,
    pub(crate) divider: Hsla,
    pub(crate) text: Hsla,
    pub(crate) text_muted: Hsla,
    pub(crate) hover: Hsla,
    pub(crate) press: Hsla,
    /// The current item in the navigation.
    pub(crate) selected: Hsla,
    pub(crate) focus_ring: Hsla,
    /// The fill of a primary control, and the text on it.
    pub(crate) fill: Hsla,
    pub(crate) on_fill: Hsla,
    pub(crate) warning: Hsla,
    pub(crate) warning_bg: Hsla,
    pub(crate) error: Hsla,
    pub(crate) error_bg: Hsla,
    /// Behind the parts of a chart when the laptop was plugged in.
    pub(crate) plugged: Hsla,
}

impl Theme {
    pub(crate) fn light() -> Self {
        Self {
            is_dark: false,
            frame: rgb(0xe9ebef).into(),
            bg: rgb(0xffffff).into(),
            divider: rgb(0xdfe1e5).into(),
            text: rgb(0x1e1f22).into(),
            text_muted: rgb(0x5e6370).into(),
            hover: rgb(0xe6e8ed).into(),
            press: rgb(0xd3d5db).into(),
            selected: rgb(0xd3eee4).into(),
            focus_ring: rgb(0x1f8a6d).into(),
            fill: rgb(0x1a7259).into(),
            on_fill: rgb(0xffffff).into(),
            warning: rgb(0x8f5e00).into(),
            warning_bg: rgb(0xfff4d6).into(),
            error: rgb(0xc62828).into(),
            error_bg: rgb(0xfde8e8).into(),
            plugged: rgb(0xe3efe9).into(),
        }
    }

    pub(crate) fn dark() -> Self {
        Self {
            is_dark: true,
            frame: rgb(0x131416).into(),
            bg: rgb(0x1e1f22).into(),
            divider: rgb(0x393b40).into(),
            text: rgb(0xdfe1e5).into(),
            text_muted: rgb(0x989ba2).into(),
            hover: rgb(0x35373b).into(),
            press: rgb(0x43454a).into(),
            selected: rgb(0x1d4237).into(),
            focus_ring: rgb(0x3fbf98).into(),
            fill: rgb(0x1f7a61).into(),
            on_fill: rgb(0xffffff).into(),
            warning: rgb(0xe0b84a).into(),
            warning_bg: rgb(0x3d3423).into(),
            error: rgb(0xf75464).into(),
            error_bg: rgb(0x392123).into(),
            plugged: rgb(0x223a31).into(),
        }
    }

    /// The theme for the system's light or dark setting, which the app follows.
    pub(crate) fn for_system(system: WindowAppearance) -> Self {
        if matches!(
            system,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ) {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_system_setting() {
        assert!(!Theme::for_system(WindowAppearance::Light).is_dark);
        assert!(!Theme::for_system(WindowAppearance::VibrantLight).is_dark);
        assert!(Theme::for_system(WindowAppearance::Dark).is_dark);
        assert!(Theme::for_system(WindowAppearance::VibrantDark).is_dark);
    }

    /// WCAG relative luminance contrast of two colors.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        fn luminance(c: Hsla) -> f32 {
            let c = c.to_rgb();
            let channel = |v: f32| {
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
        }
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_is_readable_on_the_backgrounds_it_is_used_on() {
        for t in [Theme::light(), Theme::dark()] {
            for (fg, bg) in [
                (t.text, t.bg),
                (t.text, t.frame),
                (t.text_muted, t.frame),
                (t.text, t.selected),
                (t.text_muted, t.bg),
                (t.on_fill, t.fill),
                (t.warning, t.bg),
                (t.error, t.bg),
                (t.warning, t.warning_bg),
                (t.error, t.error_bg),
            ] {
                assert!(
                    contrast(fg, bg) >= 4.5,
                    "{fg:?} on {bg:?}: {}",
                    contrast(fg, bg)
                );
            }
            // A focus ring needs 3:1 against what it is drawn on.
            for bg in [t.bg, t.frame, t.selected] {
                assert!(contrast(t.focus_ring, bg) >= 3.0, "ring on {bg:?}");
            }
        }
    }
}
