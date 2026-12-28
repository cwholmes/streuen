use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use futures_timer::Delay;
use streuen_call_ui::{
    CallCommand, CallCommandSink, CallDataSource, CallWindowConfig, CallWindowController,
    CallWindowTheme, FnCommandSink, PopOutOutcome,
    yew::{YewCallWindow, YewCallWindowBackend},
};
use streuen_chat::{
    ActiveCallSnapshot, ChatApp, ContactTicket, DeviceInventory, PairingTicket, app,
    media::{
        generate_test_pattern_frame,
        web::{enumerate_browser_devices, play_mulaw_audio_frame},
    },
};
use streuen_storage::{
    ChannelInfo, ChannelKind, ContactRecord, ConversationId, MediaSettings, MessageBlock, UserId,
};
use web_sys::AudioContext;
use yew::prelude::*;

use crate::chat::{CallCallbacks, Chat};

pub enum AppMsg {
    SwarmDispatchEvent(app::ToChat),
    AddContactTicket(ContactTicket),
    RedeemPairingTicket(PairingTicket),
    CreatePairingTicket,
    CreateChannel {
        name: String,
        kind: ChannelKind,
    },
    LeaveChannel(ConversationId),
    InviteUserToChannel {
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
    },
    JoinCall(ConversationId),
    DropCall,
    ToggleMute,
    ToggleDeafen,
    ToggleVideo,
    PopOutCall,
    DockCallWindow,
    CallWindowClosed,
    UpdateMediaSettings(MediaSettings),
    RefreshMediaDevices,
    DevicesEnumerated(DeviceInventory),
    SendMessage {
        conversation_id: ConversationId,
        text: String,
        recipient_user: Option<UserId>,
    },
    PollSwarm,
}

pub struct App {
    chat_app: ChatApp,
    call_window: CallWindowController<YewCallWindowBackend>,
    last_pairing_ticket: Option<String>,
    status_message: Option<String>,
    device_inventory: DeviceInventory,
    audio_ctx: Option<AudioContext>,
    video_tick: u64,
    alive: Arc<AtomicBool>,
}

impl Component for App {
    type Message = AppMsg;
    type Properties = ();

