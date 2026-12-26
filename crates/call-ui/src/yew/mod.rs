//! Yew WebAssembly implementation of [`crate::CallWindowBackend`].
//!
//! Renders popped-out voice and video calls as a dedicated floating call window inside
//! Yew WASM apps (such as `streuen-chat-web` with the `yew-ui` feature), backed by the
//! same [`CallDataSource`] and [`CallCommandSink`] abstractions as the GPUI backend.

use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use futures_timer::Delay;
use streuen_chat::{ActiveCallSnapshot, VideoFrame};
use streuen_storage::UserId;
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};
use yew::prelude::*;

use crate::{
    CallCommand, CallCommandSink, CallDataSource, CallWindowBackend, CallWindowConfig,
    CallWindowError, CallWindowHandle, CallWindowTheme, RgbaColor,
};

struct ActiveYewCallSession {
    config: CallWindowConfig,
    data_source: Arc<dyn CallDataSource>,
    commands: Arc<dyn CallCommandSink>,
    is_open: Arc<AtomicBool>,
}

/// Shared state slot bridging [`YewCallWindowBackend`] with the mounted [`YewCallWindow`] component.
#[derive(Clone, Default)]
pub struct YewCallWindowSlot {
    inner: Arc<Mutex<Option<ActiveYewCallSession>>>,
}

impl PartialEq for YewCallWindowSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl YewCallWindowSlot {
    pub fn is_open(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.is_open.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    fn snapshot_session(
        &self,
    ) -> Option<(
        CallWindowConfig,
        Arc<dyn CallDataSource>,
        Arc<dyn CallCommandSink>,
        Arc<AtomicBool>,
    )> {
        let guard = self.inner.lock().unwrap();
        let s = guard.as_ref()?;
        if !s.is_open.load(Ordering::SeqCst) {
            return None;
        }
        Some((
            s.config.clone(),
            s.data_source.clone(),
            s.commands.clone(),
            s.is_open.clone(),
        ))
    }

    fn close_active(&self) {
        if let Some(session) = self.inner.lock().unwrap().take() {
            session.is_open.store(false, Ordering::SeqCst);
        }
    }
}

struct YewCallWindowHandle {
    is_open: Arc<AtomicBool>,
    slot: YewCallWindowSlot,
}

impl CallWindowHandle for YewCallWindowHandle {
    fn is_open(&self) -> bool {
        self.is_open.load(Ordering::SeqCst)
    }

    fn focus(&self) {
        // The floating modal stays on top of the Yew DOM while open.
    }

    fn set_theme(&self, theme: CallWindowTheme) {
        if let Some(session) = self.slot.inner.lock().unwrap().as_mut() {
            session.config.theme = theme;
        }
    }

    fn close(&self) {
        if self.is_open.swap(false, Ordering::SeqCst) {
            self.slot.close_active();
        }
    }
}

/// [`CallWindowBackend`] implementation for Yew WebAssembly frontends.
#[derive(Clone, Default)]
pub struct YewCallWindowBackend {
    slot: YewCallWindowSlot,
}

impl YewCallWindowBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the reactive slot to pass into `<YewCallWindow slot={...} />`.
    pub fn slot(&self) -> YewCallWindowSlot {
        self.slot.clone()
    }
}

impl CallWindowBackend for YewCallWindowBackend {
    type Context<'a> = ();

    fn open_call_window(
        &mut self,
        _cx: (),
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        let is_open = Arc::new(AtomicBool::new(true));
        *self.slot.inner.lock().unwrap() = Some(ActiveYewCallSession {
            config,
            data_source,
            commands,
            is_open: is_open.clone(),
        });
        Ok(Box::new(YewCallWindowHandle {
            is_open,
            slot: self.slot.clone(),
        }))
    }
}

#[derive(Properties, PartialEq)]
pub struct YewCallWindowProps {
    pub slot: YewCallWindowSlot,
}

pub enum YewCallWindowMsg {
    Poll,
    Command(CallCommand),
}

/// Floating Yew call window component driven by [`YewCallWindowBackend`].
pub struct YewCallWindow {
    active_call: Option<ActiveCallSnapshot>,
    config: Option<CallWindowConfig>,
    local_user_id: Option<UserId>,
    display_names: BTreeMap<UserId, String>,
    last_local_gen: u64,
    last_remote_gens: BTreeMap<UserId, u64>,
    local_frame: Option<VideoFrame>,
    remote_frames: BTreeMap<UserId, VideoFrame>,
    local_canvas_ref: NodeRef,
    remote_canvas_refs: BTreeMap<UserId, NodeRef>,
    alive: Arc<AtomicBool>,
}

impl Component for YewCallWindow {
    type Message = YewCallWindowMsg;
    type Properties = YewCallWindowProps;

