mod channels;
mod chrome;
mod components;
mod direct_messages;
mod help;
mod home;
mod message_feed;
mod modals;
mod settings;

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, ObjectFit, Render, Window, deferred, div, img,
    prelude::*, px,
};
#[cfg(not(target_arch = "wasm32"))]
use gpui::Div;

use crate::app::{
    APP_KEY_CONTEXT, ActiveTab, CloseModal, DockActiveCallWindow, DropActiveCall, PopOutActiveCall,
    QuitApp, StreuenApp, TabChannels, TabDirectMessages, TabHelp, TabHome, TabSettings,
    ToggleCallDeafen, ToggleCallMute, ToggleCallVideo, ToggleScreenShare, ToggleThemeMode,
};

pub(crate) use components::{
    IconButtonStyle, card_container, danger_button, icon_button, pill_button, primary_button,
    secondary_button, stop_click_propagation, vu_meter_bar,
};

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

        let channel_menu_backdrop = (self.show_channel_menu
            && self.active_tab == ActiveTab::Channels)
            .then(|| {
                deferred(
                    div()
                        .id("ch-menu-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_channel_menu = false;
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.show_channel_menu = false;
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                )
                .with_priority(1)
            });

        let modal_overlay = self
            .modal
            .clone()
            .map(|modal| self.render_modal(&modal, palette, cx));

        let fullscreen_screen_overlay = self
            .fullscreen_screen_share
            .clone()
            .and_then(|uid| self.render_fullscreen_screen_overlay(&uid, palette, cx));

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
            .on_action(cx.listener(|this, _: &ToggleScreenShare, _, cx| {
                if let Some(ref call) = this.active_call {
                    if call.local_screen_sharing {
                        this.stop_screen_share(cx);
                    } else {
                        this.open_screen_share_modal(cx);
                    }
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
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| {
                if this.fullscreen_screen_share.is_some() {
                    this.exit_fullscreen_screen_share(window, cx);
                } else if this.modal.is_some() {
                    this.close_modal(cx);
                } else if this.show_channel_menu {
                    this.show_channel_menu = false;
                    cx.notify();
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
            // Transparent dismiss backdrop when channel options dropdown is open
            .children(channel_menu_backdrop)
            // Centered modal overlay if open
            .children(modal_overlay)
            // Fullscreen theater overlay for an inline screen share
            .children(fullscreen_screen_overlay)
            // Floating popped-out call window overlay (used on single-canvas wasm32 GPUI)
            .children(popped_out_call_overlay)
    }
}

impl StreuenApp {
    fn render_fullscreen_screen_overlay(
        &self,
        target_uid: &streuen_storage::UserId,
        palette: crate::theme::ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let call = self.active_call.as_ref()?;
        let is_local = target_uid == &self.local_user_id;
        let name = self.resolve_name(target_uid);
        let (share_label, has_audio, render_img) = if is_local {
            (
                call.local_screen_share_label.clone(),
                call.local_screen_share_audio,
                self.call_video_cache.local_screen_image.clone(),
            )
        } else {
            let p = call
                .participants
                .iter()
                .find(|p| &p.user_id == target_uid && p.screen_sharing);
            (
                p.and_then(|p| p.screen_share_label.clone()),
                p.is_some_and(|p| p.screen_share_audio),
                self.call_video_cache
                    .remote_screen_images
                    .get(target_uid)
                    .cloned(),
            )
        };
        let audio_muted = call.muted_screen_audio.contains(target_uid);
        let title = match share_label.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(lbl) => format!("🖥 {name} — {lbl}"),
            None => format!("🖥 {name}'s Screen"),
        };

        let uid_aud = target_uid.clone();
        let uid_pop = target_uid.clone();
        let uid_stop = target_uid.clone();

        let top_bar = div()
            .w_full()
            .px(px(16.0))
            .py(px(8.0))
            .bg(palette.surface_bg)
            .border_b_1()
            .border_color(palette.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(999.0))
                            .bg(palette.accent)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.accent_fg)
                            .child("● FULLSCREEN"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children((has_audio && !is_local).then(|| {
                        pill_button(
                            "fs-ss-audio",
                            if audio_muted {
                                "🔇 Unmute Audio"
                            } else {
                                "🔊 Mute Audio"
                            },
                            if audio_muted {
                                palette.warning
                            } else {
                                palette.surface_elevated
                            },
                            if audio_muted {
                                palette.warning_fg
                            } else {
                                palette.text_primary
                            },
                            palette.border,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_screen_share_audio_mute(&uid_aud, cx);
                        }))
                    }))
                    .child(
                        pill_button(
                            "fs-ss-popout",
                            "↗ Pop Out Window",
                            palette.surface_elevated,
                            palette.text_primary,
                            palette.border,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pop_out_screen_share(uid_pop.clone(), Some(window), cx);
                        })),
                    )
                    .child(
                        pill_button(
                            "fs-ss-exit",
                            "↙ Exit Fullscreen [Esc]",
                            palette.accent,
                            palette.accent_fg,
                            gpui::transparent_black(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.exit_fullscreen_screen_share(window, cx);
                        })),
                    )
                    .child(
                        danger_button(
                            "fs-ss-stop",
                            if is_local {
                                "Stop Sharing"
                            } else {
                                "Stop Watching"
                            },
                            palette,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.exit_fullscreen_screen_share(window, cx);
                            if is_local {
                                this.stop_screen_share(cx);
                            } else {
                                this.stop_watching_screen_share(&uid_stop, cx);
                            }
                        })),
                    ),
            );

        let stage = if let Some(img_arc) = render_img {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(palette.rail_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(img_arc)
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(palette.rail_bg)
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(palette.text_muted)
                .child("🖥 Waiting for screen share frames...")
        };

        Some(
            div()
                .id("fullscreen-screen-share-overlay")
                .absolute()
                .inset_0()
                .bg(palette.rail_bg)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(top_bar)
                .child(stage),
        )
    }
}
