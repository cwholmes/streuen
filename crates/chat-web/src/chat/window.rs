use streuen_call_ui::{format_participant_badges, yew::blit_rgb_to_canvas};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::{ChannelInfo, ContactRecord, ConversationId, UserId};
use web_sys::{HtmlCanvasElement, HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

use crate::chat::CallCallbacks;
use crate::chat::messages::{ChatMessages, Message};

pub enum ChatWindowMsg {
    UpdateInput(String),
    SendMessage,
    SelectInvitee(String),
    SendInvite,
}

#[derive(Properties, PartialEq)]
pub struct ChatWindowProps {
    pub selected_label: String,
    pub selected_channel: Option<ChannelInfo>,
    pub contacts: Vec<ContactRecord>,
    pub active_call: Option<ActiveCallSnapshot>,
    pub messages: Vec<Message>,
    pub on_send: Callback<String>,
    pub on_invite_user: Callback<(ConversationId, String, UserId)>,
    pub call_callbacks: CallCallbacks,
    pub call_popped_out: bool,
}

pub struct ChatWindow {
    input_value: String,
    selected_invitee_uid: String,
    local_canvas_ref: NodeRef,
    remote_canvas_ref: NodeRef,
}

impl Component for ChatWindow {
    type Message = ChatWindowMsg;
    type Properties = ChatWindowProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            input_value: String::new(),
            selected_invitee_uid: String::new(),
            local_canvas_ref: NodeRef::default(),
            remote_canvas_ref: NodeRef::default(),
        }
    }

    fn rendered(&mut self, ctx: &Context<Self>, _first_render: bool) {
        if ctx.props().call_popped_out {
            return;
        }
        if let Some(call) = &ctx.props().active_call {
            if let Some(frame) = &call.local_video_frame
                && let Some(canvas) = self.local_canvas_ref.cast::<HtmlCanvasElement>()
            {
                blit_rgb_to_canvas(&canvas, frame);
            }
            if let Some((_, frame)) = call.remote_video_frames.iter().next()
                && let Some(canvas) = self.remote_canvas_ref.cast::<HtmlCanvasElement>()
            {
                blit_rgb_to_canvas(&canvas, frame);
            }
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
            ChatWindowMsg::SelectInvitee(uid) => {
                self.selected_invitee_uid = uid;
                true
            }
            ChatWindowMsg::SendInvite => {
                let Some(ch) = &ctx.props().selected_channel else {
                    return false;
                };
                let target_uid_str = if !self.selected_invitee_uid.is_empty() {
                    self.selected_invitee_uid.clone()
                } else if let Some(first) = ctx.props().contacts.first() {
                    first.user_id.to_string()
                } else {
                    return false;
                };
                if let Some(contact) = ctx
                    .props()
                    .contacts
                    .iter()
                    .find(|c| c.user_id.to_string() == target_uid_str)
                {
                    ctx.props().on_invite_user.emit((
                        ch.conversation_id.clone(),
                        ch.name.clone(),
                        contact.user_id.clone(),
                    ));
                }
                false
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
        let on_invitee_change = ctx.link().callback(|e: Event| {
            let select: Option<HtmlSelectElement> = e.target_dyn_into();
            ChatWindowMsg::SelectInvitee(select.map(|s| s.value()).unwrap_or_default())
        });
        let on_invite_click = ctx.link().callback(|_| ChatWindowMsg::SendInvite);

        let selected_label = &ctx.props().selected_label;
        let selected_channel = &ctx.props().selected_channel;
        let active_call = &ctx.props().active_call;

        let in_this_call = match (selected_channel, active_call) {
            (Some(ch), Some(call)) => ch.conversation_id == call.conversation_id,
            _ => false,
        };

        let calls = &ctx.props().call_callbacks;
        let on_drop = calls.drop.reform(|_: MouseEvent| ());
        let on_mute = calls.toggle_mute.reform(|_: MouseEvent| ());
        let on_deafen = calls.toggle_deafen.reform(|_: MouseEvent| ());
        let on_video = calls.toggle_video.reform(|_: MouseEvent| ());
        let on_popout = calls.pop_out.reform(|_: MouseEvent| ());
        let on_dock = calls.dock.reform(|_: MouseEvent| ());

        html! {
            <div class="streuen-chat-window">
                <div class="streuen-chat-header" style="display: flex; align-items: center; justify-content: space-between; gap: 0.75rem; flex-wrap: wrap;">
                    <span>{ selected_label }</span>
                    {
                        if selected_channel.is_some() && !ctx.props().contacts.is_empty() {
                            html! {
                                <div class="streuen-invite-bar">
                                    <select onchange={on_invitee_change} class="streuen-channel-kind-select">
                                        { for ctx.props().contacts.iter().map(|c| {
                                            let uid_str = c.user_id.to_string();
                                            html! {
                                                <option value={uid_str}>{ format!("@{}", c.nickname) }</option>
                                            }
                                        }) }
                                    </select>
                                    <button type="button" class="streuen-call-btn" onclick={on_invite_click}>
                                        { "Invite User" }
                                    </button>
                                </div>
                            }
                        } else {
                            html! {}
                        }
                    }
                </div>

                {
                    if let Some(ch) = selected_channel && ch.kind.is_call_channel() {
                        let cid = ch.conversation_id.clone();
                        let join_cb = calls.join.clone();
                        let on_join = Callback::from(move |_| join_cb.emit(cid.clone()));
                        html! {
                            <div class="streuen-call-panel">
                                <div class="streuen-call-panel-row">
                                    <strong>
                                        { format!("{} {} Call", ch.kind.icon(), ch.kind.label()) }
                                    </strong>
                                    <div class="streuen-call-controls">
                                        {
                                            if in_this_call {
                                                let call = active_call.as_ref().unwrap();
                                                html! {
                                                    <>
                                                        <button type="button" class="streuen-call-btn" onclick={on_mute}>
                                                            { if call.local_muted { "🔇 Unmute" } else { "🎙 Mute" } }
                                                        </button>
                                                        <button type="button" class="streuen-call-btn" onclick={on_deafen}>
                                                            { if call.local_deafened { "🔕 Undeafen" } else { "🔊 Deafen" } }
                                                        </button>
                                                        {
                                                            if ch.kind.supports_video() {
                                                                html! {
                                                                    <button type="button" class="streuen-call-btn" onclick={on_video}>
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
                                                                    <button type="button" class="streuen-call-btn" onclick={on_dock}>
                                                                        { "↙ Dock" }
                                                                    </button>
                                                                }
                                                            } else {
                                                                html! {
                                                                    <button type="button" class="streuen-call-btn primary" onclick={on_popout}>
                                                                        { "↗ Pop Out" }
                                                                    </button>
                                                                }
                                                            }
                                                        }
                                                        <button type="button" class="streuen-call-btn danger" onclick={on_drop}>
                                                            { "Drop Call" }
                                                        </button>
                                                    </>
                                                }
                                            } else {
                                                html! {
                                                    <button type="button" class="streuen-call-btn primary" onclick={on_join}>
                                                        { format!("Join {} Call", ch.kind.label()) }
                                                    </button>
                                                }
                                            }
                                        }
                                    </div>
                                </div>
                                {
                                    if in_this_call {
                                        let call = active_call.as_ref().unwrap();
                                        html! {
                                            <>
                                                <div class="streuen-call-participants">
                                                    { for call.participants.iter().map(|p| {
                                                        let raw_badges = format_participant_badges(p);
                                                        let suffix = if raw_badges.is_empty() {
                                                            String::new()
                                                        } else {
                                                            format!(" {raw_badges}")
                                                        };
                                                        html! {
                                                            <span class={classes!("streuen-participant-chip", (p.speaking && !p.muted).then_some("speaking"))}>
                                                                { format!("● {}{suffix}", p.display_name) }
                                                            </span>
                                                        }
                                                    }) }
                                                </div>
                                                {
                                                    if ch.kind.supports_video() && !ctx.props().call_popped_out {
                                                        html! {
                                                            <div class="streuen-video-stage">
                                                                {
                                                                    if call.local_video_frame.is_some() {
                                                                        html! {
                                                                            <div class="streuen-video-tile">
                                                                                <canvas ref={self.local_canvas_ref.clone()} class="streuen-video-canvas" />
                                                                                <span>{ "You (Preview)" }</span>
                                                                            </div>
                                                                        }
                                                                    } else {
                                                                        html! {}
                                                                    }
                                                                }
                                                                {
                                                                    if let Some((uid, _)) = call.remote_video_frames.iter().next() {
                                                                        html! {
                                                                            <div class="streuen-video-tile">
                                                                                <canvas ref={self.remote_canvas_ref.clone()} class="streuen-video-canvas" />
                                                                                <span>{ uid.short() }</span>
                                                                            </div>
                                                                        }
                                                                    } else {
                                                                        html! {}
                                                                    }
                                                                }
                                                            </div>
                                                        }
                                                    } else {
                                                        html! {}
                                                    }
                                                }
                                            </>
                                        }
                                    } else {
                                        html! {}
                                    }
                                }
                            </div>
                        }
                    } else {
                        html! {}
                    }
                }

                <ChatMessages messages={ctx.props().messages.clone()} current_user={"me".to_string()} />
                <form class="streuen-chat-input-form" onsubmit={onsubmit}>
                    <input
                        type="text"
                        value={self.input_value.clone()}
                        oninput={oninput}
                        placeholder="Type a signed E2EE message..."
                    />
                    <button type="submit">{ "Send" }</button>
                </form>
            </div>
        }
    }
}
