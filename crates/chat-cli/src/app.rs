use std::str::FromStr;
use std::sync::Arc;

use crate::{
    config::ProjectConfig,
    event::{AppEvent, Event, EventHandler},
    ui::{self, ActiveTab, Handler},
};

use libp2p::multiaddr::Protocol;
use ratatui::DefaultTerminal;
use streuen_call_ui::{
    BoxedStandaloneBackend, CallCommand, CallCommandSink, CallDataSource, CallWindowConfig,
    CallWindowController, CallWindowTheme, FnCommandSink, PopOutOutcome,
    StandaloneCallWindowBackend, UnsupportedCallWindowBackend,
};
use streuen_chat::{ContactTicket, PairingTicket, app::ToChat};
use streuen_storage::{FileStorage, StorageBackend, UserId};

/// Application.
pub struct App {
    /// Is the application running?
    pub running: bool,
    /// Event handler.
    pub events: EventHandler,
    /// Core P2P Chat App.
    pub chat_app: streuen_chat::ChatApp,
    /// UI component state.
    pub ui_state: ui::State,
    /// Popped-out call window controller backed by `streuen-call-ui`.
    pub call_window: CallWindowController<BoxedStandaloneBackend>,
}

impl App {
    /// Constructs a new instance of [`App`] backed by persistent `FileStorage` without a GUI window host.
    pub fn new(project_config: &ProjectConfig) -> color_eyre::Result<Self> {
        Self::with_call_window_backend(
            project_config,
            UnsupportedCallWindowBackend::new("no call window host attached"),
        )
    }

    /// Constructs a new instance of [`App`] backed by persistent `FileStorage` and a call window backend.
    pub fn with_call_window_backend(
        project_config: &ProjectConfig,
        call_window_backend: impl StandaloneCallWindowBackend + 'static,
    ) -> color_eyre::Result<Self> {
        let storage = FileStorage::new(project_config.data_dir());
        Self::with_storage_and_call_window_backend(Box::new(storage), call_window_backend)
    }

    /// Constructs a new instance of [`App`] with custom storage and call window backend (useful for tests).
    pub fn with_storage_and_call_window_backend(
        storage: Box<dyn StorageBackend>,
        call_window_backend: impl StandaloneCallWindowBackend + 'static,
    ) -> color_eyre::Result<Self> {
        let mut chat_app =
            streuen_chat::ChatApp::with_storage("Me".to_string(), "CLI".to_string(), storage)?;

        // Seed a default #general channel on a brand-new account so the Channels tab is immediately usable.
        if chat_app.channels().is_empty() && chat_app.contacts().is_empty() {
            let _ = chat_app.create_channel("general".to_string());
        }

        let ui_state = ui::State::new(&chat_app);
        Ok(Self {
            running: true,
            events: EventHandler::new(),
            chat_app,
            ui_state,
            call_window: CallWindowController::new(BoxedStandaloneBackend::new(
                call_window_backend,
            )),
        })
    }

    /// Run the application's main loop.
    pub async fn run(mut self, mut terminal: DefaultTerminal) -> color_eyre::Result<()> {
        let bootstrap_peers = [
            "QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
            "QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
            "QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
            "QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
        ];

        let bootstrap_addrs: Vec<libp2p::Multiaddr> = bootstrap_peers
            .iter()
            .filter_map(|peer| format!("/dnsaddr/bootstrap.libp2p.io/p2p/{peer}").parse().ok())
            .collect();
        self.chat_app
            .chat_dispatch(ToChat::AddBootstrapPeers(bootstrap_addrs));

        // Listen on all interfaces and whatever port the OS assigns.
        self.chat_app
            .chat_dispatch(ToChat::ListenOn("/ip4/0.0.0.0/udp/0/quic-v1".parse()?));
        self.chat_app
            .chat_dispatch(ToChat::ListenOn("/ip4/0.0.0.0/tcp/0".parse()?));

        while self.running {
            terminal.draw(|frame| frame.render_widget(&self.ui_state, frame.area()))?;
            let event = self.events.next().await?;
            if event.should_quit() {
                self.quit();
                continue;
            }

            match event {
                Event::Tick => {
                    let swarm_events = self.chat_app.drain_events();
                    let has_active_call = self.chat_app.active_call_light().is_some();
                    self.call_window.sync_has_active_call(has_active_call);
                    self.ui_state.set_call_window_open(self.call_window.is_open());
                    let live_media_active = has_active_call
                        || self.chat_app.mic_test_status().0
                        || self.chat_app.camera_test_status().0;
                    if !swarm_events.is_empty() || live_media_active {
                        self.ui_state.sync_from_app(&self.chat_app, &swarm_events);
                    }
                }
                Event::App(app_event) => {
                    self.handle_app_event(app_event);
                }
                other => {
                    self.ui_state.handle(&mut self.events.sender(), other)?;
                }
            }
        }
        Ok(())
    }

