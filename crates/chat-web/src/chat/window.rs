use web_sys::HtmlInputElement;
use yew::prelude::*;

use crate::chat::messages::{ChatMessages, Message};

pub enum ChatWindowMsg {
    UpdateInput(String),
    SendMessage,
}

#[derive(Properties, PartialEq)]
pub struct ChatWindowProps {
    pub selected_user: String,
    pub messages: Vec<Message>,
    pub on_send: Callback<String>,
}

pub struct ChatWindow {
    input_value: String,
}

impl Component for ChatWindow {
    type Message = ChatWindowMsg;
    type Properties = ChatWindowProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            input_value: String::new(),
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            ChatWindowMsg::UpdateInput(val) => {
                self.input_value = val;
                true
            }
            ChatWindowMsg::SendMessage => {
                let text = self.input_value.trim().to_string();
                if !text.is_empty() {
                    ctx.props().on_send.emit(text);
                    self.input_value.clear();
                    true
                } else {
                    false
                }
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let oninput = ctx.link().callback(|e: InputEvent| {
            let input: Option<HtmlInputElement> = e.target_dyn_into();
            ChatWindowMsg::UpdateInput(input.map(|i| i.value()).unwrap_or_default())
        });
        let onsubmit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            ChatWindowMsg::SendMessage
        });
        let selected_user = &ctx.props().selected_user;

        html! {
            <>
                <div class="streuen-chat-window">
                    <div class="streuen-chat-header">{ format!("Chat: {}", selected_user) }</div>
                    <ChatMessages messages={ctx.props().messages.clone()} current_user={"me".to_string()} />
                    <form class="streuen-chat-input-form" onsubmit={onsubmit}>
                      <input
                          type="text"
                          value={self.input_value.clone()}
                          oninput={oninput}
                          placeholder="Type a signed message..."
                      />
                      <button type="submit">{ "Send" }</button>
                    </form>
                </div>
            </>
        }
    }
}
