//! Native and WebAssembly GPUI implementation of [`crate::CallWindowBackend`].
//!
//! Supports three integration modes sharing the exact same [`GpuiCallWindowView`]:
//! - [`GpuiEmbeddedBackend`] (native): opens a secondary OS window inside an already-running
//!   `gpui::Application` (used by native `streuen-chat-gui`).
//! - [`GpuiStandaloneHost`] + [`GpuiStandaloneBackend`] (native): runs on the OS main thread of a
//!   non-GPUI process (such as `streuen-chat-cli`) and lazily starts GPUI only on first pop-out.
//! - [`GpuiOverlayBackend`] (native & `wasm32`): hosts [`GpuiCallWindowView`] inside a floating
//!   in-window overlay slot for single-window environments such as `gpui_platform_web` on WASM.

mod chrome;
pub mod icons;
#[cfg(not(target_arch = "wasm32"))]
pub mod screen_window;
mod stage;
pub mod video;
pub mod view;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedSender};
use gpui::{App, Entity, Focusable, KeyBinding, Window, actions, prelude::*};

#[cfg(not(target_arch = "wasm32"))]
use futures::StreamExt;
#[cfg(not(target_arch = "wasm32"))]
use futures_channel::mpsc::UnboundedReceiver;
#[cfg(not(target_arch = "wasm32"))]
use gpui::{Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

use crate::{
    CallCommandSink, CallDataSource, CallWindowBackend, CallWindowConfig, CallWindowError,
    CallWindowHandle, CallWindowTheme,
};

#[cfg(not(target_arch = "wasm32"))]
pub use screen_window::{
    GpuiScreenShareEmbeddedBackend, GpuiScreenShareWindowView, bind_screen_window_keys,
};
pub use video::{GpuiVideoTextureCache, video_frame_to_render_image};
pub use view::GpuiCallWindowView;

use view::GpuiCallWindowInit;

actions!(
    streuen_call_window,
    [
        CallWindowToggleMute,
        CallWindowToggleDeafen,
        CallWindowToggleVideo,
        CallWindowToggleFullscreen,
        CallWindowDrop,
        CallWindowDock,
    ]
);

pub const CALL_WINDOW_KEY_CONTEXT: &str = "StreuenCallWindow";

/// Register keyboard shortcuts scoped to popped-out GPUI call windows (and dedicated screen-share windows).
pub fn bind_call_window_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-u", CallWindowToggleMute, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new("u", CallWindowToggleMute, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-f",
            CallWindowToggleDeafen,
            Some(CALL_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new("f", CallWindowToggleDeafen, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-shift-v",
            CallWindowToggleVideo,
            Some(CALL_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "ctrl-v",
            CallWindowToggleVideo,
            Some(CALL_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new("v", CallWindowToggleVideo, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-shift-f",
            CallWindowToggleFullscreen,
            Some(CALL_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "cmd-ctrl-f",
            CallWindowToggleFullscreen,
            Some(CALL_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new("ctrl-x", CallWindowDrop, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new("cmd-w", CallWindowDock, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new("ctrl-w", CallWindowDock, Some(CALL_WINDOW_KEY_CONTEXT)),
        KeyBinding::new("escape", CallWindowDock, Some(CALL_WINDOW_KEY_CONTEXT)),
    ]);
    #[cfg(not(target_arch = "wasm32"))]
    bind_screen_window_keys(cx);
}

pub(crate) enum WindowControlMsg {
    Focus,
    SetTheme(CallWindowTheme),
    Close,
}

/// Thread-safe handle to an active GPUI call window or floating call overlay.
pub struct GpuiCallWindowHandle {
    is_open: Arc<AtomicBool>,
    control_tx: UnboundedSender<WindowControlMsg>,
}

impl CallWindowHandle for GpuiCallWindowHandle {
    fn is_open(&self) -> bool {
        self.is_open.load(Ordering::SeqCst)
    }

    fn focus(&self) {
        if self.is_open() {
            let _ = self.control_tx.unbounded_send(WindowControlMsg::Focus);
        }
    }

    fn set_theme(&self, theme: CallWindowTheme) {
        if self.is_open() {
            let _ = self
                .control_tx
                .unbounded_send(WindowControlMsg::SetTheme(theme));
        }
    }

    fn close(&self) {
        if self.is_open.swap(false, Ordering::SeqCst) {
            let _ = self.control_tx.unbounded_send(WindowControlMsg::Close);
        }
    }
}

/// Single-window [`CallWindowBackend`] hosting [`GpuiCallWindowView`] as an in-window overlay.
///
/// Designed for `wasm32` (`gpui_platform_web`), where browsers expose one document-owned canvas
/// window, and also usable anywhere an embedded floating call dialog is preferred.
#[derive(Default)]
pub struct GpuiOverlayBackend {
    active_entity: Option<(Arc<AtomicBool>, Entity<GpuiCallWindowView>)>,
}

impl GpuiOverlayBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the currently active overlay [`GpuiCallWindowView`] entity if open.
    pub fn active_view(&self) -> Option<Entity<GpuiCallWindowView>> {
        let (is_open, entity) = self.active_entity.as_ref()?;
        is_open.load(Ordering::SeqCst).then(|| entity.clone())
    }

    /// Clear any closed overlay reference.
    pub fn clear_if_closed(&mut self) {
        if let Some((is_open, _)) = &self.active_entity
            && !is_open.load(Ordering::SeqCst)
        {
            self.active_entity = None;
        }
    }
}

impl CallWindowBackend for GpuiOverlayBackend {
    type Context<'a> = (&'a mut Window, &'a mut App);

    fn open_call_window(
        &mut self,
        (window, cx): (&mut Window, &mut App),
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        let is_open = Arc::new(AtomicBool::new(true));
        let (control_tx, control_rx) = mpsc::unbounded();

        let entity_open = is_open.clone();
        let entity = cx.new(|cx| {
            GpuiCallWindowView::new(
                window,
                cx,
                GpuiCallWindowInit {
                    data_source,
                    commands,
                    theme: config.theme,
                    dock_button_label: config.dock_button_label,
                    is_open: entity_open,
                    control_rx,
                    close_removes_os_window: false,
                },
            )
        });
        let focus = entity.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.active_entity = Some((is_open.clone(), entity));

        Ok(Box::new(GpuiCallWindowHandle {
            is_open,
            control_tx,
        }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct OpenWindowRequest {
    config: CallWindowConfig,
    data_source: Arc<dyn CallDataSource>,
    commands: Arc<dyn CallCommandSink>,
    is_open: Arc<AtomicBool>,
    control_rx: UnboundedReceiver<WindowControlMsg>,
}

#[cfg(not(target_arch = "wasm32"))]
fn open_gpui_window(cx: &mut App, req: OpenWindowRequest) {
    let bounds = Bounds::centered(
        None,
        size(px(req.config.initial_width), px(req.config.initial_height)),
        cx,
    );
    let min_size = size(px(req.config.min_width), px(req.config.min_height));
    let title = req.config.title;
    let is_open_err = req.is_open.clone();
    let init = GpuiCallWindowInit {
        data_source: req.data_source,
        commands: req.commands,
        theme: req.config.theme,
        dock_button_label: req.config.dock_button_label,
        is_open: req.is_open,
        control_rx: req.control_rx,
        close_removes_os_window: true,
    };

    let open_task = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(min_size),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            let entity = cx.new(|cx| GpuiCallWindowView::new(window, cx, init));
            let focus = entity.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            entity
        },
    );

    cx.spawn(async move |cx| match open_task.await {
        Ok(_) => {
            cx.update(|cx| cx.activate(true));
        }
        Err(err) => {
            is_open_err.store(false, Ordering::SeqCst);
            tracing::error!("Failed to open popped-out GPUI call window: {err}");
        }
    })
    .detach();
}

/// Native [`CallWindowBackend`] for applications that ALREADY own a running `gpui::Application`
/// (such as desktop `streuen-chat-gui`).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct GpuiEmbeddedBackend;

#[cfg(not(target_arch = "wasm32"))]
impl GpuiEmbeddedBackend {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl CallWindowBackend for GpuiEmbeddedBackend {
    type Context<'a> = &'a mut App;

    fn open_call_window(
        &mut self,
        cx: &mut App,
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        let is_open = Arc::new(AtomicBool::new(true));
        let (control_tx, control_rx) = mpsc::unbounded();

        open_gpui_window(
            cx,
            OpenWindowRequest {
                config,
                data_source,
                commands,
                is_open: is_open.clone(),
                control_rx,
            },
        );

        Ok(Box::new(GpuiCallWindowHandle {
            is_open,
            control_tx,
        }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum HostRequest {
    Open(OpenWindowRequest),
    Shutdown,
}

/// Main-thread host for lazily running a `gpui::Application` on demand from a non-GPUI process
/// (such as `streuen-chat-cli`).
///
/// On macOS, AppKit/GPUI requires the GUI event loop to execute on the OS main thread.
/// [`GpuiStandaloneHost::run`] waits quietly on the main thread until the first pop-out request
/// arrives; if the user never pops out a call, GPUI is never initialized at all.
#[cfg(not(target_arch = "wasm32"))]
pub struct GpuiStandaloneHost {
    rx: UnboundedReceiver<HostRequest>,
    on_quit: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl GpuiStandaloneHost {
    /// Register a cleanup hook invoked if the OS/GPUI terminates the app directly (e.g., `Cmd+Q`
    /// from the menu bar) so terminal apps can safely restore raw mode.
    pub fn with_on_quit(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_quit = Some(Arc::new(hook));
        self
    }

    /// Block the OS main thread, servicing pop-out call window requests until shutdown.
    pub fn run(mut self) {
        // Wait for the first request without starting GPUI/AppKit yet.
        let first_open = match futures::executor::block_on(self.rx.next()) {
            Some(HostRequest::Open(req)) => req,
            Some(HostRequest::Shutdown) | None => return,
        };

        let mut remaining_rx = self.rx;
        let on_quit = self.on_quit;

        gpui_platform::application().run(move |cx: &mut App| {
            bind_call_window_keys(cx);
            cx.bind_keys([KeyBinding::new(
                "cmd-q",
                CallWindowDock,
                Some(CALL_WINDOW_KEY_CONTEXT),
            )]);

            if let Some(hook) = on_quit {
                cx.on_app_quit(move |_| {
                    hook();
                    async {}
                })
                .detach();
            }

            open_gpui_window(cx, first_open);

            cx.spawn(async move |cx| {
                while let Some(req) = remaining_rx.next().await {
                    match req {
                        HostRequest::Open(open_req) => {
                            cx.update(|cx| open_gpui_window(cx, open_req));
                        }
                        HostRequest::Shutdown => {
                            cx.update(|cx| cx.quit());
                            break;
                        }
                    }
                }
            })
            .detach();
        });
    }
}

/// Thread-safe [`CallWindowBackend`] client paired with [`GpuiStandaloneHost`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct GpuiStandaloneBackend {
    tx: UnboundedSender<HostRequest>,
}

#[cfg(not(target_arch = "wasm32"))]
impl GpuiStandaloneBackend {
    /// Signal the main-thread [`GpuiStandaloneHost`] to shut down cleanly.
    pub fn shutdown(&self) {
        let _ = self.tx.unbounded_send(HostRequest::Shutdown);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl CallWindowBackend for GpuiStandaloneBackend {
    type Context<'a> = ();

    fn open_call_window(
        &mut self,
        _cx: (),
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        let is_open = Arc::new(AtomicBool::new(true));
        let (control_tx, control_rx) = mpsc::unbounded();

        self.tx
            .unbounded_send(HostRequest::Open(OpenWindowRequest {
                config,
                data_source,
                commands,
                is_open: is_open.clone(),
                control_rx,
            }))
            .map_err(|_| {
                is_open.store(false, Ordering::SeqCst);
                CallWindowError::BackendUnavailable("GPUI window host is not running".into())
            })?;

        Ok(Box::new(GpuiCallWindowHandle {
            is_open,
            control_tx,
        }))
    }
}

/// Create a paired main-thread [`GpuiStandaloneHost`] and worker-thread [`GpuiStandaloneBackend`].
#[cfg(not(target_arch = "wasm32"))]
pub fn create_standalone_host() -> (GpuiStandaloneHost, GpuiStandaloneBackend) {
    let (tx, rx) = mpsc::unbounded();
    (
        GpuiStandaloneHost { rx, on_quit: None },
        GpuiStandaloneBackend { tx },
    )
}
