#[cfg(not(target_arch = "wasm32"))]
fn main() -> color_eyre::Result<()> {
    use std::sync::Arc;

    use gpui::{
        App, Bounds, Focusable, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
    };
    use streuen_chat_gui::{
        app::{StreuenApp, bind_app_keys},
        config::{ProjectConfig, initialize_logging},
        text_input::bind_text_input_keys,
    };

    color_eyre::install()?;

    let project_config = Arc::new(ProjectConfig::new()?);
    initialize_logging(&project_config)?;

    let tokio_rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    gpui_platform::application().run(move |cx: &mut App| {
        bind_app_keys(cx);
        bind_text_input_keys(cx);
        streuen_call_ui::gpui::bind_call_window_keys(cx);

        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
        let cfg = Arc::clone(&project_config);
        let rt = Arc::clone(&tokio_rt);

        let opening = cx.open_window(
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
                window.focus(&focus, cx);
                entity
            },
        );

        cx.spawn(async move |cx| {
            if let Err(err) = opening.await {
                tracing::error!("Failed to open Streuen window: {err}");
                cx.update(|cx| cx.quit());
            } else {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });

    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    streuen_chat_gui::web::run_web_app();
}
