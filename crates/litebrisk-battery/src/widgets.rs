//! The few controls the window is built from, sized like the family's: 28 px controls, 13 px
//! text, 6 px corners. Each takes the theme it draws with.

use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, px, transparent_black,
};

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
