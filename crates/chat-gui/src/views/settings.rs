use gpui::{Context, FontWeight, ObjectFit, div, img, prelude::*, px, rgb};
use streuen_chat::MediaDeviceInfo;

use crate::app::{SettingsSection, StreuenApp};
use crate::theme::{AccentPreset, SurfaceTint, ThemeMode, ThemePalette};
use crate::views::{card_container, pill_button, primary_button, secondary_button, vu_meter_bar};

type SettingsAction = Box<dyn Fn(&mut StreuenApp, &mut Context<StreuenApp>)>;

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
            // Top Settings Header + Section Tabs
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
            // Scrollable section body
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

    fn render_appearance_section(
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
                // Mini theme preview mockup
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
            // Mode card (Light / Dark)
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
            // Accent Color Card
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
            // Surface Tint Card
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

    fn render_identity_section(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let listen_summary = if self.listen_addrs.is_empty() {
            "(initializing...)".to_string()
        } else {
            self.listen_addrs
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };

        let at_rest_status = if std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty())
            .is_some()
        {
            "Encrypted (Argon2id + AES-256-GCM)"
        } else {
            "0600 file perms (set STREUEN_PASSPHRASE to encrypt at rest)"
        };

        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_muted)
                        .flex_shrink_0()
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(value),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .max_w(px(820.0))
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Identity & Network Status"),
                    )
                    .child(row("Display Name", self.display_name.clone()))
                    .child(row("Root UserId", self.local_user_id.to_string()))
                    .child(row("Device PeerId", self.device_peer_id.to_base58()))
                    .child(row(
                        "E2EE Suite",
                        "X25519+ML-KEM-1024 · ML-DSA-65+Ed25519 · AES-256-GCM".to_string(),
                    ))
                    .child(row("Storage At Rest", at_rest_status.to_string()))
                    .child(row(
                        "Linked Devices / Connected Peers",
                        format!("{} device(s) · {} peer(s)", self.linked_devices, self.connected_peers),
                    ))
                    .child(row("Listen Addresses", listen_summary)),
            )
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Identity & Pairing Actions"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                primary_button(
                                    "id-copy-contact",
                                    "Copy Contact Ticket",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_contact_ticket(cx);
                                })),
                            )
                            .child(
                                secondary_button("id-copy-peer", "Copy Device PeerId", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_device_peer_id(cx);
                                    })),
                            )
                            .child(
                                secondary_button("id-copy-uid", "Copy Root UserId", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_user_id(cx);
                                    })),
                            )
                            .child(
                                secondary_button(
                                    "id-gen-pairing",
                                    "Generate & Copy Device Pairing Ticket",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create_and_copy_pairing_ticket(cx);
                                })),
                            )
                            .child(
                                secondary_button(
                                    "id-connect-pair",
                                    "Connect / Add Ticket / Redeem Pairing",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_connect_or_pair_modal(window, cx);
                                })),
                            )
                            .child(
                                secondary_button("id-rename", "Change Display Name", palette)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_change_display_name_modal(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_media_section(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = self.media_settings.clone();

        let toggle_row = |id: &'static str,
                          label: &'static str,
                          value: bool,
                          on_toggle: SettingsAction,
                          cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .child(label),
                )
                .child(
                    pill_button(
                        id,
                        if value { "On" } else { "Off" },
                        if value {
                            palette.accent
                        } else {
                            palette.input_bg
                        },
                        if value {
                            palette.accent_fg
                        } else {
                            palette.text_muted
                        },
                        if value {
                            palette.accent
                        } else {
                            palette.border
                        },
                    )
                    .min_w(px(56.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_toggle(this, cx);
                    })),
                )
        };

        let stepper_row = |id_prefix: &'static str,
                           label: &'static str,
                           display_value: String,
                           on_prev: SettingsAction,
                           on_next: SettingsAction,
                           cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            secondary_button(
                                gpui::SharedString::from(format!("{id_prefix}-prev")),
                                "◀",
                                palette,
                            )
                                .px(px(8.0))
                                .py(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| on_prev(this, cx))),
                        )
                        .child(
                            div()
                                .min_w(px(150.0))
                                .text_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.accent)
                                .truncate()
                                .child(display_value),
                        )
                        .child(
                            secondary_button(
                                gpui::SharedString::from(format!("{id_prefix}-next")),
                                "▶",
                                palette,
                            )
                                .px(px(8.0))
                                .py(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| on_next(this, cx))),
                        ),
                )
        };

        let camera_preview_card = self.camera_test_active.then(|| {
            let live_res = self
                .last_camera_frame
                .as_ref()
                .map(|f| format!("{}×{} · {} FPS", f.width, f.height, s.video_fps))
                .unwrap_or_else(|| format!("{} · {} FPS", s.video_resolution.label(), s.video_fps));

            let mut quick_res_row = div().flex().items_center().gap(px(6.0));
            for (idx, preset) in streuen_storage::VideoResolution::ALL
                .iter()
                .copied()
                .enumerate()
            {
                let active = s.video_resolution == preset;
                quick_res_row = quick_res_row.child(
                    pill_button(
                        ("preview-res", idx),
                        preset.label(),
                        if active {
                            palette.accent
                        } else {
                            palette.input_bg
                        },
                        if active {
                            palette.accent_fg
                        } else {
                            palette.text_secondary
                        },
                        if active {
                            palette.accent
                        } else {
                            palette.border
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.media_settings.clone();
                        next.video_resolution = preset;
                        this.update_media_settings(next, cx);
                    })),
                );
            }

            card_container(palette)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Live Camera Preview"),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(999.0))
                                        .bg(palette.accent_soft)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.accent)
                                        .child(live_res),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(self.camera_test_status.clone()),
                        ),
                )
                .child(
                    div()
                        .w(px(512.0))
                        .h(px(288.0))
                        .rounded(px(10.0))
                        .bg(palette.rail_bg)
                        .border_1()
                        .border_color(palette.border)
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if let Some(ref preview_img) = self.camera_preview_image {
                            img(preview_img.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        } else {
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child("Starting camera stream...")
                                .into_any_element()
                        }),
                )
                .child(quick_res_row)
        });

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .max_w(px(860.0))
            // Hardware Overview & Live Tests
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
                                            .child("Hardware Overview & Live Tests"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.text_muted)
                                            .child(format!(
                                                "Detected: {} mic(s) · {} speaker(s) · {} camera(s) · Per-packet PQ-E2EE",
                                                self.device_inventory.audio_inputs.len(),
                                                self.device_inventory.audio_outputs.len(),
                                                self.device_inventory.video_inputs.len()
                                            )),
                                    ),
                            )
                            .child(
                                secondary_button("media-refresh-btn", "Refresh Devices", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_media_devices(cx);
                                    })),
                            ),
                    )
                    // Live Mic VU bar + Test Controls
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                pill_button(
                                    "media-mic-test",
                                    if self.mic_test_active {
                                        "Stop Mic + Loopback Test"
                                    } else {
                                        "🎙 Start Mic + Loopback Test"
                                    },
                                    if self.mic_test_active {
                                        palette.success
                                    } else {
                                        palette.accent
                                    },
                                    if self.mic_test_active {
                                        palette.success_fg
                                    } else {
                                        palette.accent_fg
                                    },
                                    gpui::transparent_black(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_mic_test(cx);
                                })),
                            )
                            .child(vu_meter_bar(
                                self.mic_test_level,
                                self.mic_test_speaking,
                                !self.mic_test_active,
                                px(140.0),
                                palette,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "{}% · {}",
                                        self.mic_test_level, self.mic_test_status
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                secondary_button(
                                    "media-speaker-test",
                                    "🔊 Play Speaker Test Chime",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.test_speaker(cx);
                                })),
                            )
                            .child(
                                secondary_button(
                                    "media-cam-test",
                                    if self.camera_test_active {
                                        "📹 Stop Camera Preview"
                                    } else {
                                        "📹 Live Camera Preview"
                                    },
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_camera_test(cx);
                                })),
                            ),
                    ),
            )
            // Optional live camera preview card
            .children(camera_preview_card)
            // Audio Input Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("🎙 Audio Input (Microphone)"),
                    )
                    .child(stepper_row(
                        "mic-dev",
                        "Input Device",
                        s.input_device
                            .clone()
                            .unwrap_or_else(|| "System Default".to_string()),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.audio_inputs);
                            next.input_device =
                                cycle_option(&opts, next.input_device.as_deref(), false);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.audio_inputs);
                            next.input_device =
                                cycle_option(&opts, next.input_device.as_deref(), true);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-vol",
                        "Input Volume / Gain",
                        format!("{}%", s.input_volume),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.input_volume = next.input_volume.saturating_sub(5);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.input_volume = next.input_volume.saturating_add(5).min(200);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-start-muted",
                        "Start Calls Muted",
                        s.input_muted,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.input_muted = !next.input_muted;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-ns",
                        "Noise Suppression",
                        s.noise_suppression,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.noise_suppression = !next.noise_suppression;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-aec",
                        "Echo Cancellation",
                        s.echo_cancellation,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.echo_cancellation = !next.echo_cancellation;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-agc",
                        "Auto Gain Control (AGC)",
                        s.auto_gain_control,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.auto_gain_control = !next.auto_gain_control;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-vad",
                        "Voice Activity Detection (VAD)",
                        s.voice_activity_detection,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.voice_activity_detection = !next.voice_activity_detection;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-vad-thresh",
                        "VAD Threshold",
                        format!("{} dBFS", s.vad_threshold_db),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.vad_threshold_db = (next.vad_threshold_db - 2).max(-60);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.vad_threshold_db = (next.vad_threshold_db + 2).min(0);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-rate",
                        "Audio Sample Rate",
                        format!("{} Hz ({} kHz)", s.sample_rate_hz, s.sample_rate_hz / 1000),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.prev_sample_rate();
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.next_sample_rate();
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    )),
            )
            // Audio Output Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("🔊 Audio Output (Speakers / Headphones)"),
                    )
                    .child(stepper_row(
                        "spk-dev",
                        "Output Device",
                        s.output_device
                            .clone()
                            .unwrap_or_else(|| "System Default".to_string()),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.audio_outputs);
                            next.output_device =
                                cycle_option(&opts, next.output_device.as_deref(), false);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.audio_outputs);
                            next.output_device =
                                cycle_option(&opts, next.output_device.as_deref(), true);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "spk-vol",
                        "Output Volume",
                        format!("{}%", s.output_volume),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.output_volume = next.output_volume.saturating_sub(5);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.output_volume = next.output_volume.saturating_add(5).min(200);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "spk-deaf",
                        "Start Calls Deafened",
                        s.output_deafened,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.output_deafened = !next.output_deafened;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    )),
            )
            // Video Input Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("📹 Video Input (Camera)"),
                    )
                    .child(stepper_row(
                        "cam-dev",
                        "Camera Device",
                        s.video_device
                            .clone()
                            .unwrap_or_else(|| "System Default / Virtual".to_string()),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.video_inputs);
                            next.video_device =
                                cycle_option(&opts, next.video_device.as_deref(), false);
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            let opts = device_cycle_options(&this.device_inventory.video_inputs);
                            next.video_device =
                                cycle_option(&opts, next.video_device.as_deref(), true);
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "cam-join",
                        "Camera Enabled on Join",
                        s.camera_enabled_on_join,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.camera_enabled_on_join = !next.camera_enabled_on_join;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-res",
                        "Video Resolution",
                        s.video_resolution.label().to_string(),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.video_resolution = next.video_resolution.prev();
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.video_resolution = next.video_resolution.next();
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-fps",
                        "Video Frame Rate",
                        format!("{} FPS", s.video_fps),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.prev_video_fps();
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.next_video_fps();
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "cam-mirror",
                        "Mirror Self-Preview",
                        s.video_mirror,
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.video_mirror = !next.video_mirror;
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-bitrate",
                        "Video Bitrate Target",
                        format!("{} kbps", s.video_bitrate_kbps),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.prev_video_bitrate();
                            this.update_media_settings(next, cx);
                        }),
                        Box::new(|this, cx| {
                            let mut next = this.media_settings.clone();
                            next.next_video_bitrate();
                            this.update_media_settings(next, cx);
                        }),
                        cx,
                    )),
            )
    }
}

fn device_cycle_options(devices: &[MediaDeviceInfo]) -> Vec<Option<String>> {
    let mut out = vec![None];
    for d in devices {
        if !out.iter().any(|o| o.as_deref() == Some(d.name.as_str())) {
            out.push(Some(d.name.clone()));
        }
    }
    out
}

fn cycle_option(
    options: &[Option<String>],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    let idx = options
        .iter()
        .position(|o| o.as_deref() == current)
        .unwrap_or(0);
    let next = if forward {
        (idx + 1) % options.len()
    } else {
        (idx + options.len() - 1) % options.len()
    };
    options[next].clone()
}
