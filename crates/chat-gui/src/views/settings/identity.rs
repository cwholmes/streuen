use gpui::{Context, FontWeight, div, prelude::*, px};

use crate::app::StreuenApp;
use crate::theme::ThemePalette;
use crate::views::{card_container, primary_button, secondary_button};

impl StreuenApp {
    pub(super) fn render_identity_section(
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
                    .child(row("Storage At Rest", self.storage_status.to_string()))
                    .child(row(
                        "Linked Devices / Connected Peers",
                        format!(
                            "{} device(s) · {} peer(s)",
                            self.linked_devices, self.connected_peers
                        ),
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
                                primary_button("id-copy-contact", "Copy Contact Ticket", palette)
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
}
