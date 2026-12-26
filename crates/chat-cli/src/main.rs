use streuen_chat_cli::app::App;
use streuen_chat_cli::{config, logging};

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;

    let project_config = config::ProjectConfig::new()?;
    logging::initialize_logging(&project_config)?;

    let (window_host, window_backend) = streuen_call_ui::gpui::create_standalone_host();
    let window_host = window_host.with_on_quit(|| {
        let _ = ratatui::try_restore();
    });

    let cli_handle = std::thread::Builder::new()
        .name("streuen-cli".into())
        .spawn(move || -> color_eyre::Result<()> {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;

            let cli_backend = window_backend.clone();
            let result = rt.block_on(async move {
                let terminal = ratatui::init();
                App::with_call_window_backend(&project_config, cli_backend)?
                    .run(terminal)
                    .await
            });

            // Always restore the terminal BEFORE signaling the GPUI host to quit,
            // because macOS AppKit termination exits the process directly.
            ratatui::restore();
            window_backend.shutdown();
            result
        })?;

    // Runs on the OS main thread; lazily initializes GPUI only when a call is popped out.
    window_host.run();

    match cli_handle.join() {
        Ok(res) => res,
        Err(_) => Err(color_eyre::eyre::eyre!("CLI worker thread panicked")),
    }
}
