use std::str::FromStr;
use std::sync::Arc;

use ratatui::DefaultTerminal;
use streuen_call_ui::{
    BoxedStandaloneBackend, CallCommand, CallCommandSink, CallDataSource, CallWindowConfig,
    CallWindowController, CallWindowTheme, FnCommandSink, PopOutOutcome,
    StandaloneCallWindowBackend, UnsupportedCallWindowBackend,
};
use streuen_chat::{ChatApp, ContactTicket, NetworkAddr, PairingTicket, app::ToChat};
use streuen_storage::{FileStorage, PeerId, StorageBackend, UserId};

use crate::{
    config::ProjectConfig,
    event::{AppEvent, Event, EventHandler},
    ui::{self, ActiveTab, Handler},
};

/// Terminal P2P chat application controller.
pub struct App {
    /// Is the application running?
    pub running: bool,
    /// Event handler.
    pub events: EventHandler,
    /// Core P2P Chat App.
    pub chat_app: ChatApp,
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

    /// Constructs a new instance of [`App`] with custom storage and call window backend.
    pub fn with_storage_and_call_window_backend(
        storage: Box<dyn StorageBackend>,
        call_window_backend: impl StandaloneCallWindowBackend + 'static,
    ) -> color_eyre::Result<Self> {
        let chat_app = ChatApp::with_storage("Me".to_string(), "CLI".to_string(), storage)?;
        Ok(Self::with_chat_app_and_call_window_backend(
            chat_app,
            call_window_backend,
        ))
    }

    /// Constructs a new instance of [`App`] around a pre-built [`ChatApp`] (useful for tests with custom backends).
    pub fn with_chat_app_and_call_window_backend(
        mut chat_app: ChatApp,
        call_window_backend: impl StandaloneCallWindowBackend + 'static,
    ) -> Self {
        // Seed a default #general channel on a brand-new account so the Channels tab is immediately usable.
        if chat_app.channels().is_empty() && chat_app.contacts().is_empty() {
            let _ = chat_app.create_channel("general".to_string());
        }

        let ui_state = ui::State::new(&chat_app);
        Self {
            running: true,
            events: EventHandler::new(),
            chat_app,
            ui_state,
            call_window: CallWindowController::new(BoxedStandaloneBackend::new(
                call_window_backend,
            )),
        }
    }

