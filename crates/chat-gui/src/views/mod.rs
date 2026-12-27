mod channels;
mod chrome;
mod components;
mod direct_messages;
mod help;
mod home;
mod message_feed;
mod modals;
mod settings;

use gpui::{AnyElement, Context, Render, Window, div, prelude::*};
#[cfg(not(target_arch = "wasm32"))]
use gpui::Div;
#[cfg(target_arch = "wasm32")]
use gpui::px;

use crate::app::{
    APP_KEY_CONTEXT, ActiveTab, CloseModal, DockActiveCallWindow, DropActiveCall, PopOutActiveCall,
    QuitApp, StreuenApp, TabChannels, TabDirectMessages, TabHelp, TabHome, TabSettings,
    ToggleCallDeafen, ToggleCallMute, ToggleCallVideo, ToggleThemeMode,
};

pub(crate) use components::{
    card_container, danger_button, pill_button, primary_button, secondary_button,
    stop_click_propagation, vu_meter_bar,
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