    pub fn handle_app_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Quit => self.quit(),
            AppEvent::CopyContactTicket => match self.chat_app.create_contact_ticket() {
                Ok(ticket) => match ticket.encode() {
                    Ok(encoded) => {
                        let status = match cli_clipboard::set_contents(encoded.clone()) {
                            Ok(_) => format!("Copied Contact Ticket ({} chars)", encoded.len()),
                            Err(_) => format!("Contact Ticket: {encoded}"),
                        };
                        self.ui_state.set_status(status);
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Ticket encode failed: {e}")),
                },
                Err(e) => self
                    .ui_state
                    .set_status(format!("Ticket creation failed: {e}")),
            },
            AppEvent::CopyDevicePeerId => {
                let pid = self.chat_app.device_peer_id().to_base58();
                let status = match cli_clipboard::set_contents(pid.clone()) {
                    Ok(_) => format!("Copied Device PeerId: {pid}"),
                    Err(_) => format!("Failed to copy PeerId: {pid}"),
                };
                self.ui_state.set_status(status);
            }
            AppEvent::CreateAndCopyPairingTicket => match self.chat_app.create_pairing_ticket() {
                Ok(ticket) => match ticket.encode() {
                    Ok(encoded) => {
                        let status = match cli_clipboard::set_contents(encoded.clone()) {
                            Ok(_) => "Copied Pairing Ticket (valid 5 min)".to_string(),
                            Err(_) => format!("Pairing Ticket: {encoded}"),
                        };
                        self.ui_state.set_status(status);
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Pairing encode failed: {e}")),
                },
                Err(e) => self
                    .ui_state
                    .set_status(format!("Pairing ticket failed: {e}")),
            },
            AppEvent::ConnectInput(raw) => {
                let input = raw.trim();
                if input.is_empty() {
                    return;
                }
                if let Ok(contact_ticket) = ContactTicket::decode(input) {
                    let name = contact_ticket.display_name.clone();
                    let uid = contact_ticket.user_id.clone();
                    match self.chat_app.add_contact_ticket(contact_ticket) {
                        Ok(_) => {
                            self.ui_state.sync_from_app(&self.chat_app, &[]);
                            self.ui_state.select_dm_contact(&uid);
                            self.ui_state
                                .set_status(format!("Added & dialing contact @{name}"));
                        }
                        Err(e) => self.ui_state.set_status(format!("Contact error: {e}")),
                    }
                } else if let Ok(pairing_ticket) = PairingTicket::decode(input) {
                    self.chat_app.pair_with_ticket(pairing_ticket);
                    self.ui_state
                        .set_status("Redeeming pairing ticket & syncing account...".to_string());
                } else if let Ok(addr) = libp2p::Multiaddr::from_str(input) {
                    self.chat_app.chat_dispatch(ToChat::DialAddr(addr.clone()));
                    self.ui_state.set_status(format!("Dialing {addr}"));
                } else if let Ok(peer_id) = libp2p::PeerId::from_str(input) {
                    self.chat_app.chat_dispatch(ToChat::Connect(peer_id));
                    self.ui_state.set_status(format!("Connecting to {peer_id}"));
                } else {
                    self.ui_state.set_status(
                        "Invalid input: expected Contact Ticket, Pairing Ticket, Multiaddr, or PeerId"
                            .to_string(),
                    );
                }
            }
            AppEvent::AddDmContact { target, nickname } => {
                let target_trimmed = target.trim();
                let nick_trimmed = nickname.trim();
                if target_trimmed.is_empty() {
                    return;
                }

                if let Ok(mut ticket) = ContactTicket::decode(target_trimmed) {
                    if !nick_trimmed.is_empty() {
                        ticket.display_name = nick_trimmed.to_string();
                    }
                    let name = ticket.display_name.clone();
                    let uid = ticket.user_id.clone();
                    match self.chat_app.add_contact_ticket(ticket) {
                        Ok(_) => {
                            self.ui_state.sync_from_app(&self.chat_app, &[]);
                            self.ui_state.select_dm_contact(&uid);
                            self.ui_state
                                .set_status(format!("Added @{name} to Direct Messages & dialing"));
                        }
                        Err(e) => self.ui_state.set_status(format!("Add contact failed: {e}")),
                    }
                } else if let Ok(addr) = libp2p::Multiaddr::from_str(target_trimmed) {
                    let peer_id = addr.iter().find_map(|p| match p {
                        Protocol::P2p(pid) => Some(pid),
                        _ => None,
                    });
                    let uid_str = peer_id
                        .map(|p| p.to_base58())
                        .unwrap_or_else(|| target_trimmed.to_string());
                    match UserId::from_str(&uid_str) {
                        Ok(uid) => {
                            let name = if nick_trimmed.is_empty() {
                                uid.short()
                            } else {
                                nick_trimmed.to_string()
                            };
                            match self.chat_app.add_manual_contact(
                                uid.clone(),
                                name.clone(),
                                vec![addr],
                                peer_id,
                            ) {
                                Ok(_) => {
                                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                                    self.ui_state.select_dm_contact(&uid);
                                    self.ui_state
                                        .set_status(format!("Added @{name} & dialing address"));
                                }
                                Err(e) => {
                                    self.ui_state.set_status(format!("Add contact failed: {e}"))
                                }
                            }
                        }
                        Err(e) => self.ui_state.set_status(format!("Invalid address: {e}")),
                    }
                } else if let Ok(peer_id) = libp2p::PeerId::from_str(target_trimmed) {
                    match UserId::from_str(&peer_id.to_base58()) {
                        Ok(uid) => {
                            let name = if nick_trimmed.is_empty() {
                                uid.short()
                            } else {
                                nick_trimmed.to_string()
                            };
                            match self.chat_app.add_manual_contact(
                                uid.clone(),
                                name.clone(),
                                Vec::new(),
                                Some(peer_id),
                            ) {
                                Ok(_) => {
                                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                                    self.ui_state.select_dm_contact(&uid);
                                    self.ui_state
                                        .set_status(format!("Added @{name} & connecting to peer"));
                                }
                                Err(e) => {
                                    self.ui_state.set_status(format!("Add contact failed: {e}"))
                                }
                            }
                        }
                        Err(e) => self.ui_state.set_status(format!("Invalid PeerId: {e}")),
                    }
                } else if let Ok(uid) = UserId::from_str(target_trimmed) {
                    let name = if nick_trimmed.is_empty() {
                        uid.short()
                    } else {
                        nick_trimmed.to_string()
                    };
                    match self
                        .chat_app
                        .add_manual_contact(uid.clone(), name.clone(), Vec::new(), None)
                    {
                        Ok(_) => {
                            self.ui_state.sync_from_app(&self.chat_app, &[]);
                            self.ui_state.select_dm_contact(&uid);
                            self.ui_state
                                .set_status(format!("Added @{name} to Direct Messages"));
                        }
                        Err(e) => self.ui_state.set_status(format!("Add contact failed: {e}")),
                    }
                } else {
                    self.ui_state
                        .set_status("Could not parse contact identifier".to_string());
                }
            }
            AppEvent::RemoveContact(user_id) => match self.chat_app.remove_contact(user_id) {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state
                        .set_status("Removed contact from Direct Messages".to_string());
                }
                Err(e) => self.ui_state.set_status(format!("Remove failed: {e}")),
            },
            AppEvent::CreateChannel { name, kind } => {
                match self.chat_app.create_channel_with_kind(name.clone(), kind) {
                    Ok((conv_id, _)) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        self.ui_state.select_channel(&conv_id);
                        self.ui_state.select_tab(ActiveTab::Channels);
                        let clean = name.trim().trim_start_matches('#');
                        self.ui_state.set_status(format!(
                            "Created {} channel {}{clean}",
                            kind.label().to_lowercase(),
                            kind.icon()
                        ));
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Create channel failed: {e}")),
                }
            }
            AppEvent::LeaveChannel(conv_id) => match self.chat_app.leave_channel(conv_id) {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status("Left channel".to_string());
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Leave channel failed: {e}")),
            },
            AppEvent::JoinCall(conv_id) => match self.chat_app.join_call(conv_id) {
                Ok(snap) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status(format!(
                        "Joined {} call: {} ({})",
                        snap.channel_kind.label().to_lowercase(),
                        snap.channel_name,
                        snap.audio_engine_status
                    ));
                }
                Err(e) => self.ui_state.set_status(format!("Join call failed: {e}")),
            },
            AppEvent::DropCall => match self.chat_app.drop_call() {
                Ok(_) => {
                    self.call_window.dock();
                    self.ui_state.set_call_window_open(false);
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status("Dropped from call".to_string());
                }
                Err(e) => self.ui_state.set_status(format!("Drop call failed: {e}")),
            },
            AppEvent::ToggleMute => match self.chat_app.toggle_mute() {
                Ok(muted) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status(if muted {
                        "Microphone muted".to_string()
                    } else {
                        "Microphone unmuted".to_string()
                    });
                }
                Err(e) => self.ui_state.set_status(format!("Mute toggle failed: {e}")),
            },
            AppEvent::ToggleDeafen => match self.chat_app.toggle_deafen() {
                Ok(deafened) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status(if deafened {
                        "Audio output deafened".to_string()
                    } else {
                        "Audio output enabled".to_string()
                    });
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Deafen toggle failed: {e}")),
            },
            AppEvent::ToggleVideo => match self.chat_app.toggle_video() {
                Ok(enabled) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status(if enabled {
                        "Camera enabled (pop out call with [o] to view video)".to_string()
                    } else {
                        "Camera disabled".to_string()
                    });
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Video toggle failed: {e}")),
            },
            AppEvent::PopOutCall => {
                let Some((snap, _, _)) = self.chat_app.active_call_light() else {
                    self.ui_state
                        .set_status("Join a voice or video call first to pop it out".to_string());
                    return;
                };
                let config = CallWindowConfig::for_call(
                    &snap,
                    CallWindowTheme::dark_default(),
                    "Return to Terminal",
                );
                let data_source: Arc<dyn CallDataSource> =
                    Arc::new(self.chat_app.call_read_handle());
                let sender = self.events.sender();
                let commands: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
                    let mut tx = sender.clone();
                    let ev = match cmd {
                        CallCommand::ToggleMute => AppEvent::ToggleMute,
                        CallCommand::ToggleDeafen => AppEvent::ToggleDeafen,
                        CallCommand::ToggleVideo => AppEvent::ToggleVideo,
                        CallCommand::DropCall => AppEvent::DropCall,
                        CallCommand::WindowClosed => AppEvent::CallWindowClosed,
                    };
                    let _ = tx.send(ev);
                }));
                match self
                    .call_window
                    .pop_out((), config, data_source, commands)
                {
                    Ok(PopOutOutcome::Opened) => {
                        self.ui_state.set_call_window_open(true);
                        self.ui_state
                            .set_status("Popped out call into native window".to_string());
                    }
                    Ok(PopOutOutcome::FocusedExisting) => {
                        self.ui_state.set_call_window_open(true);
                        self.ui_state
                            .set_status("Focused popped-out call window".to_string());
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Failed to pop out call: {e}")),
                }
            }
            AppEvent::DockCallWindow => {
                if self.call_window.dock() {
                    self.ui_state.set_call_window_open(false);
                    self.ui_state.set_status(
                        "Closed call window — call continues in terminal".to_string(),
                    );
                }
            }
            AppEvent::CallWindowClosed => {
                let has_call = self.chat_app.active_call_light().is_some();
                self.call_window.sync_has_active_call(has_call);
                self.ui_state.set_call_window_open(self.call_window.is_open());
                if has_call {
                    self.ui_state.set_status(
                        "Call window closed — call continues in terminal ([o] to pop out again)"
                            .to_string(),
                    );
                }
            }
            AppEvent::UpdateMediaSettings(settings) => {
                match self.chat_app.update_media_settings(settings) {
                    Ok(_) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        self.ui_state
                            .set_status("Updated audio/video device settings".to_string());
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Media settings error: {e}")),
                }
            }
            AppEvent::RefreshMediaDevices => {
                let inventory = self.chat_app.enumerate_media_devices();
                let summary = format!(
                    "Found {} mic(s), {} speaker(s), {} camera(s)",
                    inventory.audio_inputs.len(),
                    inventory.audio_outputs.len(),
                    inventory.video_inputs.len()
                );
                self.ui_state.refresh_media_devices(inventory);
                self.ui_state.set_status(summary);
            }
            AppEvent::ToggleMicTest => {
                if self.chat_app.mic_test_status().0 {
                    self.chat_app.stop_mic_test();
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status("Stopped microphone test".to_string());
                } else {
                    self.chat_app.start_mic_test();
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    let (_, _, _, label) = self.chat_app.mic_test_status();
                    self.ui_state.set_status(label);
                }
            }
            AppEvent::TestSpeaker => match self.chat_app.test_speaker() {
                Ok(msg) => self.ui_state.set_status(msg),
                Err(e) => self.ui_state.set_status(format!("Speaker test failed: {e}")),
            },
            AppEvent::ToggleCameraTest => {
                if self.chat_app.camera_test_status().0 {
                    self.chat_app.stop_camera_test();
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status("Stopped camera preview".to_string());
                } else {
                    self.chat_app.start_camera_test();
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    let (_, _, label) = self.chat_app.camera_test_status();
                    self.ui_state.set_status(label);
                }
            }
            AppEvent::InviteUserToChannel {
                conversation_id,
                channel_name,
                invitee_user_id,
                invitee_nickname,
            } => {
                let online = self.chat_app.is_user_online(&invitee_user_id);
                match self.chat_app.invite_user_to_channel(
                    conversation_id,
                    channel_name.clone(),
                    invitee_user_id,
                ) {
                    Ok(_) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        let delivery = if online {
                            "invite sent over P2P"
                        } else {
                            "recorded in DAG; will sync when online"
                        };
                        self.ui_state.set_status(format!(
                            "Invited @{invitee_nickname} to #{channel_name} ({delivery})"
                        ));
                    }
                    Err(e) => self.ui_state.set_status(format!("Invite failed: {e}")),
                }
            }
            AppEvent::SetDisplayName(name) => match self.chat_app.set_display_name(name.clone()) {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state
                        .set_status(format!("Display name updated to \"{name}\""));
                }
                Err(e) => self.ui_state.set_status(format!("Name update failed: {e}")),
            },
            AppEvent::SendMessage {
                conversation_id,
                text,
                recipient_user,
            } => {
                match self
                    .chat_app
                    .send_text_message(conversation_id, text, recipient_user)
                {
                    Ok(_) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                    }
                    Err(e) => self.ui_state.set_status(format!("Send failed: {e}")),
                }
            }
        }
    }

    /// Set running to false to quit the application.
    pub fn quit(&mut self) {
        self.call_window.dock();
        self.running = false;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use streuen_call_ui::{CallCommand, MockCallWindowBackend};
    use streuen_storage::{ChannelKind, MemoryStorage};

    use super::*;

    #[tokio::test]
    async fn cli_pop_out_opens_window_serves_video_and_routes_commands() {
        let (backend, mock_state) = MockCallWindowBackend::new();
        let mut app = App::with_storage_and_call_window_backend(
            Box::new(MemoryStorage::new()),
            backend,
        )
        .unwrap();

        // Pop out without an active call does not open a window.
        app.handle_app_event(AppEvent::PopOutCall);
        assert!(!app.call_window.is_open());
        assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 0);

        // Create & join a video channel, push a video frame, then pop out!
        let (video_id, _) = app
            .chat_app
            .create_channel_with_kind("standup".into(), ChannelKind::Video)
            .unwrap();
        app.handle_app_event(AppEvent::JoinCall(video_id));
        let frame = streuen_chat::media::generate_test_pattern_frame(32, 24, 1, 50, false);
        app.chat_app.push_external_video_frame(frame.clone());

        app.handle_app_event(AppEvent::PopOutCall);
        assert!(app.call_window.is_open());
        assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);

        // Video frame is visible through the popped-out call window's CallDataSource.
        let ds = mock_state.last_data_source.lock().unwrap().clone().unwrap();
        assert_eq!(ds.local_video_frame(), Some(frame));

        // Pressing PopOutCall again focuses the existing window rather than spawning a second one.
        app.handle_app_event(AppEvent::PopOutCall);
        assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);
        assert_eq!(mock_state.focus_count.load(Ordering::SeqCst), 1);

        // Commands emitted by the call window arrive on the CLI event loop.
        mock_state.emit_command(CallCommand::ToggleMute);
        match app.events.next().await.unwrap() {
            Event::App(AppEvent::ToggleMute) => {}
            other => panic!("expected AppEvent::ToggleMute, got {other:?}"),
        }

        // Docking closes the window while keeping the call active.
        app.handle_app_event(AppEvent::DockCallWindow);
        assert!(!app.call_window.is_open());
        assert!(app.chat_app.active_call_light().is_some());

        // Re-pop out, then DropCall closes the popped-out window automatically.
        app.handle_app_event(AppEvent::PopOutCall);
        assert!(app.call_window.is_open());
        app.handle_app_event(AppEvent::DropCall);
        assert!(!app.call_window.is_open());
        assert!(app.chat_app.active_call_light().is_none());
    }
}