    fn create(ctx: &Context<Self>) -> Self {
        let alive = Arc::new(AtomicBool::new(true));
        let alive_loop = alive.clone();
        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            while alive_loop.load(Ordering::SeqCst) {
                Delay::new(Duration::from_millis(66)).await;
                if !alive_loop.load(Ordering::SeqCst) {
                    break;
                }
                link.send_message(YewCallWindowMsg::Poll);
            }
        });

        let mut this = Self {
            active_call: None,
            config: None,
            local_user_id: None,
            display_names: BTreeMap::new(),
            last_local_gen: 0,
            last_remote_gens: BTreeMap::new(),
            local_frame: None,
            remote_frames: BTreeMap::new(),
            local_canvas_ref: NodeRef::default(),
            remote_canvas_refs: BTreeMap::new(),
            alive,
        };
        let _ = this.sync_from_slot(&ctx.props().slot);
        this
    }

    fn destroy(&mut self, _ctx: &Context<Self>) {
        self.alive.store(false, Ordering::SeqCst);
    }

    fn rendered(&mut self, _ctx: &Context<Self>, _first_render: bool) {
        if let Some(ref frame) = self.local_frame
            && let Some(canvas) = self.local_canvas_ref.cast::<HtmlCanvasElement>()
        {
            blit_rgb_to_canvas(&canvas, frame);
        }
        for (uid, frame) in &self.remote_frames {
            if let Some(node_ref) = self.remote_canvas_refs.get(uid)
                && let Some(canvas) = node_ref.cast::<HtmlCanvasElement>()
            {
                blit_rgb_to_canvas(&canvas, frame);
            }
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            YewCallWindowMsg::Poll => self.sync_from_slot(&ctx.props().slot),
            YewCallWindowMsg::Command(cmd) => {
                if let Some((_, _, commands, is_open)) = ctx.props().slot.snapshot_session() {
                    if matches!(cmd, CallCommand::WindowClosed | CallCommand::DropCall) {
                        is_open.store(false, Ordering::SeqCst);
                        ctx.props().slot.close_active();
                        self.clear_state();
                    }
                    commands.send(cmd);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let (Some(call), Some(cfg)) = (&self.active_call, &self.config) else {
            return html! {};
        };

        let t = cfg.theme;
        let is_video = call.channel_kind.supports_video();

        let on_mute = ctx
            .link()
            .callback(|_| YewCallWindowMsg::Command(CallCommand::ToggleMute));
        let on_deafen = ctx
            .link()
            .callback(|_| YewCallWindowMsg::Command(CallCommand::ToggleDeafen));
        let on_video = ctx
            .link()
            .callback(|_| YewCallWindowMsg::Command(CallCommand::ToggleVideo));
        let on_dock = ctx
            .link()
            .callback(|_| YewCallWindowMsg::Command(CallCommand::WindowClosed));
        let on_drop = ctx
            .link()
            .callback(|_| YewCallWindowMsg::Command(CallCommand::DropCall));

        let overlay_style = "position: fixed; inset: 0; background: rgba(0,0,0,0.68); display: flex; align-items: center; justify-content: center; z-index: 9999; padding: 24px;";
        let window_style = format!(
            "width: min({}px, 94vw); height: min({}px, 90vh); background: {}; color: {}; border: 1px solid {}; border-radius: 14px; display: flex; flex-direction: column; overflow: hidden; box-shadow: 0 24px 64px rgba(0,0,0,0.55); font-family: system-ui, -apple-system, sans-serif;",
            cfg.initial_width,
            cfg.initial_height,
            css_rgba(t.window_bg),
            css_rgba(t.text_primary),
            css_rgba(t.border),
        );
        let header_style = format!(
            "padding: 12px 18px; background: {}; border-bottom: 1px solid {}; display: flex; align-items: center; justify-content: space-between; gap: 12px;",
            css_rgba(t.surface_bg),
            css_rgba(t.border),
        );
        let stage_style = format!(
            "flex: 1; min-height: 0; padding: 16px; background: {}; display: flex; gap: 14px; overflow: auto;",
            css_rgba(t.stage_bg),
        );
        let footer_style = format!(
            "padding: 12px 18px; background: {}; border-top: 1px solid {}; display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap;",
            css_rgba(t.surface_bg),
            css_rgba(t.border),
        );

        let btn_style = |bg: RgbaColor, fg: RgbaColor| {
            format!(
                "padding: 7px 13px; border-radius: 8px; border: 1px solid {}; background: {}; color: {}; font-size: 12px; font-weight: 600; cursor: pointer;",
                css_rgba(t.border),
                css_rgba(bg),
                css_rgba(fg),
            )
        };

        let remote_tiles: Vec<Html> = self
            .remote_frames
            .keys()
            .map(|uid| {
                let name = self.resolve_name(uid);
                let node_ref = self
                    .remote_canvas_refs
                    .get(uid)
                    .cloned()
                    .unwrap_or_default();
                html! {
                    <div style={format!("flex: 1; min-width: 260px; background: {}; border: 1px solid {}; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column;", css_rgba(t.surface_bg), css_rgba(t.border))}>
                        <canvas ref={node_ref} style="width: 100%; height: 260px; object-fit: contain; background: #000;" />
                        <div style={format!("padding: 6px 10px; font-size: 12px; background: {};", css_rgba(t.surface_elevated))}>
                            { format!("📹 {name}") }
                        </div>
                    </div>
                }
            })
            .collect();

        html! {
            <div style={overlay_style}>
                <div style={window_style}>
                    <div style={header_style}>
                        <div style="display: flex; align-items: center; gap: 10px;">
                            <span style={format!("padding: 3px 9px; border-radius: 999px; background: {}; color: {}; font-size: 11px; font-weight: 700;", css_rgba(t.success), css_rgba(t.success_fg))}>
                                { format!("● LIVE {} CALL", call.channel_kind.label().to_uppercase()) }
                            </span>
                            <strong style="font-size: 14px;">
                                { format!("{}{} ({} in call)", call.channel_kind.icon(), call.channel_name, call.participants.len()) }
                            </strong>
                            <span style={format!("font-size: 12px; color: {};", css_rgba(t.text_muted))}>
                                { "🔒 PQ-E2EE" }
                            </span>
                        </div>
                        <button type="button" style={btn_style(t.surface_elevated, t.text_primary)} onclick={on_dock}>
                            { format!("↙ {}", cfg.dock_button_label) }
                        </button>
                    </div>

                    <div style={stage_style}>
                        {
                            if is_video {
                                html! {
                                    <div style="flex: 1; display: flex; flex-wrap: wrap; gap: 12px; align-content: flex-start;">
                                        { for remote_tiles }
                                        {
                                            if self.local_frame.is_some() {
                                                html! {
                                                    <div style={format!("flex: 1; min-width: 260px; background: {}; border: 1px solid {}; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column;", css_rgba(t.surface_bg), css_rgba(t.border))}>
                                                        <canvas ref={self.local_canvas_ref.clone()} style="width: 100%; height: 260px; object-fit: contain; background: #000;" />
                                                        <div style={format!("padding: 6px 10px; font-size: 12px; background: {};", css_rgba(t.surface_elevated))}>
                                                            { "📹 You (Preview)" }
                                                        </div>
                                                    </div>
                                                }
                                            } else if self.remote_frames.is_empty() {
                                                html! {
                                                    <div style={format!("flex: 1; min-height: 220px; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px; color: {};", css_rgba(t.text_secondary))}>
                                                        <div>{ if call.local_video_enabled { "📹 Starting video stream..." } else { "📹 Camera is turned off" } }</div>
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

                        <div style={format!("width: {}; display: flex; flex-direction: column; gap: 8px;", if is_video { "220px" } else { "100%" })}>
                            <div style={format!("font-size: 12px; font-weight: 600; color: {};", css_rgba(t.text_secondary))}>
                                { format!("Participants ({})", call.participants.len()) }
                            </div>
                            { for call.participants.iter().map(|p| {
                                let name = self.resolve_name(&p.user_id);
                                let speaking = p.speaking && !p.muted;
                                let border_c = if speaking { t.success } else { t.border };
                                let badges = format!(
                                    "{}{}{}",
                                    if p.muted { " 🔇" } else { "" },
                                    if p.deafened { " 🔕" } else { "" },
                                    if p.video_enabled { " 📹" } else { "" },
                                );
                                html! {
                                    <div style={format!("padding: 8px 10px; border-radius: 8px; background: {}; border: 1px solid {}; display: flex; justify-content: space-between; align-items: center; font-size: 13px;", css_rgba(t.surface_bg), css_rgba(border_c))}>
                                        <span>{ format!("● {name}") }</span>
                                        <span>{ badges }</span>
                                    </div>
                                }
                            }) }
                        </div>
                    </div>

                    <div style={footer_style}>
                        <div style={format!("font-size: 11px; color: {};", css_rgba(t.text_muted))}>
                            { format!("TX/RX Audio {}/{} · Video {}/{}", call.tx_audio_packets, call.rx_audio_packets, call.tx_video_frames, call.rx_video_frames) }
                        </div>
                        <div style="display: flex; align-items: center; gap: 8px;">
                            <button
                                type="button"
                                style={if call.local_muted { btn_style(t.warning, t.warning_fg) } else { btn_style(t.surface_elevated, t.text_primary) }}
                                onclick={on_mute}
                            >
                                { if call.local_muted { "🔇 Unmute" } else { "🎙 Mute" } }
                            </button>
                            <button
                                type="button"
                                style={if call.local_deafened { btn_style(t.warning, t.warning_fg) } else { btn_style(t.surface_elevated, t.text_primary) }}
                                onclick={on_deafen}
                            >
                                { if call.local_deafened { "🔕 Undeafen" } else { "🔊 Deafen" } }
                            </button>
                            {
                                if is_video {
                                    html! {
                                        <button
                                            type="button"
                                            style={if call.local_video_enabled { btn_style(t.success, t.success_fg) } else { btn_style(t.surface_elevated, t.text_primary) }}
                                            onclick={on_video}
                                        >
                                            { if call.local_video_enabled { "📹 Cam On" } else { "📹 Cam Off" } }
                                        </button>
                                    }
                                } else {
                                    html! {}
                                }
                            }
                            <button type="button" style={btn_style(t.danger, t.danger_fg)} onclick={on_drop}>
                                { "✕ Drop Call" }
                            </button>
                        </div>
                    </div>
                </div>
            </div>
        }
    }
}

impl YewCallWindow {
    fn clear_state(&mut self) {
        self.active_call = None;
        self.config = None;
        self.local_frame = None;
        self.remote_frames.clear();
        self.last_local_gen = 0;
        self.last_remote_gens.clear();
        self.remote_canvas_refs.clear();
    }

    fn resolve_name(&self, uid: &UserId) -> String {
        if self.local_user_id.as_ref() == Some(uid) {
            "You".to_string()
        } else if let Some(name) = self.display_names.get(uid) {
            name.clone()
        } else {
            uid.short()
        }
    }

    fn sync_from_slot(&mut self, slot: &YewCallWindowSlot) -> bool {
        let Some((cfg, data_source, commands, is_open)) = slot.snapshot_session() else {
            let had = self.active_call.is_some();
            self.clear_state();
            return had;
        };

        let Some(light) = data_source.active_call_light() else {
            is_open.store(false, Ordering::SeqCst);
            slot.close_active();
            commands.send(CallCommand::WindowClosed);
            self.clear_state();
            return true;
        };

        let mut changed = self.active_call.as_ref() != Some(&light.snapshot)
            || self.config.as_ref().map(|c| c.theme) != Some(cfg.theme);

        self.local_user_id = Some(data_source.local_user_id());
        self.config = Some(cfg);

        for p in &light.snapshot.participants {
            if !self.display_names.contains_key(&p.user_id) {
                let name = data_source.resolve_display_name(&p.user_id);
                self.display_names.insert(p.user_id.clone(), name);
                changed = true;
            }
        }

        if light.local_video_gen != self.last_local_gen {
            self.last_local_gen = light.local_video_gen;
            self.local_frame = data_source.local_video_frame();
            changed = true;
        }

        let stale: Vec<UserId> = self
            .remote_frames
            .keys()
            .filter(|uid| !light.remote_video_gens.contains_key(*uid))
            .cloned()
            .collect();
        for uid in stale {
            self.remote_frames.remove(&uid);
            self.last_remote_gens.remove(&uid);
            self.remote_canvas_refs.remove(&uid);
            changed = true;
        }

        for (uid, &gen_id) in &light.remote_video_gens {
            if self.last_remote_gens.get(uid).copied() != Some(gen_id) {
                self.last_remote_gens.insert(uid.clone(), gen_id);
                if let Some(frame) = data_source.remote_video_frame(uid) {
                    self.remote_frames.insert(uid.clone(), frame);
                    self.remote_canvas_refs.entry(uid.clone()).or_default();
                    changed = true;
                }
            }
        }

        self.active_call = Some(light.snapshot);
        changed
    }
}

fn css_rgba(c: RgbaColor) -> String {
    let alpha = c.a as f32 / 255.0;
    format!("rgba({}, {}, {}, {:.3})", c.r, c.g, c.b, alpha)
}

fn blit_rgb_to_canvas(canvas: &HtmlCanvasElement, frame: &VideoFrame) {
    if !frame.is_valid() {
        return;
    }
    canvas.set_width(frame.width as u32);
    canvas.set_height(frame.height as u32);
    let Ok(Some(ctx_val)) = canvas.get_context("2d") else {
        return;
    };
    let Ok(ctx) = ctx_val.dyn_into::<CanvasRenderingContext2d>() else {
        return;
    };
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for chunk in frame.rgb.chunks_exact(3) {
        rgba.push(chunk[0]);
        rgba.push(chunk[1]);
        rgba.push(chunk[2]);
        rgba.push(255);
    }
    if let Ok(img) = ImageData::new_with_u8_clamped_array_and_sh(
        Clamped(rgba.as_slice()),
        frame.width as u32,
        frame.height as u32,
    ) {
        let _ = ctx.put_image_data(&img, 0.0, 0.0);
    }
}
