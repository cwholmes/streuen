use std::path::PathBuf;

pub use streuen_chat::runtime::{ProjectConfig, RotatingFileWriter};

pub fn theme_config_path(config: &ProjectConfig) -> PathBuf {
    config.data_dir().join("gui_theme.json")
}

pub fn initialize_logging(config: &ProjectConfig) -> color_eyre::Result<()> {
    streuen_chat::runtime::initialize_file_logging(config, "streuen_chat_gui.log")?;
    Ok(())
}
