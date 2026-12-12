mod messages;
mod navigation;
mod settings_menu;
mod users_panel;
mod window;

use streuen_chat::{ContactTicket, PairingTicket, app};
use streuen_storage::{ContactRecord, ConversationId, MessageBlock, UserId};
use yew::prelude::*;

use crate::chat::messages::Message;
use crate::chat::navigation::Navigation;
use crate::chat::settings_menu::SettingsMenu;
use crate::chat::users_panel::UsersPanel;
use crate::chat::window::ChatWindow;

pub enum ChatMsg {
    SelectUser(String),
    Bootstrap(libp2p::Multiaddr),
    Connect(libp2p::PeerId),
    AddUser(String),
    RemoveUser(String),
    ToggleSettings,
    Receive(app::ToApp),
}

#[derive(Properties, PartialEq)]
pub struct ChatProps {
    pub user_id: UserId,
    pub peer_id: libp2p::PeerId,
    pub linked_device_count: usize,
    pub contact_ticket: String,
    pub pairing_ticket: Option<String>,
    pub status_message: Option<String>,
    pub contacts: Vec<ContactRecord>,
    pub messages_by_conv: Vec<(ConversationId, Vec<MessageBlock>)>,
    pub swarm_dispatch_cb: Callback<app::ToChat>,
    pub register_app_cb: Callback<app::AppCallback>,
    pub add_contact_cb: Callback<ContactTicket>,
    pub redeem_pairing_cb: Callback<PairingTicket>,
    pub create_pairing_cb: Callback<()>,
    pub send_message_cb: Callback<(ConversationId, String, Option<UserId>)>,
}

pub struct Chat {
    extra_users: Vec<String>,
    selected_user: String,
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
        Self {
            extra_users: vec!["#general".to_string()],
            selected_user: "#general".to_string(),
            settings_open: false,
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            ChatMsg::SelectUser(user) => {
                self.selected_user = user;
                self.settings_open = false;
                true
            }
            ChatMsg::AddUser(user) => {
                if !self.extra_users.contains(&user) {
                    self.extra_users.push(user.clone());
                }
                self.selected_user = user;
                true
            }
            ChatMsg::RemoveUser(user) => {
                if let Some(pos) = self.extra_users.iter().position(|u| u == &user) {
                    self.extra_users.remove(pos);
                    if self.selected_user == user {
                        self.selected_user = self
                            .extra_users
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "#general".to_string());
                    }
                    true
                } else {
                    false
                }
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
        let on_select_user = ctx.link().callback(ChatMsg::SelectUser);
        let on_add_user = ctx.link().callback(ChatMsg::AddUser);
        let on_remove_user = ctx.link().callback(ChatMsg::RemoveUser);
        let on_toggle_settings = ctx.link().callback(|_| ChatMsg::ToggleSettings);
        let on_bootstrap = ctx.link().callback(ChatMsg::Bootstrap);
        let on_connect = ctx.link().callback(ChatMsg::Connect);

        let mut users = self.extra_users.clone();
        for c in &ctx.props().contacts {
            if !users.contains(&c.nickname) {
                users.push(c.nickname.clone());
            }
        }

        let matched_contact = ctx
            .props()
            .contacts
            .iter()
            .find(|c| c.nickname == self.selected_user);

        let (conv_id, recipient_user) = if let Some(contact) = matched_contact {
            (
                ConversationId::direct(&ctx.props().user_id, &contact.user_id),
                Some(contact.user_id.clone()),
            )
        } else {
            let chan = self.selected_user.trim_start_matches('#');
            (ConversationId::channel(chan), None)
        };

        let local_uid = ctx.props().user_id.clone();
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
                    recipient: self.selected_user.clone(),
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

        html! {
            <>
                <div style="display: flex; flex-direction: column; height: 100vh; min-height: 0;">
                    <Navigation on_toggle_settings={on_toggle_settings.clone()} />
                    <div style="display: flex; flex: 1; min-height: 0;">
                        <div style="width: 220px; min-width: 220px; border-right: 1px solid #23272a;">
                            <UsersPanel
                                users={users}
                                selected_user={self.selected_user.clone()}
                                on_select_user={on_select_user}
                                on_add_user={on_add_user}
                                on_remove_user={on_remove_user}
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
                                            on_close={on_toggle_settings}
                                            bootstrap={on_bootstrap}
                                            connect={on_connect}
                                            add_contact={ctx.props().add_contact_cb.clone()}
                                            redeem_pairing={ctx.props().redeem_pairing_cb.clone()}
                                            create_pairing={ctx.props().create_pairing_cb.clone()}
                                        />
                                    }
                                } else {
                                    html! {
                                        <ChatWindow
                                            selected_user={self.selected_user.clone()}
                                            messages={rendered_messages}
                                            on_send={on_send}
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
