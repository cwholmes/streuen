pub use streuen_chat::runtime::{
    DEFAULT_MAX_LOG_BYTES, DEFAULT_MAX_LOG_FILES, RotatingFileWriter,
};

use crate::config::ProjectConfig;

/// Initialize tracing file logging with size-based log rotation in the project data directory.
pub fn initialize_logging(proj_config: &ProjectConfig) -> color_eyre::Result<()> {
    streuen_chat::runtime::initialize_file_logging(proj_config, "streuen_chat.log")?;
    Ok(())
}
