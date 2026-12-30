use gpui::{Div, FontWeight, Hsla, MouseButton, Pixels, SharedString, Stateful, div, prelude::*, px};
use streuen_call_ui::gpui::icons::{ICON_TOOLTIP_DELAY, IconKind, render_icon, tooltip_view};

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

#[derive(Clone, Copy)]
pub(crate) struct IconButtonStyle {
    pub bg: Hsla,
    pub hover_bg: Hsla,
    pub fg: Hsla,
    pub border: Hsla,
    pub button_size: Pixels,
    pub icon_size: Pixels,
}

impl IconButtonStyle {
    pub(crate) fn surface(bg: Hsla, palette: ThemePalette) -> Self {
        Self {
            bg,
            hover_bg: palette.surface_hover,
            fg: palette.text_primary,
            border: palette.border,
            button_size: px(30.0),
            icon_size: px(16.0),
        }
    }

    pub(crate) fn danger_active(palette: ThemePalette) -> Self {
        Self {
            bg: palette.danger_soft,
            hover_bg: palette.danger_soft,
            fg: palette.danger,
            border: palette.danger,
            button_size: px(30.0),
            icon_size: px(16.0),
        }
    }

    pub(crate) fn accent_active(palette: ThemePalette) -> Self {
        Self {
            bg: palette.accent,
            hover_bg: palette.accent_hover,
            fg: palette.accent_fg,
            border: palette.accent,
            button_size: px(30.0),
            icon_size: px(16.0),
        }
    }

    pub(crate) fn ghost(
        fg: Hsla,
        button_size: Pixels,
        icon_size: Pixels,
        palette: ThemePalette,
    ) -> Self {
        Self {
            bg: gpui::transparent_black(),
            hover_bg: palette.surface_hover,
            fg,
            border: gpui::transparent_black(),
            button_size,
            icon_size,
        }
    }
}

pub(crate) fn icon_button(
    id: impl Into<gpui::ElementId>,
    icon: IconKind,
    tooltip: impl Into<SharedString>,
    style: IconButtonStyle,
    palette: ThemePalette,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(style.button_size)
        .rounded(px(7.0))
        .cursor_pointer()
        .bg(style.bg)
        .border_1()
        .border_color(style.border)
        .hover(move |s| s.bg(style.hover_bg))
        .flex()
        .items_center()
        .justify_center()
        .tooltip_show_delay(ICON_TOOLTIP_DELAY)
        .tooltip(tooltip_view(
            tooltip,
            palette.surface_elevated,
            palette.border_strong,
            palette.text_primary,
        ))
        .child(render_icon(icon, style.icon_size, style.fg))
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
