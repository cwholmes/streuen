use gpui::{Div, FontWeight, Hsla, MouseButton, SharedString, Stateful, div, prelude::*, px};

use crate::theme::ThemePalette;

pub(crate) fn primary_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    palette: ThemePalette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(14.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(palette.accent)
        .hover(move |s| s.bg(palette.accent_hover))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.accent_fg)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

pub(crate) fn secondary_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    palette: ThemePalette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(palette.surface_bg)
        .border_1()
        .border_color(palette.border)
        .hover(move |s| s.bg(palette.surface_hover))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text_primary)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

pub(crate) fn danger_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    palette: ThemePalette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(palette.danger)
        .hover(|s| s.opacity(0.9))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.danger_fg)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

pub(crate) fn pill_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(|s| s.opacity(0.9))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

pub(crate) fn card_container(palette: ThemePalette) -> Div {
    div()
        .rounded(px(12.0))
        .bg(palette.surface_bg)
        .border_1()
        .border_color(palette.border)
        .p(px(18.0))
}

pub(crate) fn vu_meter_bar(
    level: u8,
    speaking: bool,
    muted: bool,
    width: gpui::Pixels,
    palette: ThemePalette,
) -> Div {
    let clamped = level.min(100) as f32 / 100.0;
    let fill_color = if muted {
        palette.text_muted
    } else if speaking {
        palette.success
    } else {
        palette.accent
    };

    div()
        .w(width)
        .h(px(8.0))
        .rounded(px(999.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(width * clamped)
                .rounded(px(999.0))
                .bg(fill_color),
        )
}

pub(crate) fn stop_click_propagation(el: Div) -> Div {
    el.on_mouse_down(MouseButton::Left, |_, _, cx| {
        cx.stop_propagation();
    })
}
