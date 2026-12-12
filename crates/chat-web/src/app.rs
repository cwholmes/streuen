use std::time::Duration;

use futures_timer::Delay;
use streuen_chat::{ChatApp, ContactTicket, PairingTicket, app};
use streuen_storage::{ContactRecord, ConversationId, MessageBlock, UserId};
use yew::prelude::*;

use crate::chat::Chat;

pub enum AppMsg {
    RegisterAppHandler(app::AppCallback),
    SwarmDispatchEvent(app::ToChat),
    AddContactTicket(ContactTicket),
    RedeemPairingTicket(PairingTicket),
    CreatePairingTicket,
    SendMessage {
        conversation_id: ConversationId,
        text: String,
        recipient_user: Option<UserId>,
    },
    PollSwarm,
    Receive(app::ToApp),
}

pub struct App {
    chat_app: ChatApp,
    last_pairing_ticket: Option<String>,
    status_message: Option<String>,
    revision: u64,
}

impl Component for App {
    type Message = AppMsg;
    type Properties = ();

    fn create(ctx: &Context<Self>) -> Self {
        let chat_app = ChatApp::new("Me".to_string()).unwrap();

        tracing::debug!(
            "user_id = {}, device_peer_id = {}",
            chat_app.user_id(),
            chat_app.device_peer_id().to_base58()
        );

        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                Delay::new(Duration::from_millis(150)).await;
                link.send_message(AppMsg::PollSwarm);
            }
        });

        Self {
            chat_app,
            last_pairing_ticket: None,
            status_message: None,
            revision: 0,
        }
    }

    fn update(&mut self, _ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            AppMsg::RegisterAppHandler(handler) => {
                self.chat_app.register_app_handler(handler);
                false
            }
            AppMsg::SwarmDispatchEvent(event) => {
                self.chat_app.chat_dispatch(event);
                false
            }
            AppMsg::AddContactTicket(ticket) => {
                let name = ticket.display_name.clone();
                match self.chat_app.add_contact_ticket(ticket) {
                    Ok(_) => {
                        self.status_message = Some(format!("Added & dialing contact: {name}"));
                        self.revision += 1;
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
            AppMsg::SendMessage {
                conversation_id,
                text,
                recipient_user,
            } => {
                match self
                    .chat_app
                    .send_text_message(conversation_id, text, recipient_user)
                {
                    Ok(_) => {
                        self.revision += 1;
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Send failed: {e}"));
                    }
                }
                true
            }
            AppMsg::PollSwarm => {
                let events = self.chat_app.drain_events();
                if events.is_empty() {
                    return false;
                }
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
                        app::ToApp::Error(err) => {
                            self.status_message = Some(format!("Error: {err}"));
                        }
                        _ => {}
                    }
                }
                self.revision += 1;
                true
            }
            AppMsg::Receive(msg) => {
                tracing::debug!("Received event in chat app: {msg:?}");
                self.revision += 1;
                true
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let swarm_dispatch = ctx.link().callback(AppMsg::SwarmDispatchEvent);
        let register_app_cb = ctx.link().callback(AppMsg::RegisterAppHandler);
        let add_contact_cb = ctx.link().callback(AppMsg::AddContactTicket);
        let redeem_pairing_cb = ctx.link().callback(AppMsg::RedeemPairingTicket);
        let create_pairing_cb = ctx.link().callback(|_| AppMsg::CreatePairingTicket);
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

        let mut messages_by_conv: Vec<(ConversationId, Vec<MessageBlock>)> = Vec::new();
        let general_id = ConversationId::channel("general");
        messages_by_conv.push((general_id.clone(), self.chat_app.messages_for(&general_id)));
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
                    messages_by_conv={messages_by_conv}
                    swarm_dispatch_cb={swarm_dispatch}
                    register_app_cb={register_app_cb}
                    add_contact_cb={add_contact_cb}
                    redeem_pairing_cb={redeem_pairing_cb}
                    create_pairing_cb={create_pairing_cb}
                    send_message_cb={send_message_cb}
                />
            </>
        }
    }
}