    /// Run the application's main loop.
    pub async fn run(mut self, mut terminal: DefaultTerminal) -> color_eyre::Result<()> {
        // Start default bootstrap peers & listeners for the configured network backend.
        self.chat_app.start_default_networking();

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
            AppEvent::CopyContactTicket
            | AppEvent::CopyDevicePeerId
            | AppEvent::CreateAndCopyPairingTicket
            | AppEvent::ConnectInput(_)
            | AppEvent::SetDisplayName(_) => self.handle_identity_event(event),
            AppEvent::AddDmContact { .. } | AppEvent::RemoveContact(_) => {
                self.handle_contact_event(event)
            }
            AppEvent::CreateChannel { .. }
            | AppEvent::LeaveChannel(_)
            | AppEvent::InviteUserToChannel { .. }
            | AppEvent::SendMessage { .. } => self.handle_channel_and_message_event(event),
            AppEvent::JoinCall(_)
            | AppEvent::DropCall
            | AppEvent::ToggleMute
            | AppEvent::ToggleDeafen
            | AppEvent::ToggleVideo
            | AppEvent::OpenScreenSharePicker
            | AppEvent::RefreshScreenShareSources
            | AppEvent::StartScreenShare(_)
            | AppEvent::StopScreenShare
            | AppEvent::OpenWatchScreenSharePicker
            | AppEvent::WatchScreenShare(_)
            | AppEvent::StopWatchingScreenShare(_)
            | AppEvent::StopWatchingAllScreenShares
            | AppEvent::ToggleScreenAudioMute(_)
            | AppEvent::PopOutCall
            | AppEvent::DockCallWindow
            | AppEvent::CallWindowClosed => self.handle_call_event(event),
            AppEvent::UpdateMediaSettings(_)
            | AppEvent::RefreshMediaDevices
            | AppEvent::ToggleMicTest
            | AppEvent::TestSpeaker
            | AppEvent::ToggleCameraTest => self.handle_media_event(event),
        }
    }

    fn handle_identity_event(&mut self, event: AppEvent) {
        match event {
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
                } else if let Ok(addr) = NetworkAddr::from_str(input) {
                    self.chat_app.chat_dispatch(ToChat::DialAddr(addr.clone()));
                    self.ui_state.set_status(format!("Dialing {addr}"));
                } else if let Ok(peer_id) = PeerId::from_str(input) {
                    self.chat_app.chat_dispatch(ToChat::Connect(peer_id));
                    self.ui_state.set_status(format!("Connecting to {peer_id}"));
                } else {
                    self.ui_state.set_status(
                        "Invalid input: expected Contact Ticket, Pairing Ticket, Multiaddr, or PeerId"
                            .to_string(),
                    );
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
            _ => unreachable!(),
        }
    }

    fn handle_contact_event(&mut self, event: AppEvent) {
        match event {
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
                } else if let Ok(addr) = NetworkAddr::from_str(target_trimmed) {
                    let peer_id = addr.embedded_peer_id();
                    let uid_str = peer_id
                        .map(|p| p.to_base58())
                        .unwrap_or_else(|| target_trimmed.to_string());
                    self.add_manual_contact_by_str(
                        &uid_str,
                        nick_trimmed,
                        vec![addr],
                        peer_id,
                        "dialing address",
                        "Invalid address",
                    );
                } else if let Ok(peer_id) = PeerId::from_str(target_trimmed) {
                    self.add_manual_contact_by_str(
                        &peer_id.to_base58(),
                        nick_trimmed,
                        Vec::new(),
                        Some(peer_id),
                        "connecting to peer",
                        "Invalid PeerId",
                    );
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
            _ => unreachable!(),
        }
    }

    fn add_manual_contact_by_str(
        &mut self,
        uid_str: &str,
        nick_trimmed: &str,
        addrs: Vec<NetworkAddr>,
        peer_id: Option<PeerId>,
        action_label: &str,
        err_prefix: &str,
    ) {
        match UserId::from_str(uid_str) {
            Ok(uid) => {
                let name = if nick_trimmed.is_empty() {
                    uid.short()
                } else {
                    nick_trimmed.to_string()
                };
                match self
                    .chat_app
                    .add_manual_contact(uid.clone(), name.clone(), addrs, peer_id)
                {
                    Ok(_) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        self.ui_state.select_dm_contact(&uid);
                        self.ui_state
                            .set_status(format!("Added @{name} & {action_label}"));
                    }
                    Err(e) => self.ui_state.set_status(format!("Add contact failed: {e}")),
                }
            }
            Err(e) => self.ui_state.set_status(format!("{err_prefix}: {e}")),
        }
    }

    fn handle_channel_and_message_event(&mut self, event: AppEvent) {
        match event {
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
            AppEvent::SendMessage {
                conversation_id,
                text,
                recipient_user,
            } => {
                match self
                    .chat_app
                    .send_text_message(conversation_id, text, recipient_user)
                {
                    Ok(_) => self.ui_state.sync_from_app(&self.chat_app, &[]),
                    Err(e) => self.ui_state.set_status(format!("Send failed: {e}")),
                }
            }
            _ => unreachable!(),
        }
    }

    fn handle_call_event(&mut self, event: AppEvent) {
        match event {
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
            AppEvent::OpenScreenSharePicker => {
                if self.chat_app.active_call_light().is_none() {
                    self.ui_state
                        .set_status("Join a voice or video call first to share your screen".to_string());
                    return;
                }
                let default_audio = self.chat_app.media_settings().screen_share_audio_default;
                let app_audio_sources = self.chat_app.enumerate_app_audio_sources();
                match self.chat_app.enumerate_screen_share_sources() {
                    Ok(sources) => {
                        self.ui_state.open_screen_share_picker(
                            sources,
                            app_audio_sources,
                            default_audio,
                            None,
                        );
                    }
                    Err(err) => {
                        let _ = self.chat_app.request_screen_permission();
                        self.ui_state.open_screen_share_picker(
                            Vec::new(),
                            app_audio_sources,
                            default_audio,
                            Some(err.to_string()),
                        );
                    }
                }
            }
            AppEvent::RefreshScreenShareSources => {
                let app_audio_sources = self.chat_app.enumerate_app_audio_sources();
                match self.chat_app.enumerate_screen_share_sources() {
                    Ok(sources) => {
                        self.ui_state
                            .update_screen_share_picker_sources(sources, app_audio_sources, None);
                    }
                    Err(err) => {
                        self.ui_state.update_screen_share_picker_sources(
                            Vec::new(),
                            app_audio_sources,
                            Some(err.to_string()),
                        );
                    }
                }
            }
            AppEvent::StartScreenShare(config) => match self.chat_app.start_screen_share(config) {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state
                        .set_status("Screen sharing started ([s] to stop)".to_string());
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Screen share failed: {e}")),
            },
            AppEvent::StopScreenShare => match self.chat_app.stop_screen_share() {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state.set_status("Stopped screen sharing".to_string());
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Stop screen share failed: {e}")),
            },
            AppEvent::OpenWatchScreenSharePicker => {
                if let Some(single_uid) = self.ui_state.open_watch_screen_share_picker() {
                    self.handle_call_event(AppEvent::WatchScreenShare(single_uid));
                } else if self
                    .chat_app
                    .active_call_light()
                    .is_some_and(|l| {
                        let me = self.chat_app.user_id();
                        !l.snapshot
                            .participants
                            .iter()
                            .any(|p| p.user_id != me && p.screen_sharing)
                    })
                {
                    self.ui_state
                        .set_status("No other call members are currently sharing a screen".to_string());
                }
            }
            AppEvent::WatchScreenShare(uid) => match self.chat_app.watch_screen_share(uid) {
                Ok(_) => {
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    // In the CLI, watching a screen share automatically pops it into the call window.
                    self.handle_call_event(AppEvent::PopOutCall);
                    self.ui_state
                        .set_status("Watching screen share in call window".to_string());
                }
                Err(e) => self
                    .ui_state
                    .set_status(format!("Watch screen share failed: {e}")),
            },
            AppEvent::StopWatchingScreenShare(uid) => {
                match self.chat_app.stop_watching_screen_share(&uid) {
                    Ok(_) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        self.ui_state
                            .set_status("Stopped watching screen share".to_string());
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Stop watching failed: {e}")),
                }
            }
            AppEvent::StopWatchingAllScreenShares => {
                if let Some(light) = self.chat_app.active_call_light() {
                    for uid in light.snapshot.watched_screen_shares {
                        let _ = self.chat_app.stop_watching_screen_share(&uid);
                    }
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    self.ui_state
                        .set_status("Stopped watching screen shares".to_string());
                }
            }
            AppEvent::ToggleScreenAudioMute(uid) => {
                match self.chat_app.toggle_screen_share_audio_mute(&uid) {
                    Ok(muted) => {
                        self.ui_state.sync_from_app(&self.chat_app, &[]);
                        self.ui_state.set_status(if muted {
                            "Muted screen share audio".to_string()
                        } else {
                            "Unmuted screen share audio".to_string()
                        });
                    }
                    Err(e) => self
                        .ui_state
                        .set_status(format!("Screen audio mute toggle failed: {e}")),
                }
            }
            AppEvent::PopOutCall => {
                let Some(light) = self.chat_app.active_call_light() else {
                    self.ui_state
                        .set_status("Join a voice or video call first to pop it out".to_string());
                    return;
                };
                let config = CallWindowConfig::for_call(
                    &light.snapshot,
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
                        CallCommand::OpenScreenSharePicker => AppEvent::OpenScreenSharePicker,
                        CallCommand::StopScreenShare => AppEvent::StopScreenShare,
                        CallCommand::WatchScreenShare(uid) => AppEvent::WatchScreenShare(uid),
                        CallCommand::StopWatchingScreenShare(uid) => {
                            AppEvent::StopWatchingScreenShare(uid)
                        }
                        CallCommand::ToggleScreenAudioMute(uid) => {
                            AppEvent::ToggleScreenAudioMute(uid)
                        }
                        CallCommand::PopOutScreenShare(_) => AppEvent::PopOutCall,
                        CallCommand::ScreenShareWindowClosed(_) => return,
                        CallCommand::DropCall => AppEvent::DropCall,
                        CallCommand::WindowClosed => AppEvent::CallWindowClosed,
                    };
                    let _ = tx.send(ev);
                }));
                match self.call_window.pop_out((), config, data_source, commands) {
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
            _ => unreachable!(),
        }
    }

    fn handle_media_event(&mut self, event: AppEvent) {
        match event {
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
                    self.ui_state
                        .set_status("Stopped camera preview".to_string());
                } else {
                    self.chat_app.start_camera_test();
                    self.ui_state.sync_from_app(&self.chat_app, &[]);
                    let (_, _, label) = self.chat_app.camera_test_status();
                    self.ui_state.set_status(label);
                }
            }
            _ => unreachable!(),
        }
    }

    /// Set running to false to quit the application.
    pub fn quit(&mut self) {
        self.call_window.dock();
        self.running = false;
    }
}
