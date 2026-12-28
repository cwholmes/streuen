use gpui::{Context, Window};
#[cfg(not(target_arch = "wasm32"))]
use streuen_call_ui::gpui::video_frame_to_render_image;
use streuen_call_ui::CallCommand;
use streuen_chat::app::ToApp;
use streuen_storage::ConversationId;

use super::StreuenApp;

impl StreuenApp {
    pub(super) fn poll_swarm_and_media(&mut self, cx: &mut Context<Self>) {
        // First handle any commands triggered from a popped-out call window.
        let mut pending_cmds = Vec::new();
        while let Ok(cmd) = self.call_window_cmd_rx.try_recv() {
            pending_cmds.push(cmd);
        }
        for cmd in pending_cmds {
            match cmd {
                CallCommand::ToggleMute => self.toggle_mute(cx),
                CallCommand::ToggleDeafen => self.toggle_deafen(cx),
                CallCommand::ToggleVideo => self.toggle_video(cx),
                CallCommand::OpenScreenSharePicker => self.open_screen_share_modal(cx),
                CallCommand::StopScreenShare => self.stop_screen_share(cx),
                CallCommand::WatchScreenShare(uid) => self.watch_screen_share(uid, cx),
                CallCommand::StopWatchingScreenShare(uid) => {
                    self.stop_watching_screen_share(&uid, cx)
                }
                CallCommand::ToggleScreenAudioMute(uid) => {
                    self.toggle_screen_share_audio_mute(&uid, cx)
                }
                CallCommand::PopOutScreenShare(uid) => self.pop_out_screen_share(uid, None, cx),
                CallCommand::ScreenShareWindowClosed(uid) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.screen_share_windows.dock(&uid);
                    }
                    let _ = uid;
                    let _ = self.refresh_live_media_only();
                    cx.notify();
                }
                CallCommand::DropCall => self.drop_call(cx),
                CallCommand::WindowClosed => {
                    self.call_window
                        .sync_has_active_call(self.active_call.is_some());
                    if self.active_call.is_some() {
                        self.status_message = "Call docked back into main window".to_string();
                    }
                    cx.notify();
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            if let Some(light) = self.chat_app.active_call_light()
                && light.snapshot.channel_kind.supports_video()
                && light.snapshot.local_video_enabled
            {
                let call = light.snapshot;
                let settings = self.chat_app.media_settings();
                let (pw, ph) = settings.video_resolution.preview_dimensions();
                let frame = streuen_chat::media::generate_test_pattern_frame(
                    pw,
                    ph,
                    self.web_video_tick,
                    call.local_audio_level,
                    settings.video_mirror,
                );
                self.web_video_tick = self.web_video_tick.wrapping_add(1);
                self.chat_app.push_external_video_frame(frame);
            }
        }

        let events = self.chat_app.drain_events();

        #[cfg(target_arch = "wasm32")]
        {
            let settings = self.chat_app.media_settings();
            let deafened = self
                .active_call
                .as_ref()
                .map(|c| c.local_deafened)
                .unwrap_or(false);
            for ev in &events {
                if let ToApp::AudioFrameReceived {
                    sample_rate_hz,
                    mulaw_bytes,
                    ..
                } = ev
                {
                    crate::web::play_mulaw_audio_frame(
                        &mut self.web_audio_ctx,
                        mulaw_bytes,
                        *sample_rate_hz,
                        settings.output_volume,
                        deafened,
                    );
                }
            }
        }

        let needs_full_refresh = events.iter().any(|ev| {
            !matches!(
                ev,
                ToApp::CallMediaUpdated { .. } | ToApp::AudioFrameReceived { .. }
            )
        });

        if needs_full_refresh {
            self.refresh_snapshot(&events);
            cx.notify();
        } else if self.refresh_live_media_only() {
            cx.notify();
        }
    }

