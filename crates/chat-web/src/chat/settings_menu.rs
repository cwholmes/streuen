use std::str::FromStr;

use libp2p::PeerId;
use streuen_chat::{ContactTicket, PairingTicket};
use streuen_storage::UserId;
use web_sys::HtmlInputElement;
use yew::prelude::*;

pub enum SettingsMenuMsg {
    CopyText(String),
    CreatePairingTicket,
    CloseSettings,
    InputConnectPeer(String),
    ConnectToPeer,
}

#[derive(Properties, PartialEq)]
pub struct SettingsMenuProps {
    pub user_id: UserId,
    pub peer_id: PeerId,
    pub linked_device_count: usize,
    pub contact_ticket: String,
    pub pairing_ticket: Option<String>,
    pub status_message: Option<String>,
    pub on_close: Callback<()>,
    pub bootstrap: Callback<libp2p::Multiaddr>,
    pub connect: Callback<PeerId>,
    pub add_contact: Callback<ContactTicket>,
    pub redeem_pairing: Callback<PairingTicket>,
    pub create_pairing: Callback<()>,
}

pub struct SettingsMenu {
    connect_string: String,
}

impl Component for SettingsMenu {
    type Message = SettingsMenuMsg;
    type Properties = SettingsMenuProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            connect_string: String::new(),
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            SettingsMenuMsg::CopyText(text) => {
                let clipboard = web_sys::window()
                    .expect("global window does not exist")
                    .navigator()
                    .clipboard();
                let promise = clipboard.write_text(&text);
                wasm_bindgen_futures::spawn_local(async move {
                    let result = wasm_bindgen_futures::JsFuture::from(promise).await;
                    match result {
                        Ok(_) => tracing::debug!("Copied to clipboard!"),
                        Err(_) => tracing::debug!("Failed to copy to clipboard!"),
                    }
                });
                false
            }
            SettingsMenuMsg::CreatePairingTicket => {
                ctx.props().create_pairing.emit(());
                false
            }
            SettingsMenuMsg::CloseSettings => {
                ctx.props().on_close.emit(());
                false
            }
            SettingsMenuMsg::InputConnectPeer(peer_string) => {
                self.connect_string = peer_string;
                true
            }
            SettingsMenuMsg::ConnectToPeer => {
                let input = self.connect_string.trim();
                if let Ok(ticket) = ContactTicket::decode(input) {
                    ctx.props().add_contact.emit(ticket);
                } else if let Ok(ticket) = PairingTicket::decode(input) {
                    ctx.props().redeem_pairing.emit(ticket);
                } else if let Ok(addr) = libp2p::Multiaddr::from_str(input) {
                    ctx.props().bootstrap.emit(addr);
                } else if let Ok(peer_id) = libp2p::PeerId::from_str(input) {
                    ctx.props().connect.emit(peer_id);
                }
                self.connect_string.clear();
                true
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let close_settings = ctx.link().callback(|_| SettingsMenuMsg::CloseSettings);
        let peer_id_str = ctx.props().peer_id.to_base58();
        let copy_peer_id = {
            let text = peer_id_str.clone();
            ctx.link().callback(move |_| SettingsMenuMsg::CopyText(text.clone()))
        };
        let copy_contact_ticket = {
            let text = ctx.props().contact_ticket.clone();
            ctx.link().callback(move |_| SettingsMenuMsg::CopyText(text.clone()))
        };
        let create_pairing = ctx
            .link()
            .callback(|_| SettingsMenuMsg::CreatePairingTicket);
        let copy_pairing_ticket = ctx.props().pairing_ticket.clone().map(|t| {
            ctx.link()
                .callback(move |_| SettingsMenuMsg::CopyText(t.clone()))
        });

        let on_connect_input = ctx.link().callback(|e: InputEvent| {
            let input: Option<HtmlInputElement> = e.target_dyn_into();
            SettingsMenuMsg::InputConnectPeer(input.map(|i| i.value()).unwrap_or_default())
        });

        let connect_to_peer_submit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            SettingsMenuMsg::ConnectToPeer
        });

        html! {
            <>
                <div class="streuen-chat-settings-window">
                    <div class="streuen-chat-settings-header" style="position: relative;">
                        <p style="margin: 0;">{ "Identity, Devices & Discovery" }</p>
                        <button onclick={close_settings} style="position: absolute; top: 0.5rem; right: 0.5rem; background: #36393f; color: #fff; border: none; border-radius: 50%; width: 1.5rem; height: 1.5rem; font-size: 1rem; font-weight: bold; cursor: pointer; display: flex; align-items: center; justify-content: center; transition: background 0.15s;">
                            { "✕" }
                        </button>
                    </div>
                    <div class="streuen-settings-row" style="position: relative">
                        <p>{ "Root UserId: " }</p>
                        <p>{ ctx.props().user_id.to_string() }</p>
                    </div>
                    <div class="streuen-settings-row" style="position: relative">
                        <p>{ "Device PeerId: " }</p>
                        <p>{ peer_id_str }</p>
                        <button class="streuen-settings-bubble" onclick={copy_peer_id}>{ "Copy" }</button>
                    </div>
                    <div class="streuen-settings-row" style="position: relative">
                        <p>{ format!("Linked Devices: {}", ctx.props().linked_device_count) }</p>
                        <button class="streuen-settings-bubble" onclick={copy_contact_ticket}>{ "Copy Contact Ticket" }</button>
                        <button class="streuen-settings-bubble" onclick={create_pairing}>{ "Generate Pairing Ticket" }</button>
                        {
                            if let Some(copy_cb) = copy_pairing_ticket {
                                html! { <button class="streuen-settings-bubble" onclick={copy_cb}>{ "Copy Pairing Ticket" }</button> }
                            } else {
                                html! {}
                            }
                        }
                    </div>
                    <div class="streuen-settings-row" style="position: relative">
                        <form class="streuen-chat-add-user-form" onsubmit={connect_to_peer_submit}>
                            <p>{ "Connect / Pair:" }</p>
                            <input
                                type="text"
                                value={self.connect_string.clone()}
                                oninput={on_connect_input}
                                placeholder="Contact ticket, pairing ticket, multiaddr, or peer id..."
                            />
                            <button class="streuen-settings-bubble" type="submit">{ "Connect" }</button>
                        </form>
                    </div>
                    {
                        if let Some(status) = &ctx.props().status_message {
                            html! { <div class="streuen-settings-row"><p>{ status }</p></div> }
                        } else {
                            html! {}
                        }
                    }
                </div>
            </>
        }
    }
}
