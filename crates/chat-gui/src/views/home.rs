use gpui::{Context, FontWeight, div, prelude::*, px};

use crate::app::{ActiveTab, SettingsSection, StreuenApp};
use crate::theme::ThemePalette;
use crate::views::{card_container, primary_button, secondary_button};

impl StreuenApp {
    pub(crate) fn render_home(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let at_rest = if std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty())
            .is_some()
        {
            "Encrypted (Argon2id + AES-256-GCM)"
        } else {
            "Local 0600 file (set STREUEN_PASSPHRASE to encrypt)"
        };

        let stat_card = |label: &'static str, value: String, highlight: bool| {
            div()
                .flex_1()
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(palette.surface_bg)
                .border_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_xs().text_color(palette.text_muted).child(label))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if highlight {
                            palette.success
                        } else {
                            palette.text_primary
                        })
                        .child(value),
                )
        };

        let info_row = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .py(px(6.0))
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
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .p(px(28.0))
            .flex()
            .flex_col()
            .gap(px(20.0))
            // Header banner
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("Welcome back, {}", self.display_name)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Hybrid PQ E2EE (X25519 + ML-KEM-1024 · ML-DSA-65 · AES-256-GCM) · Merkle DAG Sync"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                primary_button("home-copy-ticket", "Copy Contact Ticket", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_contact_ticket(cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-connect", "Connect / Pair", palette)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_connect_or_pair_modal(window, cx);
                                    })),
                            ),
                    ),
            )
            // Metrics strip
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(stat_card(
                        "Connected Peers",
                        self.connected_peers.to_string(),
                        self.connected_peers > 0,
                    ))
                    .child(stat_card(
                        "Linked Devices",
                        self.linked_devices.to_string(),
                        false,
                    ))
                    .child(stat_card(
                        "Direct Messages",
                        self.contacts.len().to_string(),
                        false,
                    ))
                    .child(stat_card(
                        "Channels",
                        self.channels.len().to_string(),
                        false,
                    )),
            )
            // Node Identity Card
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Your Decentralized Node"),
                            )
                            .child(
                                secondary_button("home-rename", "Edit Display Name", palette)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_change_display_name_modal(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(info_row("Display Name", self.display_name.clone()))
                            .child(info_row("Root UserId", self.local_user_id.to_string()))
                            .child(info_row("Device PeerId", self.device_peer_id.to_base58()))
                            .child(info_row("At-Rest Storage", at_rest.to_string())),
                    ),
            )
            // Quick Actions Card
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
                            .child("Quick Actions"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                secondary_button("home-go-dm", "Open Direct Messages", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_tab(ActiveTab::DirectMessages, cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-add-dm", "+ Add DM Contact", palette)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.select_tab(ActiveTab::DirectMessages, cx);
                                        this.open_add_contact_modal(window, cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-go-ch", "Open Channels & Calls", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_tab(ActiveTab::Channels, cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-new-ch", "+ New Channel", palette)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.select_tab(ActiveTab::Channels, cx);
                                        this.open_create_channel_modal(window, cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-theme", "Customize Theme & Colors", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_section = SettingsSection::Appearance;
                                        this.select_tab(ActiveTab::Settings, cx);
                                    })),
                            )
                            .child(
                                secondary_button("home-media", "Audio & Video Devices", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_section = SettingsSection::MediaDevices;
                                        this.select_tab(ActiveTab::Settings, cx);
                                    })),
                            ),
                    ),
            )
    }
}
