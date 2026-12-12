use streuen_chat_cli::app::App;
use streuen_chat_cli::{config, logging};

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;

    let project_config = config::ProjectConfig::new()?;
    logging::initialize_logging(&project_config)?;

    let terminal = ratatui::init();
    let result = App::new(&project_config)?.run(terminal).await;
    ratatui::restore();

    result
}
