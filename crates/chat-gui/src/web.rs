//! Browser WebAssembly entry point for `streuen-chat-gui`.

use std::borrow::Cow;

use gpui::{App, Focusable, WindowOptions, prelude::*};
pub use streuen_chat::media::web::{enumerate_browser_devices, play_mulaw_audio_frame};

use crate::{
    app::{StreuenApp, bind_app_keys},
    text_input::bind_text_input_keys,
};

/// Bundled SIL-OFL sans-serif UI font for `gpui_platform_web` (which starts with an empty font DB;
/// emojis and symbols automatically fall back via browser 2D Canvas).
const WEB_UI_FONT_INTER: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");

/// Launch the full `StreuenApp` GPUI interface inside the browser using WebGPU / WebGL2.
pub fn run_web_app() {
    tracing_wasm::set_as_global_default();
    gpui_platform::web_init();

    gpui_platform::single_threaded_web().run(|cx: &mut App| {
        if let Err(err) = cx
            .text_system()
            .add_fonts(vec![Cow::Borrowed(WEB_UI_FONT_INTER)])
        {
            tracing::warn!("Failed to register bundled Inter web font: {err}");
        }

        bind_app_keys(cx);
        bind_text_input_keys(cx);
        streuen_call_ui::gpui::bind_call_window_keys(cx);

        let opening = cx.open_window(WindowOptions::default(), |window, cx| {
            let entity = cx.new(StreuenApp::new_web);
            let focus = entity.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            entity
        });

        cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                tracing::error!("Failed to open GPUI web window: {err}");
            } else {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
}