    /// Lightweight hot-path refresh for active calls, mic test, and camera preview.
    /// Avoids locking `LocalStore`, re-decrypting chat history, or cloning unchanged RGB frames.
    pub(super) fn refresh_live_media_only(&mut self) -> bool {
        let mut changed = false;

        // 1. Active call metadata + changed camera & screen-share textures only
        let prev_call = self.active_call.clone();
        if let Some(light) = self.chat_app.active_call_light() {
            if prev_call.as_ref() != Some(&light.snapshot) {
                changed = true;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self
                .screen_share_windows
                .sync_active_call(Some(&light.snapshot), &self.local_user_id)
            {
                changed = true;
            }
            if let Some(ref fs_uid) = self.fullscreen_screen_share {
                let valid = if fs_uid == &self.local_user_id {
                    light.snapshot.local_screen_sharing
                } else {
                    light.snapshot.watched_screen_shares.contains(fs_uid)
                        && light
                            .snapshot
                            .participants
                            .iter()
                            .any(|p| &p.user_id == fs_uid && p.screen_sharing)
                };
                if !valid {
                    self.fullscreen_screen_share = None;
                    changed = true;
                }
            }
            self.active_call = Some(light.snapshot);
            if self.call_window.sync_has_active_call(true) {
                changed = true;
            }
            if self.call_window.is_open() {
                // Popped-out call window owns GPU rendering while open; release inline textures.
                if self.call_video_cache.local_image.is_some()
                    || !self.call_video_cache.remote_images.is_empty()
                    || self.call_video_cache.local_screen_image.is_some()
                    || !self.call_video_cache.remote_screen_images.is_empty()
                {
                    self.call_video_cache.clear();
                    changed = true;
                }
            } else {
                let chat_app = &self.chat_app;
                if self.call_video_cache.sync(
                    light.local_video_gen,
                    &light.remote_video_gens,
                    || chat_app.active_call_local_frame(),
                    |uid| chat_app.active_call_remote_frame(uid),
                ) {
                    changed = true;
                }
                if self.call_video_cache.sync_screens(
                    light.local_screen_gen,
                    &light.remote_screen_gens,
                    || chat_app.active_call_local_screen_frame(),
                    |uid| chat_app.active_call_remote_screen_frame(uid),
                ) {
                    changed = true;
                }
            }
        } else if self.active_call.is_some() {
            self.active_call = None;
            self.call_video_cache.clear();
            self.call_window.sync_has_active_call(false);
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.screen_share_windows.dock_all();
            }
            self.fullscreen_screen_share = None;
            changed = true;
        }

        #[cfg(target_arch = "wasm32")]
        self.call_window.backend_mut().clear_if_closed();

        // 2. Mic test live VU meter & Settings camera preview (native only)
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (mic_on, mic_level, mic_speaking, mic_status) = self.chat_app.mic_test_status();
            if self.mic_test_active != mic_on
                || (mic_on
                    && (self.mic_test_level != mic_level
                        || self.mic_test_speaking != mic_speaking
                        || self.mic_test_status != mic_status))
            {
                self.mic_test_active = mic_on;
                self.mic_test_level = mic_level;
                self.mic_test_speaking = mic_speaking;
                self.mic_test_status = mic_status;
                changed = true;
            }

            let (cam_on, cam_gen, maybe_cam_frame, cam_status) = self
                .chat_app
                .camera_test_status_if_changed(self.last_camera_gen);
            if self.camera_test_active != cam_on
                || (cam_on && self.camera_test_status != cam_status)
            {
                self.camera_test_active = cam_on;
                self.camera_test_status = cam_status;
                changed = true;
            }
            if cam_on {
                if let Some(frame) = maybe_cam_frame
                    && let Some(img) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.camera_preview_image.replace(img) {
                        self.pending_drop_images.push(old);
                    }
                    self.last_camera_gen = cam_gen;
                    self.last_camera_dims = Some((frame.width, frame.height));
                    changed = true;
                }
            } else if self.camera_preview_image.is_some() || self.last_camera_gen != 0 {
                if let Some(old) = self.camera_preview_image.take() {
                    self.pending_drop_images.push(old);
                }
                self.last_camera_gen = 0;
                self.last_camera_dims = None;
                changed = true;
            }
        }

        changed
    }

    pub fn refresh_snapshot(&mut self, events: &[ToApp]) {
        for ev in events {
            match ev {
                ToApp::IdentitySynced {
                    user_id,
                    device_count,
                } => {
                    self.status_message = format!(
                        "Synced identity {} ({device_count} device(s))",
                        user_id.short()
                    );
                }
                ToApp::DevicePaired {
                    user_id,
                    device_peer_id,
                } => {
                    self.status_message =
                        format!("Paired device {device_peer_id} under {}", user_id.short());
                }
                ToApp::ChannelInvited {
                    channel_name,
                    channel_kind,
                    inviter_user_id,
                    ..
                } => {
                    self.status_message = format!(
                        "Joined {}{channel_name} ({}) — invited by {}",
                        channel_kind.icon(),
                        channel_kind.label(),
                        inviter_user_id.short()
                    );
                }
                ToApp::CallParticipantsUpdated { conversation_id } => {
                    let count = self.chat_app.call_participants_for(conversation_id).len();
                    self.status_message =
                        format!("Call roster updated in {conversation_id} ({count} in call)");
                }
                ToApp::ScreenShareEnded { reason, .. } => {
                    self.status_message = format!("Screen share stopped: {reason}");
                }
                ToApp::MessageReceived {
                    conversation_id, ..
                } => {
                    self.status_message = format!("New message in {conversation_id}");
                }
                ToApp::HistorySynced {
                    conversation_id,
                    added_blocks,
                } => {
                    self.status_message =
                        format!("Synced {added_blocks} block(s) in {conversation_id}");
                }
                ToApp::Error(err) => {
                    self.status_message = format!("Error: {err}");
                }
                _ => {}
            }
        }

        self.local_user_id = self.chat_app.user_id();
        self.display_name = self.chat_app.current_user().name().to_string();
        self.device_peer_id = self.chat_app.device_peer_id();
        self.linked_devices = self.chat_app.identity_chain().active_devices().len();
        self.connected_peers = self.chat_app.connected_peer_count();
        self.listen_addrs = self.chat_app.listen_addrs();

        self.contacts = self.chat_app.contacts();
        self.contacts.sort_by_key(|a| a.nickname.to_lowercase());

        self.channels = self.chat_app.channels_with_info();
        self.channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        self.online_users.clear();
        self.nicknames = self.chat_app.known_display_names().into_iter().collect();
        self.dm_messages.clear();

        for c in &self.contacts {
            if self.chat_app.is_user_online(&c.user_id) {
                self.online_users.insert(c.user_id.clone());
            }
            self.nicknames.insert(c.user_id.clone(), c.nickname.clone());
            let dm_id = ConversationId::direct(&self.local_user_id, &c.user_id);
            self.dm_messages
                .insert(dm_id.clone(), self.chat_app.messages_for(&dm_id));
        }

        self.channel_members.clear();
        self.channel_messages.clear();
        self.call_participants.clear();
        for ch in &self.channels {
            let cid = &ch.conversation_id;
            let mut members = self.chat_app.channel_participants(cid);
            if !members.contains(&self.local_user_id) {
                members.insert(0, self.local_user_id.clone());
            }
            self.channel_members.insert(cid.clone(), members);
            self.channel_messages
                .insert(cid.clone(), self.chat_app.messages_for(cid));
            if ch.kind.is_call_channel() {
                self.call_participants
                    .insert(cid.clone(), self.chat_app.call_participants_for(cid));
            }
        }

        // Preserve or pick default selections
        if let Some(ref sel) = self.selected_dm_user {
            if !self.contacts.iter().any(|c| &c.user_id == sel) {
                self.selected_dm_user = self.contacts.first().map(|c| c.user_id.clone());
            }
        } else {
            self.selected_dm_user = self.contacts.first().map(|c| c.user_id.clone());
        }

        if let Some(ref sel) = self.selected_channel_id {
            if !self.channels.iter().any(|c| &c.conversation_id == sel) {
                self.selected_channel_id = self.channels.first().map(|c| c.conversation_id.clone());
            }
        } else {
            self.selected_channel_id = self.channels.first().map(|c| c.conversation_id.clone());
        }

        self.media_settings = self.chat_app.media_settings();
        let _ = self.refresh_live_media_only();
    }

    pub fn flush_dropped_images(&mut self, window: &mut Window) {
        self.call_video_cache.flush_drops(window);
        for old in self.pending_drop_images.drain(..) {
            let _ = window.drop_image(old);
        }
    }
}
