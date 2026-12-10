//! The few controls the window is built from, sized like the family's: 28 px controls, 13 px
//! text, 6 px corners. Each takes the theme it draws with.

use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
    transparent_black,
};

use crate::text;
use crate::theme::Theme;

/// A row in the navigation: focusable, clicked with the mouse or Enter, a ring shows focus.
pub(crate) fn nav_item(
    id: impl Into<ElementId>,
    label: &'static str,
    shortcut: &'static str,
    selected: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (hover, press, ring) = (theme.hover, theme.press, theme.focus_ring);
    let row = div()
        .id(id)
        .tab_index(0)
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .focus(move |s| s.border_color(ring))
        .cursor_pointer()
        .text_size(px(14.))
        .on_click(on_click)
        .child(div().flex_1().child(label))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(shortcut),
        );
    if selected {
        row.bg(theme.selected).font_weight(FontWeight::SEMIBOLD)
    } else {
        row.hover(move |s| s.bg(hover)).active(move |s| s.bg(press))
    }
}

/// The one main action on a page.
pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: &'static str,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (fill, ring) = (theme.fill, theme.focus_ring);
    div()
        .id(id)
        .tab_index(0)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(fill)
        .bg(fill)
        .text_color(theme.on_fill)
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |s| s.bg(fill.opacity(0.88)))
        .active(move |s| s.bg(fill.opacity(0.76)))
        .focus(move |s| s.border_color(ring))
        .on_click(on_click)
        .child(label)
}

pub(crate) fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(crate) fn secondary(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// A label and its value on one line, with an optional explanation under the value.
pub(crate) fn figure(
    theme: &Theme,
    label: &'static str,
    value: String,
    note: Option<&'static str>,
) -> Div {
    div()
        .flex()
        .gap(px(16.))
        .py(px(8.))
        .border_b_1()
        .border_color(theme.divider)
        .child(
            div()
                .w(px(180.))
                .flex_none()
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(value)
                .children(note.map(|n| secondary(theme, n))),
        )
}

/// One of a few options side by side, such as a period; the chosen one is filled.
pub(crate) fn choice(
    id: impl Into<ElementId>,
    label: &'static str,
    selected: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (hover, press, ring) = (theme.hover, theme.press, theme.focus_ring);
    let item = div()
        .id(id)
        .tab_index(0)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .focus(move |s| s.border_color(ring))
        .cursor_pointer()
        .text_size(px(13.))
        .on_click(on_click)
        .child(label);
    if selected {
        item.bg(theme.selected).font_weight(FontWeight::SEMIBOLD)
    } else {
        item.hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
    }
}

/// A horizontal bar filled to a share given in tenths of a percent. The number is always
/// shown next to it: the bar is never the only cue.
pub(crate) fn share_bar(theme: &Theme, permille: u32) -> Div {
    let filled = permille.min(1_000) as f32 / 1_000.;
    div()
        .w(px(160.))
        .h(px(8.))
        .flex_none()
        .rounded(px(4.))
        .bg(theme.selected)
        .child(
            div()
                .h_full()
                .w(px(160. * filled))
                .rounded(px(4.))
                .bg(theme.fill),
        )
}

/// A setting that is on or off: a box with a check mark, the label, and a line about what it
/// does. The mark and the "On" or "Off" text carry the state, not the color alone.
pub(crate) fn switch(
    id: impl Into<ElementId>,
    label: &'static str,
    note: &'static str,
    on: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (hover, ring) = (theme.hover, theme.focus_ring);
    let mark = div()
        .size(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if on { theme.fill } else { theme.text_muted })
        .text_size(px(12.))
        .text_color(theme.on_fill)
        .when(on, |d| d.bg(theme.fill).child("\u{2713}"));
    div()
        .id(id)
        .tab_index(0)
        .flex()
        .items_start()
        .gap(px(12.))
        .p(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .focus(move |s| s.border_color(ring))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(div().pt(px(2.)).child(mark))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(label)
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(note),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(if on { text::ON } else { text::OFF }),
        )
}
