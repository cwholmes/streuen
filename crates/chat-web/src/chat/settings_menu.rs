use std::str::FromStr;

use streuen_chat::{ContactTicket, DeviceInventory, NetworkAddr, PairingTicket};
use streuen_storage::{
    MediaSettings, PeerId, SUPPORTED_SAMPLE_RATES, SUPPORTED_VIDEO_BITRATES_KBPS,
    SUPPORTED_VIDEO_FPS, UserId, VideoResolution,
};
use web_sys::{HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

pub enum SettingsMenuMsg {
    CopyText(String),
    CreatePairingTicket,
    CloseSettings,
    InputConnectPeer(String),
    ConnectToPeer,
    UpdateMedia(MediaSettings),
    RefreshDevices,
}

#[derive(Properties, PartialEq)]
pub struct SettingsMenuProps {
    pub user_id: UserId,
    pub peer_id: PeerId,
    pub linked_device_count: usize,
    pub contact_ticket: String,
    pub pairing_ticket: Option<String>,
    pub status_message: Option<String>,
    pub media_settings: MediaSettings,
    pub device_inventory: DeviceInventory,
    pub on_close: Callback<()>,
    pub bootstrap: Callback<NetworkAddr>,
    pub connect: Callback<PeerId>,
    pub add_contact: Callback<ContactTicket>,
    pub redeem_pairing: Callback<PairingTicket>,
    pub create_pairing: Callback<()>,
    pub update_media_settings: Callback<MediaSettings>,
    pub refresh_devices: Callback<()>,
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
                let Some(window) = web_sys::window() else {
                    return false;
                };
                let promise = window.navigator().clipboard().write_text(&text);
                wasm_bindgen_futures::spawn_local(async move {
                    match wasm_bindgen_futures::JsFuture::from(promise).await {
                        Ok(_) => tracing::debug!("Copied to clipboard"),
                        Err(_) => tracing::debug!("Failed to copy to clipboard"),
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
                } else if let Ok(addr) = NetworkAddr::from_str(input) {
                    ctx.props().bootstrap.emit(addr);
                } else if let Ok(peer_id) = PeerId::from_str(input) {
                    ctx.props().connect.emit(peer_id);
                }
                self.connect_string.clear();
                true
            }
            SettingsMenuMsg::UpdateMedia(settings) => {
                ctx.props().update_media_settings.emit(settings);
                false
            }
            SettingsMenuMsg::RefreshDevices => {
                ctx.props().refresh_devices.emit(());
                false
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let close_settings = ctx.link().callback(|_| SettingsMenuMsg::CloseSettings);
        let peer_id_str = ctx.props().peer_id.to_base58();
        let copy_peer_id = {
            let text = peer_id_str.clone();
            ctx.link()
                .callback(move |_| SettingsMenuMsg::CopyText(text.clone()))
        };
        let copy_contact_ticket = {
            let text = ctx.props().contact_ticket.clone();
            ctx.link()
                .callback(move |_| SettingsMenuMsg::CopyText(text.clone()))
        };
        let create_pairing = ctx
            .link()
            .callback(|_| SettingsMenuMsg::CreatePairingTicket);
        let copy_pairing_ticket = ctx.props().pairing_ticket.clone().map(|t| {
            ctx.link()
                .callback(move |_| SettingsMenuMsg::CopyText(t.clone()))
        });
        let refresh_devices = ctx.link().callback(|_| SettingsMenuMsg::RefreshDevices);

        let on_connect_input = ctx.link().callback(|e: InputEvent| {
            let input: Option<HtmlInputElement> = e.target_dyn_into();
            SettingsMenuMsg::InputConnectPeer(input.map(|i| i.value()).unwrap_or_default())
        });
        let connect_to_peer_submit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            SettingsMenuMsg::ConnectToPeer
        });

        let ms = ctx.props().media_settings.clone();
        let inv = &ctx.props().device_inventory;

        let select_cb = |apply: fn(&mut MediaSettings, String)| {
            let ms = ms.clone();
            ctx.link().callback(move |e: Event| {
                let mut next = ms.clone();
                if let Some(sel) = e.target_dyn_into::<HtmlSelectElement>() {
                    apply(&mut next, sel.value());
                }
                SettingsMenuMsg::UpdateMedia(next)
            })
        };

        let range_cb = |apply: fn(&mut MediaSettings, String)| {
            let ms = ms.clone();
            ctx.link().callback(move |e: InputEvent| {
                let mut next = ms.clone();
                if let Some(inp) = e.target_dyn_into::<HtmlInputElement>() {
                    apply(&mut next, inp.value());
                }
                SettingsMenuMsg::UpdateMedia(next)
            })
        };

        let toggle_cb = |apply: fn(&mut MediaSettings)| {
            let ms = ms.clone();
            ctx.link().callback(move |_: Event| {
                let mut next = ms.clone();
                apply(&mut next);
                SettingsMenuMsg::UpdateMedia(next)
            })
        };

        let on_input_dev = select_cb(|n, val| {
            n.input_device = (!val.is_empty()).then_some(val);
        });
        let on_output_dev = select_cb(|n, val| {
            n.output_device = (!val.is_empty()).then_some(val);
        });
        let on_video_dev = select_cb(|n, val| {
            n.video_device = (!val.is_empty()).then_some(val);
        });
        let on_in_vol = range_cb(|n, val| {
            if let Ok(v) = val.parse::<u8>() {
                n.input_volume = v;
            }
        });
        let on_out_vol = range_cb(|n, val| {
            if let Ok(v) = val.parse::<u8>() {
                n.output_volume = v;
            }
        });
        let on_vad_db = range_cb(|n, val| {
            if let Ok(v) = val.parse::<i8>() {
                n.vad_threshold_db = v;
            }
        });
        let on_sample_rate = select_cb(|n, val| {
            if let Ok(v) = val.parse::<u32>() {
                n.sample_rate_hz = v;
            }
        });
        let on_resolution = select_cb(|n, val| {
            if let Ok(idx) = val.parse::<usize>()
                && let Some(&res) = VideoResolution::ALL.get(idx)
            {
                n.video_resolution = res;
            }
        });
        let on_fps = select_cb(|n, val| {
            if let Ok(v) = val.parse::<u8>() {
                n.video_fps = v;
            }
        });
        let on_bitrate = select_cb(|n, val| {
            if let Ok(v) = val.parse::<u32>() {
                n.video_bitrate_kbps = v;
            }
        });

        html! {
            <div class="streuen-chat-settings-window" style="overflow-y: auto; padding-bottom: 1.5rem;">
                <div class="streuen-chat-settings-header" style="position: relative;">
                    <p style="margin: 0;">{ "Identity, Devices & Audio/Video Settings" }</p>
                    <button onclick={close_settings} style="position: absolute; top: 0.5rem; right: 0.5rem; background: #36393f; color: #fff; border: none; border-radius: 50%; width: 1.5rem; height: 1.5rem; font-size: 1rem; font-weight: bold; cursor: pointer; display: flex; align-items: center; justify-content: center;">
                        { "✕" }
                    </button>
                </div>

                <div class="streuen-settings-section">
                    <h4>{ "Identity & Discovery" }</h4>
                    <div class="streuen-settings-row">
                        <span>{ format!("Root UserId: {}", ctx.props().user_id) }</span>
                        <span>{ format!("Device PeerId: {peer_id_str}") }</span>
                        <span>{ format!("Linked Devices: {}", ctx.props().linked_device_count) }</span>
                    </div>
                    <div class="streuen-settings-actions">
                        <button class="streuen-settings-bubble" onclick={copy_peer_id}>{ "Copy PeerId" }</button>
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
                    <form class="streuen-chat-add-user-form" onsubmit={connect_to_peer_submit}>
                        <input
                            type="text"
                            value={self.connect_string.clone()}
                            oninput={on_connect_input}
                            placeholder="Contact ticket, pairing ticket, multiaddr, or peer id..."
                        />
                        <button class="streuen-settings-bubble" type="submit">{ "Connect" }</button>
                    </form>
                </div>

                <div class="streuen-settings-section">
                    <div style="display: flex; align-items: center; justify-content: space-between;">
                        <h4>{ "🎙 Audio & Video Input / Output Devices" }</h4>
                        <button type="button" class="streuen-settings-bubble" onclick={refresh_devices}>
                            { "Refresh Devices" }
                        </button>
                    </div>

                    <div class="streuen-media-grid">
                        <label>{ "Audio Input (Microphone)" }</label>
                        <select onchange={on_input_dev}>
                            <option value="" selected={ms.input_device.is_none()}>{ "System Default" }</option>
                            { for inv.audio_inputs.iter().map(|d| {
                                let sel = ms.input_device.as_deref() == Some(d.name.as_str());
                                html! { <option value={d.name.clone()} selected={sel}>{ d.name.clone() }</option> }
                            }) }
                        </select>

                        <label>{ format!("Input Volume: {}%", ms.input_volume) }</label>
                        <input type="range" min="0" max="200" step="5" value={ms.input_volume.to_string()} oninput={on_in_vol} />

                        <label>{ "Audio Output (Speakers)" }</label>
                        <select onchange={on_output_dev}>
                            <option value="" selected={ms.output_device.is_none()}>{ "System Default" }</option>
                            { for inv.audio_outputs.iter().map(|d| {
                                let sel = ms.output_device.as_deref() == Some(d.name.as_str());
                                html! { <option value={d.name.clone()} selected={sel}>{ d.name.clone() }</option> }
                            }) }
                        </select>

                        <label>{ format!("Output Volume: {}%", ms.output_volume) }</label>
                        <input type="range" min="0" max="200" step="5" value={ms.output_volume.to_string()} oninput={on_out_vol} />

                        <label>{ "Audio Sample Rate" }</label>
                        <select onchange={on_sample_rate}>
                            { for SUPPORTED_SAMPLE_RATES.iter().map(|&r| {
                                html! { <option value={r.to_string()} selected={ms.sample_rate_hz == r}>{ format!("{} kHz ({r} Hz)", r / 1000) }</option> }
                            }) }
                        </select>

                        <label>{ format!("VAD Threshold: {} dBFS", ms.vad_threshold_db) }</label>
                        <input type="range" min="-60" max="0" step="2" value={ms.vad_threshold_db.to_string()} oninput={on_vad_db} />

                        <label>{ "Video Input (Camera)" }</label>
                        <select onchange={on_video_dev}>
                            <option value="" selected={ms.video_device.is_none()}>{ "System Default / Virtual" }</option>
                            { for inv.video_inputs.iter().map(|d| {
                                let sel = ms.video_device.as_deref() == Some(d.name.as_str());
                                html! { <option value={d.name.clone()} selected={sel}>{ d.name.clone() }</option> }
                            }) }
                        </select>

                        <label>{ "Video Resolution" }</label>
                        <select onchange={on_resolution}>
                            { for VideoResolution::ALL.iter().enumerate().map(|(idx, &res)| {
                                html! { <option value={idx.to_string()} selected={ms.video_resolution == res}>{ res.label() }</option> }
                            }) }
                        </select>

                        <label>{ "Video Frame Rate" }</label>
                        <select onchange={on_fps}>
                            { for SUPPORTED_VIDEO_FPS.iter().map(|&f| {
                                html! { <option value={f.to_string()} selected={ms.video_fps == f}>{ format!("{f} FPS") }</option> }
                            }) }
                        </select>

                        <label>{ "Video Bitrate Target" }</label>
                        <select onchange={on_bitrate}>
                            { for SUPPORTED_VIDEO_BITRATES_KBPS.iter().map(|&b| {
                                html! { <option value={b.to_string()} selected={ms.video_bitrate_kbps == b}>{ format!("{b} kbps") }</option> }
                            }) }
                        </select>
                    </div>

                    <div class="streuen-media-toggles">
                        <label><input type="checkbox" checked={ms.input_muted} onchange={toggle_cb(|n| n.input_muted = !n.input_muted)} />{ " Start Calls Muted" }</label>
                        <label><input type="checkbox" checked={ms.output_deafened} onchange={toggle_cb(|n| n.output_deafened = !n.output_deafened)} />{ " Start Calls Deafened" }</label>
                        <label><input type="checkbox" checked={ms.noise_suppression} onchange={toggle_cb(|n| n.noise_suppression = !n.noise_suppression)} />{ " Noise Suppression" }</label>
                        <label><input type="checkbox" checked={ms.echo_cancellation} onchange={toggle_cb(|n| n.echo_cancellation = !n.echo_cancellation)} />{ " Echo Cancellation" }</label>
                        <label><input type="checkbox" checked={ms.auto_gain_control} onchange={toggle_cb(|n| n.auto_gain_control = !n.auto_gain_control)} />{ " Auto Gain Control" }</label>
                        <label><input type="checkbox" checked={ms.voice_activity_detection} onchange={toggle_cb(|n| n.voice_activity_detection = !n.voice_activity_detection)} />{ " Voice Activity Detection" }</label>
                        <label><input type="checkbox" checked={ms.camera_enabled_on_join} onchange={toggle_cb(|n| n.camera_enabled_on_join = !n.camera_enabled_on_join)} />{ " Camera Enabled on Join" }</label>
                        <label><input type="checkbox" checked={ms.video_mirror} onchange={toggle_cb(|n| n.video_mirror = !n.video_mirror)} />{ " Mirror Self-Preview" }</label>
                    </div>
                </div>

                {
                    if let Some(status) = &ctx.props().status_message {
                        html! { <div class="streuen-settings-section"><p>{ status }</p></div> }
                    } else {
                        html! {}
                    }
                }
            </div>
        }
    }
}
