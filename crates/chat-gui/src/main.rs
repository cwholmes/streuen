use std::sync::Arc;

use gpui::{
    App, Application, Bounds, Focusable, TitlebarOptions, WindowBounds, WindowOptions, prelude::*,
    px, size,
};
use streuen_chat_gui::{
    app::{StreuenApp, bind_app_keys},
    config::ProjectConfig,
    logging,
    text_input::bind_text_input_keys,
};

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;

    let project_config = Arc::new(ProjectConfig::new()?);
    logging::initialize_logging(&project_config)?;

    let tokio_rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    Application::new().run(move |cx: &mut App| {
        bind_app_keys(cx);
        bind_text_input_keys(cx);

        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
        let cfg = Arc::clone(&project_config);
        let rt = Arc::clone(&tokio_rt);

        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(840.0), px(560.0))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Streuen".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let entity = cx.new(|cx| {
                        StreuenApp::new(&cfg, Arc::clone(&rt), cx)
                            .expect("Failed to initialize Streuen P2P chat app")
                    });
                    let focus = entity.read(cx).focus_handle(cx);
                    window.focus(&focus);
                    entity
                },
            )
            .expect("Failed to open Streuen window");

        let _ = window;
        cx.activate(true);
    });

    Ok(())
}
