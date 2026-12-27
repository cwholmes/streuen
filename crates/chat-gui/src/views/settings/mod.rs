mod appearance;
mod identity;
mod media;

use gpui::{Context, FontWeight, div, prelude::*, px};

use crate::app::{SettingsSection, StreuenApp};
use crate::theme::ThemePalette;

impl StreuenApp {
    pub(crate) fn render_settings(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab_btn = |id: &'static str,
                       section: SettingsSection,
                       label: &'static str,
                       cx: &mut Context<Self>| {
            let active = self.settings_section == section;
            div()
                .id(id)
                .px(px(14.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .bg(if active {
                    palette.accent
                } else {
                    palette.surface_bg
                })
                .border_1()
                .border_color(if active {
                    palette.accent
                } else {
                    palette.border
                })
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_hover
                    } else {
                        palette.surface_hover
                    })
                })
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active {
                    palette.accent_fg
                } else {
                    palette.text_secondary
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_section = section;
                    cx.notify();
                }))
                .child(label)
        };

        let body = match self.settings_section {
            SettingsSection::Appearance => self
                .render_appearance_section(palette, cx)
                .into_any_element(),
            SettingsSection::Identity => {
                self.render_identity_section(palette, cx).into_any_element()
            }
            SettingsSection::MediaDevices => {
                self.render_media_section(palette, cx).into_any_element()
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px(px(28.0))
                    .py(px(16.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .bg(palette.surface_bg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(tab_btn(
                                "settings-tab-appearance",
                                SettingsSection::Appearance,
                                "Appearance & Theme",
                                cx,
                            ))
                            .child(tab_btn(
                                "settings-tab-identity",
                                SettingsSection::Identity,
                                "Identity & Network",
                                cx,
                            ))
                            .child(tab_btn(
                                "settings-tab-media",
                                SettingsSection::MediaDevices,
                                "Audio & Video Devices",
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("settings-body-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.settings_scroll)
                    .p(px(28.0))
                    .child(body),
            )
    }
}
