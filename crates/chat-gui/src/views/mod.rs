mod channels;
mod direct_messages;
mod help;
mod home;
mod modals;
mod settings;

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, MouseButton, Render, ScrollHandle, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::{MessageBlock, MessagePayload};

use crate::app::{
    APP_KEY_CONTEXT, ActiveTab, CloseModal, DockActiveCallWindow, DropActiveCall, PopOutActiveCall,
    QuitApp, StreuenApp, TabChannels, TabDirectMessages, TabHelp, TabHome, TabSettings,
    ToggleCallDeafen, ToggleCallMute, ToggleCallVideo, ToggleThemeMode,
};
use crate::theme::{ThemeMode, ThemePalette};

impl Render for StreuenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Release any replaced video frame textures from the GPU atlas.
        self.flush_dropped_images(window);

        let palette = self.palette(cx);

        let main_content: AnyElement = match self.active_tab {
            ActiveTab::Home => self.render_home(palette, cx).into_any_element(),
            ActiveTab::DirectMessages => self.render_direct_messages(palette, cx).into_any_element(),
            ActiveTab::Channels => self.render_channels(palette, cx).into_any_element(),
            ActiveTab::Settings => self.render_settings(palette, cx).into_any_element(),
            ActiveTab::Help => self.render_help(palette, cx).into_any_element(),
        };

        let active_call_bar = self
            .active_call
            .clone()
            .map(|call| self.render_global_call_bar(&call, palette, cx));

        let modal_overlay = self
            .modal
            .clone()
            .map(|modal| self.render_modal(&modal, palette, cx));

        #[cfg(target_arch = "wasm32")]
        let popped_out_call_overlay = self.call_window.backend().active_view().map(|view| {
            div()
                .id("wasm-popout-call-backdrop")
                .absolute()
                .inset_0()
                .bg(palette.modal_backdrop)
                .flex()
                .items_center()
                .justify_center()
                .p(px(28.0))
                .child(
                    div()
                        .w(px(940.0))
                        .h(px(640.0))
                        .max_w_full()
                        .max_h_full()
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(palette.border_strong)
                        .overflow_hidden()
                        .shadow_lg()
                        .child(view),
                )
        });
        #[cfg(not(target_arch = "wasm32"))]
        let popped_out_call_overlay: Option<Div> = None;

        div()
            .id("streuen-root")
            .key_context(APP_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &TabHome, _, cx| {
                this.select_tab(ActiveTab::Home, cx);
            }))
            .on_action(cx.listener(|this, _: &TabDirectMessages, _, cx| {
                this.select_tab(ActiveTab::DirectMessages, cx);
            }))
            .on_action(cx.listener(|this, _: &TabChannels, _, cx| {
                this.select_tab(ActiveTab::Channels, cx);
            }))
            .on_action(cx.listener(|this, _: &TabSettings, _, cx| {
                this.select_tab(ActiveTab::Settings, cx);
            }))
            .on_action(cx.listener(|this, _: &TabHelp, _, cx| {
                this.select_tab(ActiveTab::Help, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleThemeMode, _, cx| {
                this.toggle_theme_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCallMute, _, cx| {
                if this.active_call.is_some() {
                    this.toggle_mute(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleCallDeafen, _, cx| {
                if this.active_call.is_some() {
                    this.toggle_deafen(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleCallVideo, _, cx| {
                if this
                    .active_call
                    .as_ref()
                    .map(|c| c.channel_kind.supports_video())
                    .unwrap_or(false)
                {
                    this.toggle_video(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PopOutActiveCall, window, cx| {
                if this.active_call.is_some() {
                    this.pop_out_call(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DockActiveCallWindow, _, cx| {
                if this.is_call_popped_out() {
                    this.dock_call_window(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DropActiveCall, _, cx| {
                if this.active_call.is_some() {
                    this.drop_call(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.modal.is_some() {
                    this.close_modal(cx);
                }
            }))
            .on_action(cx.listener(|_this, _: &QuitApp, _, cx| {
                cx.quit();
            }))
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(palette.window_bg)
            .text_color(palette.text_primary)
            // Left navigation rail
            .child(self.render_nav_rail(palette, cx))
            // Right primary workspace column
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .children(active_call_bar)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(main_content),
                    )
                    .child(self.render_status_bar(palette, cx)),
            )
            // Centered modal overlay if open
            .children(modal_overlay)
            // Floating popped-out call window overlay (used on single-canvas wasm32 GPUI)
            .children(popped_out_call_overlay)
    }
}

impl StreuenApp {
    fn render_nav_rail(&self, palette: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_item = |id: &'static str,
                        tab: ActiveTab,
                        icon: &'static str,
                        label: &'static str,
                        badge: Option<String>,
                        cx: &mut Context<Self>| {
            let active = self.active_tab == tab;
            div()
                .id(id)
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .bg(if active {
                    palette.accent_soft
                } else {
                    gpui::transparent_black()
                })
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_soft
                    } else {
                        palette.surface_hover
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_tab(tab, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_sm().child(icon))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    palette.accent
                                } else {
                                    palette.text_secondary
                                })
                                .child(label),
                        ),
                )
                .children(badge.map(|b| {
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(999.0))
                        .bg(if active {
                            palette.accent
                        } else {
                            palette.surface_elevated
                        })
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if active {
                            palette.accent_fg
                        } else {
                            palette.text_muted
                        })
                        .child(b)
                }))
        };

        let dm_badge = (!self.contacts.is_empty()).then(|| self.contacts.len().to_string());
        let ch_badge = (!self.channels.is_empty()).then(|| self.channels.len().to_string());
        let theme_icon = match self.theme_config.mode {
            ThemeMode::Dark => "☀ Light Mode",
            ThemeMode::Light => "☾ Dark Mode",
        };

        div()
            .w(px(208.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .justify_between()
            .bg(palette.rail_bg)
            .border_r_1()
            .border_color(palette.border)
            .p(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    // Brand Header
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .size(px(10.0))
                                            .rounded(px(999.0))
                                            .bg(palette.accent),
                                    )
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("Streuen"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("Decentralized P2P Chat"),
                            ),
                    )
                    // Primary Navigation
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(nav_item("nav-home", ActiveTab::Home, "⌂", "Home", None, cx))
                            .child(nav_item(
                                "nav-dm",
                                ActiveTab::DirectMessages,
                                "✉",
                                "Messages",
                                dm_badge,
                                cx,
                            ))
                            .child(nav_item(
                                "nav-channels",
                                ActiveTab::Channels,
                                "#",
                                "Channels",
                                ch_badge,
                                cx,
                            ))
                            .child(nav_item(
                                "nav-settings",
                                ActiveTab::Settings,
                                "⚙",
                                "Settings",
                                None,
                                cx,
                            ))
                            .child(nav_item("nav-help", ActiveTab::Help, "?", "Help", None, cx)),
                    ),
            )
            // Bottom Identity & Theme Controls
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(palette.border)
                    // Quick Light / Dark toggle button
                    .child(
                        div()
                            .id("rail-theme-toggle")
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(palette.surface_bg)
                            .border_1()
                            .border_color(palette.border)
                            .hover(move |s| s.bg(palette.surface_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_theme_mode(cx);
                            }))
                            .child(theme_icon),
                    )
                    // Compact local user card
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(palette.surface_bg)
                            .border_1()
                            .border_color(palette.border)
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .child(self.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .size(px(7.0))
                                                    .rounded(px(999.0))
                                                    .bg(if self.connected_peers > 0 {
                                                        palette.success
                                                    } else {
                                                        palette.text_muted
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(palette.text_muted)
                                                    .child(format!("{}p", self.connected_peers)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(self.local_user_id.short()),
                            ),
                    ),
            )
    }

    fn render_global_call_bar(
        &self,
        call: &ActiveCallSnapshot,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let bar_accent = if call.local_muted || call.local_deafened {
            palette.warning
        } else {
            palette.success
        };

        div()
            .w_full()
            .px(px(16.0))
            .py(px(8.0))
            .bg(palette.surface_elevated)
            .border_b_1()
            .border_color(bar_accent)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(999.0))
                            .bg(palette.success)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.success_fg)
                            .child("● LIVE CALL"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(format!(
                                "{}{} ({} in call)",
                                call.channel_kind.icon(),
                                call.channel_name,
                                call.participants.len()
                            )),
                    )
                    .child(vu_meter_bar(
                        call.local_audio_level,
                        call.local_speaking && !call.local_muted,
                        call.local_muted,
                        px(72.0),
                        palette,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        pill_button(
                            "global-call-mute",
                            if call.local_muted {
                                "🔇 Unmute"
                            } else {
                                "🎙 Mute"
                            },
                            if call.local_muted {
                                palette.warning
                            } else {
                                palette.surface_bg
                            },
                            if call.local_muted {
                                palette.warning_fg
                            } else {
                                palette.text_primary
                            },
                            palette.border,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                    )
                    .child(
                        pill_button(
                            "global-call-deafen",
                            if call.local_deafened {
                                "🔕 Undeafen"
                            } else {
                                "🔊 Deafen"
                            },
                            if call.local_deafened {
                                palette.warning
                            } else {
                                palette.surface_bg
                            },
                            if call.local_deafened {
                                palette.warning_fg
                            } else {
                                palette.text_primary
                            },
                            palette.border,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))),
                    )
                    .children(call.channel_kind.supports_video().then(|| {
                        pill_button(
                            "global-call-video",
                            if call.local_video_enabled {
                                "📹 Cam On"
                            } else {
                                "📹 Cam Off"
                            },
                            if call.local_video_enabled {
                                palette.success
                            } else {
                                palette.danger
                            },
                            if call.local_video_enabled {
                                palette.success_fg
                            } else {
                                palette.danger_fg
                            },
                            gpui::transparent_black(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_video(cx)))
                    }))
                    .child(
                        pill_button(
                            "global-call-popout",
                            if self.is_call_popped_out() {
                                "↗ Window"
                            } else {
                                "↗ Pop Out"
                            },
                            if self.is_call_popped_out() {
                                palette.accent
                            } else {
                                palette.surface_bg
                            },
                            if self.is_call_popped_out() {
                                palette.accent_fg
                            } else {
                                palette.text_primary
                            },
                            palette.border,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.pop_out_call(window, cx))),
                    )
                    .children(self.is_call_popped_out().then(|| {
                        pill_button(
                            "global-call-dock",
                            "↙ Dock",
                            palette.surface_bg,
                            palette.text_primary,
                            palette.border,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.dock_call_window(cx)))
                    }))
                    .child(
                        danger_button("global-call-drop", "✕ Drop", palette)
                            .on_click(cx.listener(|this, _, _, cx| this.drop_call(cx))),
                    ),
            )
    }

    fn render_status_bar(&self, palette: ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .px(px(16.0))
            .py(px(6.0))
            .bg(palette.rail_bg)
            .border_t_1()
            .border_color(palette.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .truncate()
                    .child(self.status_message.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("status-theme-pill")
                            .cursor_pointer()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .hover(move |s| s.text_color(palette.accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_section = crate::app::SettingsSection::Appearance;
                                this.select_tab(ActiveTab::Settings, cx);
                            }))
                            .child(format!(
                                "{} · {} · {}",
                                self.theme_config.mode.label(),
                                self.theme_config.accent.label(),
                                self.theme_config.surface.label()
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(format!("{} peer(s)", self.connected_peers)),
                    ),
            )
    }

    /// Shared Merkle DAG conversation feed used by both Direct Messages and Channels.
    pub(crate) fn render_message_feed(
        &self,
        id: &'static str,
        messages: &[MessageBlock],
        empty_title: &'static str,
        empty_subtitle: &'static str,
        scroll_handle: &ScrollHandle,
        palette: ThemePalette,
    ) -> impl IntoElement {
        if messages.is_empty() {
            return div()
                .id(id)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .p(px(24.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(empty_title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(empty_subtitle),
                );
        }

        let mut list = div()
            .id(id)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(scroll_handle)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0));

        for block in messages {
            let author_name = self.resolve_name(&block.author_user_id);
            let is_me = block.author_user_id == self.local_user_id;
            let hash_short = block.id.short();

            let row: Div = match &block.payload {
                MessagePayload::Genesis {
                    title,
                    channel_kind,
                    ..
                } => {
                    let label = title.as_deref().unwrap_or("conversation");
                    let icon = channel_kind
                        .map(|k| k.icon())
                        .or_else(|| block.conversation_id.channel_kind().map(|k| k.icon()))
                        .unwrap_or("#");
                    system_event_row(
                        hash_short,
                        format!("★ {author_name} created {icon}{label}"),
                        palette,
                    )
                }
                MessagePayload::InviteMember {
                    user_id,
                    channel_name,
                    channel_kind,
                } => {
                    let invitee = self.resolve_name(user_id);
                    let icon = channel_kind
                        .map(|k| k.icon())
                        .or_else(|| block.conversation_id.channel_kind().map(|k| k.icon()))
                        .unwrap_or("#");
                    system_event_row(
                        hash_short,
                        format!("+ {author_name} invited {invitee} to {icon}{channel_name}"),
                        palette,
                    )
                }
                MessagePayload::Text { body } => message_bubble_row(
                    hash_short,
                    author_name,
                    body.clone(),
                    false,
                    is_me,
                    palette,
                ),
                MessagePayload::Edit { new_body, .. } => message_bubble_row(
                    hash_short,
                    author_name,
                    new_body.clone(),
                    true,
                    is_me,
                    palette,
                ),
                MessagePayload::Reaction { emoji, .. } => system_event_row(
                    hash_short,
                    format!("{author_name} reacted {emoji}"),
                    palette,
                ),
                MessagePayload::Encrypted { epoch, .. } => system_event_row(
                    hash_short,
                    format!("🔒 {author_name}: encrypted payload (epoch {epoch} — awaiting PQ key)"),
                    palette,
                ),
            };
            list = list.child(row);
        }

        list
    }
}

fn system_event_row(hash_short: String, text: String, palette: ThemePalette) -> Div {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(palette.surface_bg)
        .border_1()
        .border_color(palette.border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .text_color(palette.msg_system)
                .child(text),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(hash_short),
        )
}

fn message_bubble_row(
    hash_short: String,
    author: String,
    body: String,
    edited: bool,
    is_me: bool,
    palette: ThemePalette,
) -> Div {
    let author_label = if edited {
        format!("{author} (edited)")
    } else {
        author
    };

    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(if is_me {
            palette.accent_soft
        } else {
            palette.surface_bg
        })
        .border_1()
        .border_color(if is_me {
            palette.accent
        } else {
            palette.border
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if is_me {
                            palette.msg_self_author
                        } else {
                            palette.msg_peer_author
                        })
                        .child(author_label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("#{hash_short}")),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text_primary)
                .child(body),
        )
}

// ---------------------------------------------------------------------------
// Shared Reusable Styled UI Primitives
// ---------------------------------------------------------------------------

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
