mod messages;
mod navigation;
mod settings_menu;
mod users_panel;
pub mod web_media;
mod window;

use std::collections::BTreeMap;

use streuen_chat::{
    ActiveCallSnapshot, ContactTicket, DeviceInventory, NetworkAddr, PairingTicket, app,
};
use streuen_storage::{
    ChannelInfo, ChannelKind, ContactRecord, ConversationId, MediaSettings, MessageBlock, PeerId,
    UserId,
};
use yew::prelude::*;

use crate::chat::messages::Message;
use crate::chat::navigation::Navigation;
use crate::chat::settings_menu::SettingsMenu;
use crate::chat::users_panel::UsersPanel;
use crate::chat::window::ChatWindow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectedTarget {
    Channel(ConversationId),
    DirectMessage(UserId),
}

pub enum ChatMsg {
    SelectTarget(SelectedTarget),
    Bootstrap(NetworkAddr),
    Connect(PeerId),
    ToggleSettings,
    Receive(app::ToApp),
}

#[derive(Properties, PartialEq)]
pub struct ChatProps {
    pub user_id: UserId,
    pub peer_id: PeerId,
    pub linked_device_count: usize,
    pub contact_ticket: String,
    pub pairing_ticket: Option<String>,
    pub status_message: Option<String>,
    pub contacts: Vec<ContactRecord>,
    pub channels: Vec<ChannelInfo>,
    pub call_counts: BTreeMap<ConversationId, usize>,
    pub active_call: Option<ActiveCallSnapshot>,
    pub media_settings: MediaSettings,
    pub device_inventory: DeviceInventory,
    pub messages_by_conv: Vec<(ConversationId, Vec<MessageBlock>)>,
    pub swarm_dispatch_cb: Callback<app::ToChat>,
    pub register_app_cb: Callback<app::AppCallback>,
    pub add_contact_cb: Callback<ContactTicket>,
    pub redeem_pairing_cb: Callback<PairingTicket>,
    pub create_pairing_cb: Callback<()>,
    pub create_channel_cb: Callback<(String, ChannelKind)>,
    pub leave_channel_cb: Callback<ConversationId>,
    pub invite_to_channel_cb: Callback<(ConversationId, String, UserId)>,
    pub join_call_cb: Callback<ConversationId>,
    pub drop_call_cb: Callback<()>,
    pub toggle_mute_cb: Callback<()>,
    pub toggle_deafen_cb: Callback<()>,
    pub toggle_video_cb: Callback<()>,
    pub pop_out_call_cb: Callback<()>,
    pub dock_call_cb: Callback<()>,
    pub call_popped_out: bool,
    pub update_media_settings_cb: Callback<MediaSettings>,
    pub refresh_devices_cb: Callback<()>,
    pub send_message_cb: Callback<(ConversationId, String, Option<UserId>)>,
}

pub struct Chat {
    selected: SelectedTarget,
    settings_open: bool,
}

impl Component for Chat {
    type Message = ChatMsg;
    type Properties = ChatProps;

