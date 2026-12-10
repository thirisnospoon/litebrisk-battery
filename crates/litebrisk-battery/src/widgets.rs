//! The few controls the window is built from, sized like the family's: 28 px controls, 13 px
//! text, 6 px corners. Each takes the theme it draws with.

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, ParentElement,
    PathBuilder, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, point, prelude::FluentBuilder, px, size, transparent_black,
};

use crate::chart::{Chart, Point};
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

/// A battery drawn filled to its charge, with the terminal on the right. The percentage is
/// always written next to it.
pub(crate) fn battery_gauge(theme: &Theme, percent: Option<u32>, charging: bool) -> Div {
    let level = percent.map_or(0., |p| p.min(100) as f32 / 100.);
    let fill = match percent {
        Some(p) if p <= 15 && !charging => theme.warning,
        _ => theme.fill,
    };
    let (width, height) = (112., 52.);
    div()
        .flex()
        .items_center()
        .flex_none()
        .child(
            div()
                .w(px(width))
                .h(px(height))
                .p(px(4.))
                .rounded(px(8.))
                .border_2()
                .border_color(theme.text_muted)
                .child(
                    div()
                        .h_full()
                        .w(px((width - 12.) * level))
                        .rounded(px(4.))
                        .bg(fill),
                ),
        )
        .child(
            div()
                .w(px(5.))
                .h(px(18.))
                .rounded_r(px(3.))
                .bg(theme.text_muted),
        )
}

/// The battery's full-charge capacity against its design capacity: the track is the design
/// capacity, the fill what is left of it. Above design, the track is full and a mark shows
/// where the design capacity ends.
pub(crate) fn capacity_bar(theme: &Theme, permille: u32) -> Div {
    const WIDTH: f32 = 360.;
    let above = permille > 1_000;
    let filled = if above {
        WIDTH
    } else {
        WIDTH * permille as f32 / 1_000.
    };
    let design_at = if above {
        WIDTH * 1_000. / permille as f32
    } else {
        WIDTH
    };
    div()
        .relative()
        .w(px(WIDTH))
        .h(px(12.))
        .rounded(px(6.))
        .bg(theme.selected)
        .child(div().h_full().w(px(filled)).rounded(px(6.)).bg(theme.fill))
        .when(above, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .left(px(design_at - 1.))
                    .w(px(2.))
                    .h(px(18.))
                    .bg(theme.text),
            )
        })
}

/// The charge over the last day: a line with the area under it, the time plugged in shaded
/// behind, gridlines at 0, 50 and 100%, and their labels. Gaps in the readings stay gaps.
pub(crate) fn charge_chart(theme: &Theme, chart: Chart) -> Div {
    const HEIGHT: f32 = 140.;
    let (line, area, grid, plugged) = (
        theme.fill,
        theme.fill.opacity(0.16),
        theme.divider,
        theme.plugged,
    );
    let plot = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let (x0, y0) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let at = |p: &Point| point(px(x0 + p.x * w), px(y0 + (1. - p.charge) * h));
            for l in &chart.lines {
                for pair in l.windows(2) {
                    if pair[0].on_ac {
                        let left = x0 + pair[0].x * w;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(left), px(y0)),
                                size(px((pair[1].x - pair[0].x) * w), px(h)),
                            ),
                            plugged,
                        ));
                    }
                }
            }
            for level in [0., 0.5, 1.] {
                let y = y0 + (1. - level) * h;
                window.paint_quad(fill(
                    Bounds::new(point(px(x0), px(y.min(y0 + h - 1.))), size(px(w), px(1.))),
                    grid,
                ));
            }
            for l in chart.lines.iter().filter(|l| l.len() >= 2) {
                let mut shape = PathBuilder::fill();
                shape.move_to(point(px(x0 + l[0].x * w), px(y0 + h)));
                for p in l {
                    shape.line_to(at(p));
                }
                shape.line_to(point(px(x0 + l[l.len() - 1].x * w), px(y0 + h)));
                shape.close();
                if let Ok(path) = shape.build() {
                    window.paint_path(path, area);
                }
                let mut stroke = PathBuilder::stroke(px(2.));
                stroke.move_to(at(&l[0]));
                for p in &l[1..] {
                    stroke.line_to(at(p));
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, line);
                }
            }
        },
    )
    .flex_1()
    .h(px(HEIGHT));
    let axis = |text: &'static str| {
        div()
            .text_size(px(11.))
            .text_color(theme.text_muted)
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(32.))
                        .h(px(HEIGHT))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .child(axis("100%"))
                        .child(axis("50%"))
                        .child(axis("0%")),
                )
                .child(plot),
        )
        .child(
            div()
                .pl(px(40.))
                .flex()
                .justify_between()
                .child(axis(text::CHART_START))
                .child(axis(text::CHART_MIDDLE))
                .child(axis(text::CHART_END)),
        )
}
