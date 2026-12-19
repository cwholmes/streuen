use std::collections::BTreeMap;

use streuen_chat::ActiveCallSnapshot;
use streuen_storage::{ChannelInfo, ChannelKind, ContactRecord, ConversationId};
use web_sys::{HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

use crate::chat::SelectedTarget;

pub enum UserPanelMsg {
    NewChannelName(String),
    NewChannelKind(ChannelKind),
    CreateChannel,
}

#[derive(Properties, PartialEq)]
pub struct UsersPanelProps {
    pub channels: Vec<ChannelInfo>,
    pub contacts: Vec<ContactRecord>,
    pub call_counts: BTreeMap<ConversationId, usize>,
    pub active_call: Option<ActiveCallSnapshot>,
    pub selected: SelectedTarget,
    pub on_select: Callback<SelectedTarget>,
    pub on_create_channel: Callback<(String, ChannelKind)>,
    pub on_leave_channel: Callback<ConversationId>,
}

pub struct UsersPanel {
    new_channel_name: String,
    new_channel_kind: ChannelKind,
}

impl Component for UsersPanel {
    type Message = UserPanelMsg;
    type Properties = UsersPanelProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            new_channel_name: String::new(),
            new_channel_kind: ChannelKind::Text,
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            UserPanelMsg::NewChannelName(val) => {
                self.new_channel_name = val;
                true
            }
            UserPanelMsg::NewChannelKind(kind) => {
                self.new_channel_kind = kind;
                true
            }
            UserPanelMsg::CreateChannel => {
                let name = self.new_channel_name.trim().to_string();
                if !name.is_empty() {
                    ctx.props()
                        .on_create_channel
                        .emit((name, self.new_channel_kind));
                    self.new_channel_name.clear();
                    true
                } else {
                    false
                }
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let on_name_input = ctx.link().callback(|e: InputEvent| {
            let input: Option<HtmlInputElement> = e.target_dyn_into();
            UserPanelMsg::NewChannelName(input.map(|i| i.value()).unwrap_or_default())
        });
        let on_kind_change = ctx.link().callback(|e: Event| {
            let select: Option<HtmlSelectElement> = e.target_dyn_into();
            let kind = match select.map(|s| s.value()).as_deref() {
                Some("voice") => ChannelKind::Voice,
                Some("video") => ChannelKind::Video,
                _ => ChannelKind::Text,
            };
            UserPanelMsg::NewChannelKind(kind)
        });
        let onsubmit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            UserPanelMsg::CreateChannel
        });

        let active_call_id = ctx
            .props()
            .active_call
            .as_ref()
            .map(|c| &c.conversation_id);

        html! {
            <div class="streuen-chat-sidebar">
                <h3>{ "CHANNELS" }</h3>
                <ul class="streuen-chat-user-list" style="list-style: none; margin: 0;">
                    { for ctx.props().channels.iter().map(|ch| {
                        let is_selected = ctx.props().selected == SelectedTarget::Channel(ch.conversation_id.clone());
                        let in_call = active_call_id == Some(&ch.conversation_id);
                        let callers = ctx.props().call_counts.get(&ch.conversation_id).copied().unwrap_or(0);
                        let on_click = {
                            let cid = ch.conversation_id.clone();
                            let on_select = ctx.props().on_select.clone();
                            Callback::from(move |_| on_select.emit(SelectedTarget::Channel(cid.clone())))
                        };
                        let on_leave = {
                            let cid = ch.conversation_id.clone();
                            let on_leave_channel = ctx.props().on_leave_channel.clone();
                            Callback::from(move |e: MouseEvent| {
                                e.stop_propagation();
                                on_leave_channel.emit(cid.clone());
                            })
                        };
                        html! {
                            <li
                                class={classes!(
                                    "user-list-item",
                                    if is_selected { Some("selected") } else { None },
                                    if in_call { Some("in-call") } else { None }
                                )}
                                onclick={on_click}
                            >
                                <span>
                                    { format!("{} {}", ch.kind.icon(), ch.name) }
                                    { if ch.kind.is_call_channel() && callers > 0 {
                                        html! { <span class="call-count-badge">{ format!(" ● {callers}") }</span> }
                                    } else {
                                        html! {}
                                    }}
                                </span>
                                <button class="user-list-item-remove" onclick={on_leave} title="Leave channel">{ "✕" }</button>
                            </li>
                        }
                    }) }
                </ul>

                <h3>{ "DIRECT MESSAGES" }</h3>
                <ul class="streuen-chat-user-list" style="list-style: none; margin: 0;">
                    { for ctx.props().contacts.iter().map(|c| {
                        let is_selected = ctx.props().selected == SelectedTarget::DirectMessage(c.user_id.clone());
                        let on_click = {
                            let uid = c.user_id.clone();
                            let on_select = ctx.props().on_select.clone();
                            Callback::from(move |_| on_select.emit(SelectedTarget::DirectMessage(uid.clone())))
                        };
                        html! {
                            <li
                                class={classes!("user-list-item", if is_selected { Some("selected") } else { None })}
                                onclick={on_click}
                            >
                                <span>{ format!("@{}", c.nickname) }</span>
                            </li>
                        }
                    }) }
                </ul>

                <form class="streuen-chat-add-user-form streuen-create-channel-form" onsubmit={onsubmit}>
                    <select onchange={on_kind_change} class="streuen-channel-kind-select">
                        <option value="text" selected={self.new_channel_kind == ChannelKind::Text}>{ "# Text" }</option>
                        <option value="voice" selected={self.new_channel_kind == ChannelKind::Voice}>{ "🔊 Voice" }</option>
                        <option value="video" selected={self.new_channel_kind == ChannelKind::Video}>{ "📹 Video" }</option>
                    </select>
                    <input
                        type="text"
                        value={self.new_channel_name.clone()}
                        oninput={on_name_input}
                        placeholder="New channel name..."
                    />
                    <button type="submit" class="streuen-settings-bubble">{ "+" }</button>
                </form>
            </div>
        }
    }
}
