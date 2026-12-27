use yew::prelude::*;

#[derive(Clone, PartialEq)]
pub struct Message {
    pub text: String,
    pub sender: String,
}

#[derive(Properties, PartialEq)]
pub struct ChatMessagesProps {
    pub messages: Vec<Message>,
    pub current_user: String,
}

#[function_component(ChatMessages)]
pub fn chat_messages(props: &ChatMessagesProps) -> Html {
    html! {
        <div class="streuen-messages">
            {
                props.messages.iter().enumerate().map(|(i, msg)| {
                    let is_me = msg.sender == props.current_user;
                    let show_sender = i == 0 || props.messages[i - 1].sender != msg.sender;
                    html! {
                        <div class={classes!("streuen-message-row", is_me.then_some("me"))}>
                            { if show_sender {
                                html! { <span class="streuen-message-sender">{ &msg.sender }</span> }
                            } else {
                                html! {}
                            }}
                            <div class="streuen-message-bubble">{ &msg.text }</div>
                        </div>
                    }
                }).collect::<Html>()
            }
        </div>
    }
}