    fn create(ctx: &Context<Self>) -> Self {
        let receive_app_event_cb = ctx.link().callback(ChatMsg::Receive);
        ctx.props()
            .register_app_cb
            .emit(app::AppCallback::from(move |event| {
                receive_app_event_cb.emit(event)
            }));
        let initial = ctx
            .props()
            .channels
            .first()
            .map(|c| SelectedTarget::Channel(c.conversation_id.clone()))
            .unwrap_or_else(|| SelectedTarget::Channel(ConversationId::channel("general")));
        Self {
            selected: initial,
            settings_open: false,
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            ChatMsg::SelectTarget(target) => {
                self.selected = target;
                self.settings_open = false;
                true
            }
            ChatMsg::ToggleSettings => {
                self.settings_open = !self.settings_open;
                true
            }
            ChatMsg::Bootstrap(addr) => {
                ctx.props()
                    .swarm_dispatch_cb
                    .emit(app::ToChat::DialAddr(addr));
                false
            }
            ChatMsg::Connect(peer_id) => {
                ctx.props()
                    .swarm_dispatch_cb
                    .emit(app::ToChat::Connect(peer_id));
                false
            }
            ChatMsg::Receive(msg) => {
                tracing::debug!("Received event in chat UI: {msg:?}");
                false
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let on_select = ctx.link().callback(ChatMsg::SelectTarget);
        let on_toggle_settings = ctx.link().callback(|_| ChatMsg::ToggleSettings);
        let on_bootstrap = ctx.link().callback(ChatMsg::Bootstrap);
        let on_connect = ctx.link().callback(ChatMsg::Connect);

        let local_uid = ctx.props().user_id.clone();

        let (selected_label, selected_channel, conv_id, recipient_user) = match &self.selected {
            SelectedTarget::DirectMessage(uid) => {
                let nick = ctx
                    .props()
                    .contacts
                    .iter()
                    .find(|c| &c.user_id == uid)
                    .map(|c| format!("@{}", c.nickname))
                    .unwrap_or_else(|| uid.short());
                (
                    nick,
                    None,
                    ConversationId::direct(&local_uid, uid),
                    Some(uid.clone()),
                )
            }
            SelectedTarget::Channel(cid) => {
                let ch = ctx
                    .props()
                    .channels
                    .iter()
                    .find(|c| &c.conversation_id == cid)
                    .cloned()
                    .or_else(|| ctx.props().channels.first().cloned());
                match ch {
                    Some(info) => (
                        format!("{}{}", info.kind.icon(), info.name),
                        Some(info.clone()),
                        info.conversation_id,
                        None,
                    ),
                    None => (
                        "#general".to_string(),
                        None,
                        ConversationId::channel("general"),
                        None,
                    ),
                }
            }
        };

        let blocks = ctx
            .props()
            .messages_by_conv
            .iter()
            .find(|(id, _)| id == &conv_id)
            .map(|(_, b)| b.clone())
            .unwrap_or_default();

        let rendered_messages: Vec<Message> = blocks
            .iter()
            .filter_map(|b| {
                let text = b.text_body()?.to_string();
                let sender = if b.author_user_id == local_uid {
                    "me".to_string()
                } else {
                    ctx.props()
                        .contacts
                        .iter()
                        .find(|c| c.user_id == b.author_user_id)
                        .map(|c| c.nickname.clone())
                        .unwrap_or_else(|| b.author_user_id.short())
                };
                Some(Message {
                    text,
                    sender,
                    recipient: selected_label.clone(),
                })
            })
            .collect();

        let send_message_cb = ctx.props().send_message_cb.clone();
        let on_send = {
            let conv_id = conv_id.clone();
            let recipient_user = recipient_user.clone();
            Callback::from(move |text: String| {
                send_message_cb.emit((conv_id.clone(), text, recipient_user.clone()));
            })
        };

        let global_mute = {
            let cb = ctx.props().toggle_mute_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let global_deafen = {
            let cb = ctx.props().toggle_deafen_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let global_video = {
            let cb = ctx.props().toggle_video_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let global_popout = {
            let cb = ctx.props().pop_out_call_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let global_dock = {
            let cb = ctx.props().dock_call_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let global_drop = {
            let cb = ctx.props().drop_call_cb.clone();
            Callback::from(move |_| cb.emit(()))
        };

        html! {
            <>
                <div style="display: flex; flex-direction: column; height: 100vh; min-height: 0;">
                    <Navigation on_toggle_settings={on_toggle_settings.clone()} />
                    {
                        if let Some(call) = &ctx.props().active_call {
                            html! {
                                <div class="streuen-global-call-banner">
                                    <div class="streuen-global-call-info">
                                        <span class="streuen-live-pill">{ "● LIVE CALL" }</span>
                                        <strong>{ format!("{}{} ({} in call) · 🔒 PQ-E2EE", call.channel_kind.icon(), call.channel_name, call.participants.len()) }</strong>
                                    </div>
                                    <div class="streuen-call-controls">
                                        <button type="button" class={classes!("streuen-call-btn", if call.local_muted { Some("warn") } else { None })} onclick={global_mute}>
                                            { if call.local_muted { "🔇 Unmute" } else { "🎙 Mute" } }
                                        </button>
                                        <button type="button" class={classes!("streuen-call-btn", if call.local_deafened { Some("warn") } else { None })} onclick={global_deafen}>
                                            { if call.local_deafened { "🔕 Undeafen" } else { "🔊 Deafen" } }
                                        </button>
                                        {
                                            if call.channel_kind.supports_video() {
                                                html! {
                                                    <button type="button" class={classes!("streuen-call-btn", if call.local_video_enabled { Some("primary") } else { Some("danger") })} onclick={global_video}>
                                                        { if call.local_video_enabled { "📹 Cam On" } else { "📹 Cam Off" } }
                                                    </button>
                                                }
                                            } else {
                                                html! {}
                                            }
                                        }
                                        {
                                            if ctx.props().call_popped_out {
                                                html! {
                                                    <button type="button" class="streuen-call-btn" onclick={global_dock}>
                                                        { "↙ Dock" }
                                                    </button>
                                                }
                                            } else {
                                                html! {
                                                    <button type="button" class="streuen-call-btn primary" onclick={global_popout}>
                                                        { "↗ Pop Out" }
                                                    </button>
                                                }
                                            }
                                        }
                                        <button type="button" class="streuen-call-btn danger" onclick={global_drop}>
                                            { "✕ Drop Call" }
                                        </button>
                                    </div>
                                </div>
                            }
                        } else {
                            html! {}
                        }
                    }
                    <div style="display: flex; flex: 1; min-height: 0;">
                        <div style="width: 260px; min-width: 240px; border-right: 1px solid #23272a;">
                            <UsersPanel
                                channels={ctx.props().channels.clone()}
                                contacts={ctx.props().contacts.clone()}
                                call_counts={ctx.props().call_counts.clone()}
                                active_call={ctx.props().active_call.clone()}
                                selected={self.selected.clone()}
                                on_select={on_select}
                                on_create_channel={ctx.props().create_channel_cb.clone()}
                                on_leave_channel={ctx.props().leave_channel_cb.clone()}
                            />
                        </div>
                        <div style="flex: 1; display: flex; justify-content: center; align-items: stretch; min-width: 0;">
                            {
                                if self.settings_open {
                                    html! {
                                        <SettingsMenu
                                            user_id={ctx.props().user_id.clone()}
                                            peer_id={ctx.props().peer_id}
                                            linked_device_count={ctx.props().linked_device_count}
                                            contact_ticket={ctx.props().contact_ticket.clone()}
                                            pairing_ticket={ctx.props().pairing_ticket.clone()}
                                            status_message={ctx.props().status_message.clone()}
                                            media_settings={ctx.props().media_settings.clone()}
                                            device_inventory={ctx.props().device_inventory.clone()}
                                            on_close={on_toggle_settings}
                                            bootstrap={on_bootstrap}
                                            connect={on_connect}
                                            add_contact={ctx.props().add_contact_cb.clone()}
                                            redeem_pairing={ctx.props().redeem_pairing_cb.clone()}
                                            create_pairing={ctx.props().create_pairing_cb.clone()}
                                            update_media_settings={ctx.props().update_media_settings_cb.clone()}
                                            refresh_devices={ctx.props().refresh_devices_cb.clone()}
                                        />
                                    }
                                } else {
                                    html! {
                                        <ChatWindow
                                            selected_label={selected_label}
                                            selected_channel={selected_channel}
                                            contacts={ctx.props().contacts.clone()}
                                            active_call={ctx.props().active_call.clone()}
                                            messages={rendered_messages}
                                            on_send={on_send}
                                            on_invite_user={ctx.props().invite_to_channel_cb.clone()}
                                            on_join_call={ctx.props().join_call_cb.clone()}
                                            on_drop_call={ctx.props().drop_call_cb.clone()}
                                            on_toggle_mute={ctx.props().toggle_mute_cb.clone()}
                                            on_toggle_deafen={ctx.props().toggle_deafen_cb.clone()}
                                            on_toggle_video={ctx.props().toggle_video_cb.clone()}
                                            on_pop_out_call={ctx.props().pop_out_call_cb.clone()}
                                            on_dock_call={ctx.props().dock_call_cb.clone()}
                                            call_popped_out={ctx.props().call_popped_out}
                                        />
                                    }
                                }
                            }
                        </div>
                    </div>
                </div>
            </>
        }
    }
}
