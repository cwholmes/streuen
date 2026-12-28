use std::sync::Arc;

use gpui::{Context, Window};
#[cfg(not(target_arch = "wasm32"))]
use streuen_call_ui::ScreenShareWindowConfig;
use streuen_call_ui::{
    CallCommandSink, CallDataSource, CallWindowConfig, CallWindowTheme, FnCommandSink,
    PopOutOutcome,
};
use streuen_chat::ScreenShareConfig;
use streuen_storage::{ConversationId, MediaSettings, UserId};

use super::StreuenApp;

impl StreuenApp {
    pub fn join_call(&mut self, conv_id: ConversationId, cx: &mut Context<Self>) {
        match self.chat_app.join_call(conv_id) {
            Ok(snap) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!(
                    "Joined {} call: {} ({})",
                    snap.channel_kind.label().to_lowercase(),
                    snap.channel_name,
                    snap.audio_engine_status
                );
            }
            Err(e) => self.status_message = format!("Join call failed: {e}"),
        }
        cx.notify();
    }

    pub fn drop_call(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.drop_call() {
            Ok(_) => {
                self.call_window.dock();
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.screen_share_windows.dock_all();
                }
                self.fullscreen_screen_share = None;
                self.fullscreen_entered_os = false;
                self.refresh_snapshot(&[]);
                self.status_message = "Dropped from call".to_string();
            }
            Err(e) => self.status_message = format!("Drop call failed: {e}"),
        }
        cx.notify();
    }

    pub fn is_call_popped_out(&self) -> bool {
        self.call_window.is_open()
    }

    pub fn is_screen_share_popped_out(&self, user_id: &UserId) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screen_share_windows.is_open(user_id)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = user_id;
            false
        }
    }

    pub fn start_screen_share(&mut self, config: ScreenShareConfig, cx: &mut Context<Self>) {
        let label = config.label.clone();
        match self.chat_app.start_screen_share(config) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!("Sharing screen: {label}");
            }
            Err(e) => {
                self.status_message = format!("Screen share failed: {e}");
            }
        }
        cx.notify();
    }

    pub fn stop_screen_share(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.stop_screen_share() {
            Ok(_) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let me = self.local_user_id.clone();
                    self.screen_share_windows.dock(&me);
                }
                if self.fullscreen_screen_share.as_ref() == Some(&self.local_user_id) {
                    self.fullscreen_screen_share = None;
                }
                self.refresh_snapshot(&[]);
                self.status_message = "Stopped screen sharing".to_string();
            }
            Err(e) => self.status_message = format!("Stop screen share failed: {e}"),
        }
        cx.notify();
    }

    pub fn watch_screen_share(&mut self, user_id: UserId, cx: &mut Context<Self>) {
        let name = self.resolve_name(&user_id);
        match self.chat_app.watch_screen_share(user_id) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!("Watching {name}'s screen share");
            }
            Err(e) => self.status_message = format!("Watch screen share failed: {e}"),
        }
        cx.notify();
    }

    pub fn stop_watching_screen_share(&mut self, user_id: &UserId, cx: &mut Context<Self>) {
        let name = self.resolve_name(user_id);
        match self.chat_app.stop_watching_screen_share(user_id) {
            Ok(_) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.screen_share_windows.dock(user_id);
                }
                if self.fullscreen_screen_share.as_ref() == Some(user_id) {
                    self.fullscreen_screen_share = None;
                }
                self.refresh_snapshot(&[]);
                self.status_message = format!("Stopped watching {name}'s screen share");
            }
            Err(e) => self.status_message = format!("Stop watching failed: {e}"),
        }
        cx.notify();
    }

    pub fn toggle_screen_share_audio_mute(&mut self, user_id: &UserId, cx: &mut Context<Self>) {
        let name = self.resolve_name(user_id);
        match self.chat_app.toggle_screen_share_audio_mute(user_id) {
            Ok(muted) => {
                self.refresh_snapshot(&[]);
                self.status_message = if muted {
                    format!("Muted {name}'s shared application audio")
                } else {
                    format!("Unmuted {name}'s shared application audio")
                };
            }
            Err(e) => self.status_message = format!("Screen audio mute toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn pop_out_screen_share(
        &mut self,
        user_id: UserId,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.fullscreen_screen_share.as_ref() == Some(&user_id) {
            if let Some(win) = window {
                self.exit_fullscreen_screen_share(win, cx);
            } else {
                self.fullscreen_screen_share = None;
                self.fullscreen_entered_os = false;
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(light) = self.chat_app.active_call_light() else {
                self.status_message = "Join a call first to pop out a screen share".to_string();
                cx.notify();
                return;
            };
            let call = &light.snapshot;
            let sharer_name = self.resolve_name(&user_id);
            let share_label = if user_id == self.local_user_id {
                call.local_screen_share_label.clone()
            } else {
                call.participants
                    .iter()
                    .find(|p| p.user_id == user_id && p.screen_sharing)
                    .and_then(|p| p.screen_share_label.clone())
            };
            let theme = CallWindowTheme::from(self.palette(cx));
            let config = ScreenShareWindowConfig::for_sharer(
                user_id.clone(),
                &sharer_name,
                share_label.as_deref(),
                theme,
            );
            let data_source: Arc<dyn CallDataSource> = Arc::new(self.chat_app.call_read_handle());
            let cmd_tx = self.call_window_cmd_tx.clone();
            let commands: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
                let _ = cmd_tx.send(cmd);
            }));

            match self
                .screen_share_windows
                .pop_out(cx, config, data_source, commands)
            {
                Ok(PopOutOutcome::Opened) => {
                    self.status_message =
                        format!("Popped out {sharer_name}'s screen share into its own window");
                }
                Ok(PopOutOutcome::FocusedExisting) => {
                    self.status_message =
                        format!("Focused {sharer_name}'s screen share window");
                }
                Err(e) => {
                    self.status_message = format!("Failed to pop out screen share: {e}");
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = user_id;
            self.status_message =
                "Separate OS screen share windows are native desktop only".to_string();
        }
        cx.notify();
    }

    pub fn dock_screen_share_window(&mut self, user_id: &UserId, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.screen_share_windows.dock(user_id) {
            let name = self.resolve_name(user_id);
            self.status_message = format!("Docked {name}'s screen share back into main window");
            let _ = self.refresh_live_media_only();
            cx.notify();
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (user_id, cx);
        }
    }

    pub fn enter_fullscreen_screen_share(
        &mut self,
        user_id: UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fullscreen_screen_share = Some(user_id);
        if !window.is_fullscreen() {
            window.toggle_fullscreen();
            self.fullscreen_entered_os = true;
        } else {
            self.fullscreen_entered_os = false;
        }
        cx.notify();
    }

    pub fn exit_fullscreen_screen_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen_screen_share.take().is_some() {
            if self.fullscreen_entered_os && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.fullscreen_entered_os = false;
            cx.notify();
        }
    }

    pub fn pop_out_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = window;

        let Some(light) = self.chat_app.active_call_light() else {
            self.status_message = "Join a voice or video call first to pop it out".to_string();
            cx.notify();
            return;
        };

        let theme = CallWindowTheme::from(self.palette(cx));
        let config = CallWindowConfig::for_call(&light.snapshot, theme, "Dock to App");
        let data_source: Arc<dyn CallDataSource> = Arc::new(self.chat_app.call_read_handle());
        let cmd_tx = self.call_window_cmd_tx.clone();
        let commands: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
            let _ = cmd_tx.send(cmd);
        }));

        #[cfg(not(target_arch = "wasm32"))]
        let pop_result = self.call_window.pop_out(cx, config, data_source, commands);
        #[cfg(target_arch = "wasm32")]
        let pop_result = self
            .call_window
            .pop_out((window, cx), config, data_source, commands);

        match pop_result {
            Ok(PopOutOutcome::Opened) => {
                self.call_video_cache.clear();
                self.status_message = "Popped out call into separate window".to_string();
            }
            Ok(PopOutOutcome::FocusedExisting) => {
                self.status_message = "Focused popped-out call window".to_string();
            }
            Err(e) => {
                self.status_message = format!("Failed to pop out call: {e}");
            }
        }
        cx.notify();
    }

    pub fn dock_call_window(&mut self, cx: &mut Context<Self>) {
        if self.call_window.dock() {
            self.status_message = "Docked call back into main window".to_string();
            let _ = self.refresh_live_media_only();
            cx.notify();
        }
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_mute() {
            Ok(muted) => {
                self.refresh_snapshot(&[]);
                self.status_message = if muted {
                    "Microphone muted".to_string()
                } else {
                    "Microphone unmuted".to_string()
                };
            }
            Err(e) => self.status_message = format!("Mute toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_deafen() {
            Ok(deafened) => {
                self.refresh_snapshot(&[]);
                self.status_message = if deafened {
                    "Audio output deafened".to_string()
                } else {
                    "Audio output enabled".to_string()
                };
            }
            Err(e) => self.status_message = format!("Deafen toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn toggle_video(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_video() {
            Ok(enabled) => {
                self.refresh_snapshot(&[]);
                self.status_message = if enabled {
                    "Camera enabled".to_string()
                } else {
                    "Camera disabled".to_string()
                };
            }
            Err(e) => self.status_message = format!("Video toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn update_media_settings(&mut self, mut settings: MediaSettings, cx: &mut Context<Self>) {
        settings.sanitize();
        match self.chat_app.update_media_settings(settings) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Updated audio/video device settings".to_string();
            }
            Err(e) => self.status_message = format!("Media settings error: {e}"),
        }
        cx.notify();
    }

    pub fn mutate_media_settings(
        &mut self,
        f: impl FnOnce(&mut MediaSettings),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.media_settings.clone();
        f(&mut next);
        self.update_media_settings(next, cx);
    }

    pub fn refresh_media_devices(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let inventory = self.chat_app.enumerate_media_devices();
            self.status_message = format!(
                "Found {} mic(s), {} speaker(s), {} camera(s)",
                inventory.audio_inputs.len(),
                inventory.audio_outputs.len(),
                inventory.video_inputs.len()
            );
            self.device_inventory = inventory;
            cx.notify();
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Enumerating browser media devices...".to_string();
            cx.notify();
            cx.spawn(async move |this, cx| {
                let inventory = crate::web::enumerate_browser_devices().await;
                let _ = this.update(cx, |app, cx| {
                    app.status_message = format!(
                        "Found {} mic(s), {} speaker(s), {} camera(s)",
                        inventory.audio_inputs.len(),
                        inventory.audio_outputs.len(),
                        inventory.video_inputs.len()
                    );
                    app.device_inventory = inventory;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn toggle_mic_test(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.chat_app.mic_test_status().0 {
                self.chat_app.stop_mic_test();
                self.refresh_snapshot(&[]);
                self.status_message = "Stopped microphone test".to_string();
            } else {
                self.chat_app.start_mic_test();
                self.refresh_snapshot(&[]);
                self.status_message = self.mic_test_status.clone();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message =
                "Local microphone loopback test is native desktop only".to_string();
        }
        cx.notify();
    }

    pub fn test_speaker(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            match self.chat_app.test_speaker() {
                Ok(msg) => self.status_message = msg,
                Err(e) => self.status_message = format!("Speaker test failed: {e}"),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Speaker test chime is native desktop only".to_string();
        }
        cx.notify();
    }

    pub fn toggle_camera_test(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.chat_app.camera_test_status().0 {
                self.chat_app.stop_camera_test();
                self.refresh_snapshot(&[]);
                self.status_message = "Stopped camera preview".to_string();
            } else {
                self.chat_app.start_camera_test();
                self.refresh_snapshot(&[]);
                self.status_message = self.camera_test_status.clone();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message =
                "Standalone camera test preview is native desktop only".to_string();
        }
        cx.notify();
    }
}
