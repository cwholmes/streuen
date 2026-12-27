use gpui::{Context, FontWeight, div, prelude::*, px, rgb};

use crate::app::StreuenApp;
use crate::theme::{AccentPreset, SurfaceTint, ThemeMode, ThemePalette};
use crate::views::{card_container, secondary_button};

impl StreuenApp {
    pub(super) fn render_appearance_section(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode_card = |id: &'static str,
                         mode: ThemeMode,
                         title: &'static str,
                         subtitle: &'static str,
                         preview_bg: u32,
                         preview_card: u32,
                         preview_text: u32,
                         cx: &mut Context<Self>| {
            let active = self.theme_config.mode == mode;
            div()
                .id(id)
                .flex_1()
                .p(px(14.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .bg(if active {
                    palette.accent_soft
                } else {
                    palette.input_bg
                })
                .border_2()
                .border_color(if active {
                    palette.accent
                } else {
                    palette.border
                })
                .hover(move |s| s.border_color(palette.accent))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_theme_mode(mode, cx);
                }))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .w_full()
                        .h(px(58.0))
                        .rounded(px(7.0))
                        .bg(rgb(preview_bg))
                        .p(px(8.0))
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(34.0))
                                .h_full()
                                .rounded(px(4.0))
                                .bg(rgb(preview_card)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h_full()
                                .rounded(px(4.0))
                                .bg(rgb(preview_card))
                                .p(px(6.0))
                                .flex()
                                .flex_col()
                                .justify_between()
                                .child(
                                    div()
                                        .w(px(64.0))
                                        .h(px(6.0))
                                        .rounded(px(3.0))
                                        .bg(rgb(preview_text)),
                                )
                                .child(
                                    div()
                                        .w(px(40.0))
                                        .h(px(8.0))
                                        .rounded(px(4.0))
                                        .bg(palette.accent),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.text_muted)
                                        .child(subtitle),
                                ),
                        )
                        .children(active.then(|| {
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(999.0))
                                .bg(palette.accent)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.accent_fg)
                                .child("Active")
                        })),
                )
        };

        let mut accent_row = div().flex().flex_row().flex_wrap().gap(px(10.0));
        for (idx, preset) in AccentPreset::ALL.iter().copied().enumerate() {
            let active = self.theme_config.accent == preset;
            accent_row = accent_row.child(
                div()
                    .id(("accent-swatch", idx))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .bg(if active {
                        palette.accent_soft
                    } else {
                        palette.input_bg
                    })
                    .border_2()
                    .border_color(if active {
                        palette.accent
                    } else {
                        palette.border
                    })
                    .hover(move |s| s.border_color(palette.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_accent_preset(preset, cx);
                    }))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .size(px(16.0))
                            .rounded(px(999.0))
                            .bg(rgb(preset.swatch_hex())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(palette.text_primary)
                            .child(preset.label()),
                    ),
            );
        }

        let mut surface_row = div().flex().flex_row().flex_wrap().gap(px(10.0));
        for (idx, tint) in SurfaceTint::ALL.iter().copied().enumerate() {
            let active = self.theme_config.surface == tint;
            surface_row = surface_row.child(
                div()
                    .id(("surface-tint", idx))
                    .flex_1()
                    .min_w(px(150.0))
                    .p(px(12.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .bg(if active {
                        palette.accent_soft
                    } else {
                        palette.input_bg
                    })
                    .border_2()
                    .border_color(if active {
                        palette.accent
                    } else {
                        palette.border
                    })
                    .hover(move |s| s.border_color(palette.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_surface_tint(tint, cx);
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(tint.label()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(tint.description()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .max_w(px(820.0))
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("Appearance Mode"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.text_muted)
                                            .child("Choose between Light and Dark mode. Saved automatically."),
                                    ),
                            )
                            .child(
                                secondary_button("theme-reset-btn", "Reset Defaults", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_theme(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(mode_card(
                                "mode-dark",
                                ThemeMode::Dark,
                                "☾ Dark",
                                "Easy on the eyes in low light",
                                0x111317,
                                0x1E232D,
                                0xE2E8F0,
                                cx,
                            ))
                            .child(mode_card(
                                "mode-light",
                                ThemeMode::Light,
                                "☀ Light",
                                "Clean daylight readability",
                                0xEEF2F6,
                                0xFFFFFF,
                                0x1E293B,
                                cx,
                            )),
                    ),
            )
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Accent Color"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("Applies to primary buttons, focus borders, active tabs, and highlights."),
                            ),
                    )
                    .child(accent_row),
            )
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Surface Palette"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("Adjust the background tone and border contrast."),
                            ),
                    )
                    .child(surface_row),
            )
    }
}
