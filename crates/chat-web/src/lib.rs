#[cfg(all(feature = "yew-ui", feature = "gpui-ui"))]
compile_error!(
    "Features `yew-ui` and `gpui-ui` are mutually exclusive. \
     Build with default features (`yew-ui`) or `--no-default-features --features gpui-ui`."
);

#[cfg(not(any(feature = "yew-ui", feature = "gpui-ui")))]
compile_error!(
    "Enable either `yew-ui` (default) or `gpui-ui` when building `streuen-chat-web`."
);

#[cfg(all(target_arch = "wasm32", feature = "yew-ui"))]
pub mod app;
#[cfg(all(target_arch = "wasm32", feature = "yew-ui"))]
mod chat;

#[cfg(all(target_arch = "wasm32", feature = "gpui-ui"))]
pub mod gpui_app {
    /// Launch the GPUI WebAssembly UI (WebGPU / WebGL2 canvas).
    pub fn run() {
        streuen_chat_gui::web::run_web_app();
    }
}
