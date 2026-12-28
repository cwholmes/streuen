use gpui::{Context, FontWeight, MouseButton, div, prelude::*, px};
use streuen_chat::ScreenShareTargetKind;
use streuen_storage::ChannelKind;

use crate::app::{ActiveModal, StreuenApp};
use crate::theme::ThemePalette;
use crate::views::{primary_button, secondary_button, stop_click_propagation};

impl StreuenApp {
    pub(crate) fn render_modal(
        &self,
        modal: &ActiveModal,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let dialog = match modal {
            ActiveModal::AddContact {
                target_input,
                nickname_input,
            } => modal_card(palette, "Add Direct Message Contact", px(500.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child("Paste a Contact Ticket (streuen://contact/...), Multiaddr, PeerId, or UserId."),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_secondary)
                                .child("Contact Identifier"),
                        )
                        .child(target_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_secondary)
                                .child("Nickname (optional for Contact Tickets)"),
                        )
                        .child(nickname_input.clone()),
                )
                .child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            secondary_button("modal-cancel", "Cancel", palette)
                                .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                        )
                        .child(
                            primary_button("modal-add-submit", "Add & Connect", palette)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_add_contact_modal(cx);
                                })),
                        ),
                ),

            ActiveModal::CreateChannel { name_input, kind } => {
                let mut kind_row = div().flex().flex_row().gap(px(8.0));
                for (idx, option) in [ChannelKind::Text, ChannelKind::Voice, ChannelKind::Video]
                    .iter()
                    .copied()
                    .enumerate()
                {
                    let selected = *kind == option;
                    kind_row = kind_row.child(
                        div()
                            .id(("modal-ch-kind", idx))
                            .flex_1()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(if selected {
                                palette.accent
                            } else {
                                palette.input_bg
                            })
                            .border_1()
                            .border_color(if selected {
                                palette.accent
                            } else {
                                palette.border
                            })
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if selected {
                                palette.accent_fg
                            } else {
                                palette.text_primary
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ActiveModal::CreateChannel { kind, .. }) =
                                    &mut this.modal
                                {
                                    *kind = option;
                                    cx.notify();
                                }
                            }))
                            .child(format!("{} {}", option.icon(), option.label())),
                    );
                }

                modal_card(palette, "Create New Channel", px(460.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_secondary)
                                    .child("Channel Name"),
                            )
                            .child(name_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_secondary)
                                    .child("Channel Type"),
                            )
                            .child(kind_row),
                    )
                    .child(
                        div()
                            .pt(px(6.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                secondary_button("modal-cancel", "Cancel", palette)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                primary_button("modal-ch-submit", "Create Channel", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_create_channel_modal(cx);
                                    })),
                            ),
                    )
            }

            ActiveModal::InviteContactToChannel {
                contact_user_id,
                contact_nickname,
            } => {
                let mut list = div()
                    .id("modal-invite-ch-list")
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));

                if self.channels.is_empty() {
                    list = list.child(
                        div()
                            .py(px(14.0))
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("No channels yet. Create one in the Channels tab first."),
                    );
                } else {
                    for (idx, ch) in self.channels.iter().enumerate() {
                        let already = self
                            .channel_members
                            .get(&ch.conversation_id)
                            .map(|m| m.contains(contact_user_id))
                            .unwrap_or(false);
                        let cid = ch.conversation_id.clone();
                        let ch_name = ch.name.clone();
                        let uid = contact_user_id.clone();
                        let nick = contact_nickname.clone();

                        list = list.child(
                            div()
                                .id(("modal-invite-ch", idx))
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .bg(palette.input_bg)
                                .border_1()
                                .border_color(palette.border)
                                .hover(move |s| s.bg(palette.surface_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.invite_user_to_channel(
                                        cid.clone(),
                                        ch_name.clone(),
                                        uid.clone(),
                                        nick.clone(),
                                        cx,
                                    );
                                }))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette.text_primary)
                                        .child(format!(
                                            "{} {} [{}]",
                                            ch.kind.icon(),
                                            ch.name,
                                            ch.kind.label()
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if already {
                                            palette.text_muted
                                        } else {
                                            palette.accent
                                        })
                                        .child(if already { "Already member" } else { "Invite →" }),
                                ),
                        );
                    }
                }

                modal_card(
                    palette,
                    &format!("Invite @{contact_nickname} to Channel"),
                    px(440.0),
                )
                .child(list)
                .child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .justify_end()
                        .child(
                            secondary_button("modal-cancel", "Close", palette)
                                .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                        ),
                )
            }

            ActiveModal::InviteDmToChannel {
                channel_id,
                channel_name,
                channel_kind,
            } => {
                let current_members = self.channel_members.get(channel_id);
                let mut list = div()
                    .id("modal-invite-dm-list")
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));

                if self.contacts.is_empty() {
                    list = list.child(
                        div()
                            .py(px(14.0))
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("Your Direct Messages list is empty. Add a contact first."),
                    );
                } else {
                    for (idx, contact) in self.contacts.iter().enumerate() {
                        let already = current_members
                            .map(|m| m.contains(&contact.user_id))
                            .unwrap_or(false);
                        let online = self.online_users.contains(&contact.user_id);
                        let cid = channel_id.clone();
                        let ch_name = channel_name.clone();
                        let uid = contact.user_id.clone();
                        let nick = contact.nickname.clone();

                        list = list.child(
                            div()
                                .id(("modal-invite-dm", idx))
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .bg(palette.input_bg)
                                .border_1()
                                .border_color(palette.border)
                                .hover(move |s| s.bg(palette.surface_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.invite_user_to_channel(
                                        cid.clone(),
                                        ch_name.clone(),
                                        uid.clone(),
                                        nick.clone(),
                                        cx,
                                    );
                                }))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .size(px(8.0))
                                                .rounded(px(999.0))
                                                .bg(if online {
                                                    palette.success
                                                } else {
                                                    palette.text_muted
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette.text_primary)
                                                .child(format!(
                                                    "@{} ({})",
                                                    contact.nickname,
                                                    contact.user_id.short()
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if already {
                                            palette.text_muted
                                        } else {
                                            palette.accent
                                        })
                                        .child(if already { "Already member" } else { "Invite →" }),
                                ),
                        );
                    }
                }

                modal_card(
                    palette,
                    &format!("Invite Contact to {}{channel_name}", channel_kind.icon()),
                    px(460.0),
                )
                .child(list)
                .child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .justify_end()
                        .child(
                            secondary_button("modal-cancel", "Close", palette)
                                .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                        ),
                )
            }

            ActiveModal::ConnectOrPair { input } => modal_card(
                palette,
                "Connect Peer / Add Ticket / Pair Device",
                px(520.0),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child("Paste a Contact Ticket, Device Pairing Ticket (streuen://pair/...), Multiaddr, or PeerId."),
            )
            .child(input.clone())
            .child(
                div()
                    .pt(px(6.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        secondary_button("modal-cancel", "Cancel", palette)
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        primary_button("modal-connect-submit", "Connect", palette).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.submit_connect_or_pair_modal(cx);
                            }),
                        ),
                    ),
            ),

            ActiveModal::ChangeDisplayName { input } => {
                modal_card(palette, "Change Display Name", px(420.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child("Updates your profile locally and broadcasts to connected peers."),
                    )
                    .child(input.clone())
                    .child(
                        div()
                            .pt(px(6.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                secondary_button("modal-cancel", "Cancel", palette)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                primary_button("modal-rename-submit", "Save Name", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_change_display_name_modal(cx);
                                    })),
                            ),
                    )
            }

            ActiveModal::StartScreenShare {
                active_tab,
                sources,
                app_audio_sources,
                selected_source_id,
                share_audio,
                selected_audio_app_pid,
                permission_denied,
                error,
            } => {
                let app_count = sources.iter().filter(|s| s.kind.is_application()).count();
                let mon_count = sources.iter().filter(|s| s.kind.is_monitor()).count();
                let filtered: Vec<_> = sources
                    .iter()
                    .filter(|s| {
                        if *active_tab == 0 {
                            s.kind.is_application()
                        } else {
                            s.kind.is_monitor()
                        }
                    })
                    .collect();
                let selected_source = selected_source_id
                    .as_deref()
                    .and_then(|id| sources.iter().find(|s| s.id == id));
                let can_share_audio = selected_source
                    .is_some_and(|s| s.kind.is_application() && s.supports_audio);
                let is_wayland_app = selected_source.is_some_and(|s| {
                    matches!(s.kind, ScreenShareTargetKind::PortalApplication { .. })
                });

                let tab_btn = |id: &'static str, tab_idx: usize, label: String, cx: &mut Context<Self>| {
                    let is_sel = *active_tab == tab_idx;
                    div()
                        .id(id)
                        .flex_1()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .bg(if is_sel { palette.accent } else { palette.input_bg })
                        .border_1()
                        .border_color(if is_sel { palette.accent } else { palette.border })
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_sel { palette.accent_fg } else { palette.text_primary })
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ActiveModal::StartScreenShare {
                                active_tab,
                                sources,
                                selected_source_id,
                                ..
                            }) = &mut this.modal
                            {
                                *active_tab = tab_idx;
                                *selected_source_id = sources
                                    .iter()
                                    .find(|s| {
                                        if tab_idx == 0 {
                                            s.kind.is_application()
                                        } else {
                                            s.kind.is_monitor()
                                        }
                                    })
                                    .map(|s| s.id.clone());
                                cx.notify();
                            }
                        }))
                        .child(label)
                };

                let mut source_list = div()
                    .id("modal-screen-source-list")
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));

                if let Some(err_msg) = error {
                    source_list = source_list.child(
                        div()
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .bg(palette.input_bg)
                            .border_1()
                            .border_color(palette.warning)
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.warning)
                                    .child(err_msg.clone()),
                            )
                            .children(permission_denied.then(|| {
                                primary_button(
                                    "modal-screen-req-perm",
                                    "Request Screen Recording Permission",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_screen_permission_and_refresh(cx);
                                }))
                            })),
                    );
                } else if filtered.is_empty() {
                    source_list = source_list.child(
                        div()
                            .py(px(16.0))
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(if *active_tab == 0 {
                                "No shareable applications detected. Click Refresh to rescan."
                            } else {
                                "No monitors detected. Click Refresh to rescan."
                            }),
                    );
                } else {
                    for (idx, src) in filtered.iter().enumerate() {
                        let is_sel = selected_source_id.as_deref() == Some(src.id.as_str());
                        let src_id = src.id.clone();
                        let icon = if src.kind.is_monitor() { "🖥" } else { "▣" };
                        let sub = match &src.kind {
                            ScreenShareTargetKind::Display {
                                width,
                                height,
                                is_primary,
                                ..
                            } => {
                                if *is_primary {
                                    format!("Primary Monitor · {width}x{height}")
                                } else {
                                    format!("Monitor · {width}x{height}")
                                }
                            }
                            ScreenShareTargetKind::Application { app_id, .. } => {
                                let aud = if src.supports_audio {
                                    "Supports per-app audio"
                                } else {
                                    "Video only"
                                };
                                match app_id {
                                    Some(id) if !id.is_empty() => format!("{id} · {aud}"),
                                    _ => aud.to_string(),
                                }
                            }
                            ScreenShareTargetKind::PortalMonitor => {
                                "Opens Wayland compositor monitor picker".to_string()
                            }
                            ScreenShareTargetKind::PortalApplication { .. } => {
                                "Opens Wayland compositor application picker".to_string()
                            }
                        };

                        source_list = source_list.child(
                            div()
                                .id(("modal-screen-src", idx))
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .bg(if is_sel {
                                    palette.accent_soft
                                } else {
                                    palette.input_bg
                                })
                                .border_1()
                                .border_color(if is_sel {
                                    palette.accent
                                } else {
                                    palette.border
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(ActiveModal::StartScreenShare {
                                        selected_source_id,
                                        ..
                                    }) = &mut this.modal
                                    {
                                        *selected_source_id = Some(src_id.clone());
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .truncate()
                                                .child(format!("{icon} {}", src.label)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(palette.text_muted)
                                                .truncate()
                                                .child(sub),
                                        ),
                                )
                                .children(is_sel.then(|| {
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(palette.accent)
                                        .child("Selected")
                                })),
                        );
                    }
                }

                let audio_section = if *active_tab == 0 {
                    let enabled = can_share_audio && *share_audio;
                    let mut box_el = div()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(palette.input_bg)
                        .border_1()
                        .border_color(if enabled { palette.accent } else { palette.border })
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("modal-screen-audio-toggle")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if can_share_audio
                                        && let Some(ActiveModal::StartScreenShare {
                                            share_audio,
                                            ..
                                        }) = &mut this.modal
                                    {
                                        *share_audio = !*share_audio;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if can_share_audio {
                                                    palette.text_primary
                                                } else {
                                                    palette.text_muted
                                                })
                                                .child("🔊 Share application audio"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(palette.text_muted)
                                                .child(if can_share_audio {
                                                    "Include isolated audio from this application alongside your screen."
                                                } else {
                                                    "Select an audio-capable application to share its audio."
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(4.0))
                                        .rounded(px(999.0))
                                        .bg(if enabled {
                                            palette.accent
                                        } else {
                                            palette.surface_elevated
                                        })
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if enabled {
                                            palette.accent_fg
                                        } else {
                                            palette.text_muted
                                        })
                                        .child(if enabled { "ON" } else { "OFF" }),
                                ),
                        );

                    if is_wayland_app && enabled {
                        let mut audio_apps_row = div().flex().flex_row().flex_wrap().gap(px(6.0));
                        if app_audio_sources.is_empty() {
                            audio_apps_row = audio_apps_row.child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("No active PipeWire/PulseAudio app streams detected."),
                            );
                        } else {
                            for (idx, aud) in app_audio_sources.iter().enumerate() {
                                let is_sel = *selected_audio_app_pid == Some(aud.pid);
                                let pid = aud.pid;
                                audio_apps_row = audio_apps_row.child(
                                    div()
                                        .id(("modal-wayland-audio-app", idx))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .bg(if is_sel {
                                            palette.accent
                                        } else {
                                            palette.surface_elevated
                                        })
                                        .text_xs()
                                        .text_color(if is_sel {
                                            palette.accent_fg
                                        } else {
                                            palette.text_primary
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(ActiveModal::StartScreenShare {
                                                selected_audio_app_pid,
                                                ..
                                            }) = &mut this.modal
                                            {
                                                *selected_audio_app_pid = Some(pid);
                                                cx.notify();
                                            }
                                        }))
                                        .child(aud.stream_label.clone()),
                                );
                            }
                        }
                        box_el = box_el.child(audio_apps_row);
                    }
                    box_el
                } else {
                    div()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(palette.input_bg)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Application audio sharing is available when sharing a single application.")
                };

                let can_submit = selected_source.is_some();
                modal_card(palette, "🖥 Share Screen", px(560.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(tab_btn(
                                "modal-screen-tab-apps",
                                0,
                                format!("▣ Applications ({app_count})"),
                                cx,
                            ))
                            .child(tab_btn(
                                "modal-screen-tab-mons",
                                1,
                                format!("🖥 Monitors ({mon_count})"),
                                cx,
                            ))
                            .child(
                                secondary_button("modal-screen-refresh", "Refresh", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_screen_share_modal_sources(cx);
                                    })),
                            ),
                    )
                    .child(source_list)
                    .child(audio_section)
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                secondary_button("modal-cancel", "Cancel", palette)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                primary_button("modal-screen-submit", "Start Sharing", palette)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if can_submit {
                                            this.submit_screen_share_modal(cx);
                                        }
                                    })),
                            ),
                    )
            }
        };

        div()
            .id("modal-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(palette.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_modal(cx);
                }),
            )
            .child(stop_click_propagation(dialog))
    }
}

fn modal_card(palette: ThemePalette, title: &str, width: gpui::Pixels) -> gpui::Div {
    div()
        .w(width)
        .p(px(20.0))
        .rounded(px(14.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.border_strong)
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child(title.to_string()),
        )
}
