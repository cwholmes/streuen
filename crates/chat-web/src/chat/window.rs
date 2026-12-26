use streuen_chat::ActiveCallSnapshot;
use streuen_storage::{ChannelInfo, ContactRecord, ConversationId, UserId};
use web_sys::{HtmlCanvasElement, HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

use crate::chat::messages::{ChatMessages, Message};
use crate::chat::web_media::render_video_frame_to_canvas;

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
    pub on_join_call: Callback<ConversationId>,
    pub on_drop_call: Callback<()>,
    pub on_toggle_mute: Callback<()>,
    pub on_toggle_deafen: Callback<()>,
    pub on_toggle_video: Callback<()>,
    pub on_pop_out_call: Callback<()>,
    pub on_dock_call: Callback<()>,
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
        if let Some(call) = &ctx.props().active_call {
            if let Some(frame) = &call.local_video_frame {
                if let Some(canvas) = self.local_canvas_ref.cast::<HtmlCanvasElement>() {
                    render_video_frame_to_canvas(&canvas, frame);
                }
            }
            if let Some((_, frame)) = call.remote_video_frames.iter().next() {
                if let Some(canvas) = self.remote_canvas_ref.cast::<HtmlCanvasElement>() {
                    render_video_frame_to_canvas(&canvas, frame);
                }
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

        let on_drop = {
            let cb = ctx.props().on_drop_call.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let on_mute = {
            let cb = ctx.props().on_toggle_mute.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let on_deafen = {
            let cb = ctx.props().on_toggle_deafen.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let on_video = {
            let cb = ctx.props().on_toggle_video.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let on_popout = {
            let cb = ctx.props().on_pop_out_call.clone();
            Callback::from(move |_| cb.emit(()))
        };
        let on_dock = {
            let cb = ctx.props().on_dock_call.clone();
            Callback::from(move |_| cb.emit(()))
        };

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
                    if let Some(ch) = selected_channel {
                        if ch.kind.is_call_channel() {
                            let cid = ch.conversation_id.clone();
                            let join_cb = ctx.props().on_join_call.clone();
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
                                                            <button type="button" class="streuen-call-btn" onclick={on_mute.clone()}>
                                                                { if call.local_muted { "🔇 Unmute" } else { "🎙 Mute" } }
                                                            </button>
                                                            <button type="button" class="streuen-call-btn" onclick={on_deafen.clone()}>
                                                                { if call.local_deafened { "🔕 Undeafen" } else { "🔊 Deafen" } }
                                                            </button>
                                                            {
                                                                if ch.kind.supports_video() {
                                                                    html! {
                                                                        <button type="button" class="streuen-call-btn" onclick={on_video.clone()}>
                                                                            { if call.local_video_enabled { "📹 Cam Off" } else { "📹 Cam On" } }
                                                                        </button>
                                                                    }
                                                                } else {
                                                                    html! {}
                                                                }
                                                            }
                                                            {
                                                                if ctx.props().call_popped_out {
                                                                    html! {
                                                                        <button type="button" class="streuen-call-btn" onclick={on_dock.clone()}>
                                                                            { "↙ Dock" }
                                                                        </button>
                                                                    }
                                                                } else {
                                                                    html! {
                                                                        <button type="button" class="streuen-call-btn primary" onclick={on_popout.clone()}>
                                                                            { "↗ Pop Out" }
                                                                        </button>
                                                                    }
                                                                }
                                                            }
                                                            <button type="button" class="streuen-call-btn danger" onclick={on_drop.clone()}>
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
                                                            let badges = format!(
                                                                "{}{}{}",
                                                                if p.muted { " 🔇" } else { "" },
                                                                if p.deafened { " 🔕" } else { "" },
                                                                if p.video_enabled { " 📹" } else { "" }
                                                            );
                                                            html! {
                                                                <span class={classes!("streuen-participant-chip", if p.speaking && !p.muted { Some("speaking") } else { None })}>
                                                                    { format!("● {}{badges}", p.display_name) }
                                                                </span>
                                                            }
                                                        }) }
                                                    </div>
                                                    {
                                                        if ch.kind.supports_video() {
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
                        } else if let Some(call) = active_call {
                            // Persistent active-call banner while viewing a text channel
                            html! {
                                <div class="streuen-call-panel compact">
                                    <span>{ format!("{} In Call: {} ({} participant(s))", call.channel_kind.icon(), call.channel_name, call.participants.len()) }</span>
                                    <div class="streuen-call-controls">
                                        <button type="button" class="streuen-call-btn" onclick={on_mute}>{ if call.local_muted { "🔇 Unmute" } else { "🎙 Mute" } }</button>
                                        <button type="button" class="streuen-call-btn danger" onclick={on_drop}>{ "Drop Call" }</button>
                                    </div>
                                </div>
                            }
                        } else {
                            html! {}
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
