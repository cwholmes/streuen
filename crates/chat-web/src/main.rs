#[cfg(all(target_arch = "wasm32", feature = "yew-ui"))]
fn main() {
    tracing_wasm::set_as_global_default();
    yew::Renderer::<streuen_chat_web::app::App>::new().render();
}

#[cfg(all(target_arch = "wasm32", feature = "gpui-ui"))]
fn main() {
    streuen_chat_web::gpui_app::run();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    println!(
        "streuen-chat-web targets wasm32-unknown-unknown.\n\
         - Yew WASM UI (default):  cargo build --target wasm32-unknown-unknown -p streuen-chat-web\n\
         - GPUI WASM UI:           cargo build --target wasm32-unknown-unknown -p streuen-chat-web --no-default-features --features gpui-ui"
    );
}