    fn create(ctx: &Context<Self>) -> Self {
        let mut chat_app = ChatApp::new("Me".to_string()).unwrap();
        let _ = chat_app.create_channel("general".to_string());
        let device_inventory = chat_app.enumerate_media_devices();

        tracing::debug!(
            "user_id = {}, device_peer_id = {}",
            chat_app.user_id(),
            chat_app.device_peer_id().to_base58()
        );

        let alive = Arc::new(AtomicBool::new(true));
        let poll_alive = Arc::clone(&alive);
        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let inv = enumerate_browser_devices().await;
            if !poll_alive.load(Ordering::Relaxed) {
                return;
            }
            link.send_message(AppMsg::DevicesEnumerated(inv));
            while poll_alive.load(Ordering::Relaxed) {
                Delay::new(Duration::from_millis(150)).await;
                if !poll_alive.load(Ordering::Relaxed) {
                    break;
                }
                link.send_message(AppMsg::PollSwarm);
            }
        });

        Self {
            chat_app,
            call_window: CallWindowController::new(YewCallWindowBackend::new()),
            last_pairing_ticket: None,
            status_message: None,
            device_inventory,
            audio_ctx: None,
            video_tick: 0,
            alive,
        }
    }

    fn destroy(&mut self, _ctx: &Context<Self>) {
        self.alive.store(false, Ordering::Relaxed);
        self.call_window.dock();
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            AppMsg::SwarmDispatchEvent(event) => {
                self.chat_app.chat_dispatch(event);
                false
            }
            AppMsg::AddContactTicket(ticket) => {
                let name = ticket.display_name.clone();
                match self.chat_app.add_contact_ticket(ticket) {
                    Ok(_) => {
                        self.status_message = Some(format!("Added & dialing contact: {name}"));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Contact error: {e}"));
                    }
                }
                true
            }
            AppMsg::RedeemPairingTicket(ticket) => {
                self.chat_app.pair_with_ticket(ticket);
                self.status_message = Some("Redeeming pairing ticket...".to_string());
                true
            }
            AppMsg::CreatePairingTicket => {
                match self
                    .chat_app
                    .create_pairing_ticket()
                    .and_then(|t| t.encode())
                {
                    Ok(encoded) => {
                        self.last_pairing_ticket = Some(encoded);
                        self.status_message =
                            Some("Generated pairing ticket (valid 5 min)".to_string());
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Pairing ticket error: {e}"));
                    }
                }
                true
            }
            AppMsg::CreateChannel { name, kind } => {
                match self.chat_app.create_channel_with_kind(name.clone(), kind) {
                    Ok(_) => {
                        self.status_message = Some(format!(
                            "Created {} channel {}{}",
                            kind.label().to_lowercase(),
                            kind.icon(),
                            name.trim()
                        ));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Create channel error: {e}"));
                    }
                }
                true
            }
            AppMsg::LeaveChannel(conv_id) => {
                match self.chat_app.leave_channel(conv_id) {
                    Ok(_) => self.status_message = Some("Left channel".to_string()),
                    Err(e) => self.status_message = Some(format!("Leave channel error: {e}")),
                }
                true
            }
            AppMsg::InviteUserToChannel {
                conversation_id,
                channel_name,
                invitee_user_id,
            } => {
                match self.chat_app.invite_user_to_channel(
                    conversation_id,
                    channel_name.clone(),
                    invitee_user_id.clone(),
                ) {
                    Ok(_) => {
                        self.status_message = Some(format!(
                            "Invited {} to {channel_name}",
                            invitee_user_id.short()
                        ));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Invite failed: {e}"));
                    }
                }
                true
            }
            AppMsg::JoinCall(conv_id) => {
                match self.chat_app.join_call(conv_id) {
                    Ok(snap) => {
                        self.status_message = Some(format!(
                            "Joined {} call: {}",
                            snap.channel_kind.label().to_lowercase(),
                            snap.channel_name
                        ));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Join call failed: {e}"));
                    }
                }
                true
            }
            AppMsg::DropCall => {
                let _ = self.chat_app.drop_call();
                self.call_window.dock();
                self.status_message = Some("Dropped from call".to_string());
                true
            }
            AppMsg::ToggleMute => {
                if let Ok(muted) = self.chat_app.toggle_mute() {
                    self.status_message = Some(if muted {
                        "Microphone muted".to_string()
                    } else {
                        "Microphone unmuted".to_string()
                    });
                }
                true
            }
            AppMsg::ToggleDeafen => {
                if let Ok(deafened) = self.chat_app.toggle_deafen() {
                    self.status_message = Some(if deafened {
                        "Audio output deafened".to_string()
                    } else {
                        "Audio output enabled".to_string()
                    });
                }
                true
            }
            AppMsg::ToggleVideo => {
                if let Ok(enabled) = self.chat_app.toggle_video() {
                    self.status_message = Some(if enabled {
                        "Camera enabled".to_string()
                    } else {
                        "Camera disabled".to_string()
                    });
                }
                true
            }
            AppMsg::PopOutCall => {
                let Some(light) = self.chat_app.active_call_light() else {
                    self.status_message =
                        Some("Join a voice or video call first to pop it out".to_string());
                    return true;
                };
                if self.call_window.is_open() {
                    self.status_message = Some("Call window is already open".to_string());
                    return true;
                }
                let config = CallWindowConfig::for_call(
                    &light.snapshot,
                    CallWindowTheme::dark_default(),
                    "Dock to App",
                );
                let data_source: Arc<dyn CallDataSource> =
                    Arc::new(self.chat_app.call_read_handle());
                let (cmd_tx, mut cmd_rx) = futures_channel::mpsc::unbounded::<CallCommand>();
                let link = ctx.link().clone();
                wasm_bindgen_futures::spawn_local(async move {
                    use futures::StreamExt;
                    while let Some(cmd) = cmd_rx.next().await {
                        let msg = match cmd {
                            CallCommand::ToggleMute => AppMsg::ToggleMute,
                            CallCommand::ToggleDeafen => AppMsg::ToggleDeafen,
                            CallCommand::ToggleVideo => AppMsg::ToggleVideo,
                            CallCommand::DropCall => AppMsg::DropCall,
                            CallCommand::WindowClosed => AppMsg::CallWindowClosed,
                            CallCommand::OpenScreenSharePicker
                            | CallCommand::StopScreenShare
                            | CallCommand::WatchScreenShare(_)
                            | CallCommand::StopWatchingScreenShare(_)
                            | CallCommand::ToggleScreenAudioMute(_)
                            | CallCommand::PopOutScreenShare(_)
                            | CallCommand::ScreenShareWindowClosed(_) => continue,
                        };
                        link.send_message(msg);
                    }
                });
                let commands: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
                    let _ = cmd_tx.unbounded_send(cmd);
                }));
                match self.call_window.pop_out((), config, data_source, commands) {
                    Ok(PopOutOutcome::Opened) => {
                        self.status_message = Some("Popped out call into call window".to_string());
                    }
                    Ok(PopOutOutcome::FocusedExisting) => {
                        self.status_message = Some("Call window is already open".to_string());
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Pop out failed: {e}"));
                    }
                }
                true
            }
            AppMsg::DockCallWindow => {
                if self.call_window.dock() {
                    self.status_message = Some("Docked call back into main view".to_string());
                    true
                } else {
                    false
                }
            }
            AppMsg::CallWindowClosed => {
                let has_call = self.chat_app.active_call_light().is_some();
                self.call_window.sync_has_active_call(has_call);
                if has_call {
                    self.status_message = Some("Call docked back into main view".to_string());
                }
                true
            }
            AppMsg::UpdateMediaSettings(settings) => {
                match self.chat_app.update_media_settings(settings) {
                    Ok(_) => self.status_message = Some("Saved audio/video settings".to_string()),
                    Err(e) => self.status_message = Some(format!("Media settings error: {e}")),
                }
                true
            }
            AppMsg::RefreshMediaDevices => {
                let link = ctx.link().clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let inv = enumerate_browser_devices().await;
                    link.send_message(AppMsg::DevicesEnumerated(inv));
                });
                false
            }
            AppMsg::DevicesEnumerated(inv) => {
                if !inv.audio_inputs.is_empty()
                    || !inv.audio_outputs.is_empty()
                    || !inv.video_inputs.is_empty()
                {
                    self.device_inventory = inv;
                    true
                } else {
                    false
                }
            }
            AppMsg::SendMessage {
                conversation_id,
                text,
                recipient_user,
            } => {
                if let Err(e) = self
                    .chat_app
                    .send_text_message(conversation_id, text, recipient_user)
                {
                    self.status_message = Some(format!("Send failed: {e}"));
                }
                true
            }
            AppMsg::PollSwarm => {
                let mut changed = false;
                let active_light = self.chat_app.active_call_light();
                let has_call = active_light.is_some();
                if self.call_window.sync_has_active_call(has_call) {
                    changed = true;
                }

                let mut deafened = false;
                if let Some(light) = active_light {
                    let call = light.snapshot;
                    deafened = call.local_deafened;
                    if call.channel_kind.supports_video() && call.local_video_enabled {
                        let settings = self.chat_app.media_settings();
                        let (pw, ph) = settings.video_resolution.preview_dimensions();
                        let frame = generate_test_pattern_frame(
                            pw,
                            ph,
                            self.video_tick,
                            call.local_audio_level,
                            settings.video_mirror,
                        );
                        self.video_tick = self.video_tick.wrapping_add(1);
                        self.chat_app.push_external_video_frame(frame);
                        changed = true;
                    }
                }

                let events = self.chat_app.drain_events();
                if events.is_empty() && !changed {
                    return false;
                }
                let output_volume = self.chat_app.media_settings().output_volume;

                for ev in &events {
                    match ev {
                        app::ToApp::DevicePaired {
                            user_id,
                            device_peer_id,
                        } => {
                            self.status_message = Some(format!(
                                "Paired device {} under {}",
                                device_peer_id.to_base58(),
                                user_id.short()
                            ));
                        }
                        app::ToApp::IdentitySynced {
                            user_id,
                            device_count,
                        } => {
                            self.status_message = Some(format!(
                                "Synced {} ({device_count} devices)",
                                user_id.short()
                            ));
                        }
                        app::ToApp::ChannelInvited {
                            channel_name,
                            channel_kind,
                            inviter_user_id,
                            ..
                        } => {
                            self.status_message = Some(format!(
                                "Joined {}{channel_name} ({}) from {}",
                                channel_kind.icon(),
                                channel_kind.label(),
                                inviter_user_id.short()
                            ));
                        }
                        app::ToApp::AudioFrameReceived {
                            sample_rate_hz,
                            mulaw_bytes,
                            ..
                        } => {
                            play_mulaw_audio_frame(
                                &mut self.audio_ctx,
                                mulaw_bytes,
                                *sample_rate_hz,
                                output_volume,
                                deafened,
                            );
                        }
                        app::ToApp::Error(err) => {
                            self.status_message = Some(format!("Error: {err}"));
                        }
                        _ => {}
                    }
                }
                true
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let swarm_dispatch = ctx.link().callback(AppMsg::SwarmDispatchEvent);
        let add_contact_cb = ctx.link().callback(AppMsg::AddContactTicket);
        let redeem_pairing_cb = ctx.link().callback(AppMsg::RedeemPairingTicket);
        let create_pairing_cb = ctx.link().callback(|_| AppMsg::CreatePairingTicket);
        let create_channel_cb = ctx
            .link()
            .callback(|(name, kind)| AppMsg::CreateChannel { name, kind });
        let leave_channel_cb = ctx.link().callback(AppMsg::LeaveChannel);
        let invite_to_channel_cb = ctx.link().callback(
            |(conversation_id, channel_name, invitee_user_id)| AppMsg::InviteUserToChannel {
                conversation_id,
                channel_name,
                invitee_user_id,
            },
        );
        let call_callbacks = CallCallbacks {
            join: ctx.link().callback(AppMsg::JoinCall),
            drop: ctx.link().callback(|_| AppMsg::DropCall),
            toggle_mute: ctx.link().callback(|_| AppMsg::ToggleMute),
            toggle_deafen: ctx.link().callback(|_| AppMsg::ToggleDeafen),
            toggle_video: ctx.link().callback(|_| AppMsg::ToggleVideo),
            pop_out: ctx.link().callback(|_| AppMsg::PopOutCall),
            dock: ctx.link().callback(|_| AppMsg::DockCallWindow),
        };
        let call_popped_out = self.call_window.is_open();
        let call_window_slot = self.call_window.backend().slot();
        let update_media_settings_cb = ctx.link().callback(AppMsg::UpdateMediaSettings);
        let refresh_devices_cb = ctx.link().callback(|_| AppMsg::RefreshMediaDevices);
        let send_message_cb = ctx
            .link()
            .callback(|(conversation_id, text, recipient_user)| AppMsg::SendMessage {
                conversation_id,
                text,
                recipient_user,
            });

        let user_id = self.chat_app.user_id();
        let peer_id = self.chat_app.device_peer_id();
        let linked_device_count = self.chat_app.identity_chain().active_devices().len();
        let contact_ticket = self
            .chat_app
            .create_contact_ticket()
            .and_then(|t| t.encode())
            .unwrap_or_default();
        let contacts: Vec<ContactRecord> = self.chat_app.contacts();
        let mut channels: Vec<ChannelInfo> = self.chat_app.channels_with_info();
        channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let call_counts: BTreeMap<ConversationId, usize> = self.chat_app.all_call_counts();
        let active_call: Option<ActiveCallSnapshot> = if call_popped_out {
            // Avoid cloning RGB frames when the popped-out call window owns video rendering.
            self.chat_app.active_call_light().map(|l| l.snapshot)
        } else {
            self.chat_app.active_call()
        };
        let media_settings = self.chat_app.media_settings();

        let mut messages_by_conv: Vec<(ConversationId, Vec<MessageBlock>)> = Vec::new();
        for ch in &channels {
            messages_by_conv.push((
                ch.conversation_id.clone(),
                self.chat_app.messages_for(&ch.conversation_id),
            ));
        }
        for c in &contacts {
            let dm_id = ConversationId::direct(&user_id, &c.user_id);
            messages_by_conv.push((dm_id.clone(), self.chat_app.messages_for(&dm_id)));
        }

        html! {
            <>
                <Chat
                    user_id={user_id}
                    peer_id={peer_id}
                    linked_device_count={linked_device_count}
                    contact_ticket={contact_ticket}
                    pairing_ticket={self.last_pairing_ticket.clone()}
                    status_message={self.status_message.clone()}
                    contacts={contacts}
                    channels={channels}
                    call_counts={call_counts}
                    active_call={active_call}
                    media_settings={media_settings}
                    device_inventory={self.device_inventory.clone()}
                    messages_by_conv={messages_by_conv}
                    swarm_dispatch_cb={swarm_dispatch}
                    add_contact_cb={add_contact_cb}
                    redeem_pairing_cb={redeem_pairing_cb}
                    create_pairing_cb={create_pairing_cb}
                    create_channel_cb={create_channel_cb}
                    leave_channel_cb={leave_channel_cb}
                    invite_to_channel_cb={invite_to_channel_cb}
                    call_callbacks={call_callbacks}
                    call_popped_out={call_popped_out}
                    update_media_settings_cb={update_media_settings_cb}
                    refresh_devices_cb={refresh_devices_cb}
                    send_message_cb={send_message_cb}
                />
                <YewCallWindow slot={call_window_slot} />
            </>
        }
    }
}
