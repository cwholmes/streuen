//! Shared native client runtime helpers: local data directory resolution and
//! size-bounded rotating file logging.
//!
//! Enabled via the optional `client-runtime` Cargo feature on native targets and shared
//! by `streuen-chat-cli` and `streuen-chat-gui`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use directories::ProjectDirs;
use tracing_error::ErrorLayer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

/// Default maximum size of each log file before rotating (5 MiB).
pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Default maximum total number of log files kept on disk (active file + rotated backups).
/// With 5 MiB × 5 files, total log disk usage is bounded to ~25 MiB.
pub const DEFAULT_MAX_LOG_FILES: usize = 5;

/// Resolved local application data directory shared across native Streuen clients.
///
/// Resolution priority:
/// 1. `STREUEN_CHAT_DATA` environment variable (if set and non-empty).
/// 2. Platform local app data directory (`com.github.streuen-chat`).
/// 3. Fallback `./.data/streuen-chat`.
#[derive(Clone, Debug)]
pub struct ProjectConfig {
    data_dir: PathBuf,
}

impl ProjectConfig {
    /// Resolve and create the local data directory.
    pub fn new() -> io::Result<Self> {
        let data_dir = resolve_data_dir();
        fs::create_dir_all(&data_dir)?;
        Ok(Self { data_dir })
    }

    /// Return the resolved data directory path.
    pub fn data_dir(&self) -> &Path {
        self.data_dir.as_path()
    }

    /// Return the path to a named file inside the data directory (e.g. `gui_theme.json`).
    pub fn file_path(&self, filename: &str) -> PathBuf {
        self.data_dir.join(filename)
    }
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("STREUEN_CHAT_DATA")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }
    if let Some(proj_dirs) = ProjectDirs::from("com", "github", "streuen-chat") {
        return proj_dirs.data_local_dir().to_path_buf();
    }
    PathBuf::from(".").join(".data").join("streuen-chat")
}

struct RotatingFileInner {
    base_path: PathBuf,
    max_bytes: u64,
    max_files: usize,
    file: File,
    current_size: u64,
}

impl RotatingFileInner {
    fn open(base_path: PathBuf, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        if let Some(parent) = base_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let max_bytes = max_bytes.max(1);
        let max_files = max_files.max(1);

        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&base_path)?;
        let current_size = file.metadata()?.len();

        let mut inner = Self {
            base_path,
            max_bytes,
            max_files,
            file,
            current_size,
        };
        if inner.current_size >= inner.max_bytes {
            inner.rotate()?;
        }
        Ok(inner)
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        let mut os = self.base_path.as_os_str().to_os_string();
        os.push(format!(".{index}"));
        PathBuf::from(os)
    }

    fn rotate(&mut self) -> io::Result<()> {
        let _ = self.file.flush();

        let max_backups = self.max_files.saturating_sub(1);
        if max_backups == 0 {
            self.file = File::create(&self.base_path)?;
            self.current_size = 0;
            return Ok(());
        }

        let oldest = self.backup_path(max_backups);
        if oldest.exists() {
            let _ = fs::remove_file(&oldest);
        }

        for i in (2..=max_backups).rev() {
            let src = self.backup_path(i - 1);
            let dst = self.backup_path(i);
            if src.exists() {
                fs::rename(&src, &dst)?;
            }
        }

        if self.base_path.exists() {
            let first_backup = self.backup_path(1);
            fs::rename(&self.base_path, &first_backup)?;
        }

        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.base_path)?;
        self.current_size = 0;
        Ok(())
    }

    fn write_bytes(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.current_size > 0
            && self.current_size.saturating_add(buf.len() as u64) > self.max_bytes
        {
            self.rotate()?;
        }
        let written = self.file.write(buf)?;
        self.current_size = self.current_size.saturating_add(written as u64);
        if self.current_size >= self.max_bytes {
            self.rotate()?;
        }
        Ok(written)
    }

    fn flush_file(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Thread-safe, size-bounded rotating file writer compatible with `tracing_subscriber`.
#[derive(Clone)]
pub struct RotatingFileWriter {
    inner: Arc<Mutex<RotatingFileInner>>,
}

impl RotatingFileWriter {
    pub fn new(base_path: impl AsRef<Path>, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        let inner = RotatingFileInner::open(base_path.as_ref().to_path_buf(), max_bytes, max_files)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(inner)),
        })
    }

    /// Create a `RotatingFileWriter` configured via `STREUEN_LOG_MAX_BYTES` and
    /// `STREUEN_LOG_MAX_FILES` (falling back to [`DEFAULT_MAX_LOG_BYTES`] and
    /// [`DEFAULT_MAX_LOG_FILES`]).
    pub fn from_env(base_path: impl AsRef<Path>) -> io::Result<Self> {
        let max_bytes = std::env::var("STREUEN_LOG_MAX_BYTES")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_LOG_BYTES);

        let max_files = std::env::var("STREUEN_LOG_MAX_FILES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_LOG_FILES);

        Self::new(base_path, max_bytes, max_files)
    }
}

/// Write handle returned per tracing event by `MakeWriter`.
pub struct RotatingWriterGuard {
    inner: Arc<Mutex<RotatingFileInner>>,
}

impl Write for RotatingWriterGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .flush_file()
    }
}

impl<'a> MakeWriter<'a> for RotatingFileWriter {
    type Writer = RotatingWriterGuard;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingWriterGuard {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Initialize global `tracing` file logging with size-based log rotation inside `proj_config.data_dir()`.
pub fn initialize_file_logging(proj_config: &ProjectConfig, log_filename: &str) -> io::Result<()> {
    let log_path = proj_config.file_path(log_filename);
    let writer = RotatingFileWriter::from_env(log_path)?;

    let env_filter = tracing_subscriber::EnvFilter::builder()
        .with_default_directive(tracing_subscriber::filter::LevelFilter::INFO.into())
        .from_env_lossy();

    let file_subscriber = tracing_subscriber::fmt::layer()
        .with_file(true)
        .with_line_number(true)
        .with_writer(writer)
        .with_target(false)
        .with_ansi(false)
        .with_filter(env_filter);

    let _ = tracing_subscriber::registry()
        .with(file_subscriber)
        .with(ErrorLayer::default())
        .try_init();

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn unique_test_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("streuen_log_test_{label}_{nanos}"))
    }

    #[test]
    fn rotates_and_caps_backup_files() {
        let dir = unique_test_dir("cap");
        let log_path = dir.join("streuen_chat.log");

        let writer = RotatingFileWriter::new(&log_path, 20, 3).unwrap();
        let mut w = writer.make_writer();

        for i in 0..6 {
            writeln!(w, "line-{i:02}-payload").unwrap();
        }
        w.flush().unwrap();

        assert!(log_path.exists());
        assert!(dir.join("streuen_chat.log.1").exists());
        assert!(dir.join("streuen_chat.log.2").exists());
        assert!(!dir.join("streuen_chat.log.3").exists());

        assert_eq!(fs::read_to_string(&log_path).unwrap(), "line-05-payload\n");
        assert_eq!(
            fs::read_to_string(dir.join("streuen_chat.log.1")).unwrap(),
            "line-04-payload\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("streuen_chat.log.2")).unwrap(),
            "line-03-payload\n"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_file_mode_truncates_in_place() {
        let dir = unique_test_dir("single");
        let log_path = dir.join("streuen_chat.log");

        let writer = RotatingFileWriter::new(&log_path, 20, 1).unwrap();
        let mut w = writer.make_writer();

        writeln!(w, "first-message-1").unwrap();
        writeln!(w, "second-message2").unwrap();
        w.flush().unwrap();

        assert!(log_path.exists());
        assert!(!dir.join("streuen_chat.log.1").exists());
        assert_eq!(fs::read_to_string(&log_path).unwrap(), "second-message2\n");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_size_tracking_across_reopen() {
        let dir = unique_test_dir("reopen");
        let log_path = dir.join("streuen_chat.log");

        {
            let writer = RotatingFileWriter::new(&log_path, 25, 3).unwrap();
            let mut w = writer.make_writer();
            writeln!(w, "hello-session-1").unwrap();
            w.flush().unwrap();
        }

        {
            let writer = RotatingFileWriter::new(&log_path, 25, 3).unwrap();
            let mut w = writer.make_writer();
            writeln!(w, "hello-session-2").unwrap();
            w.flush().unwrap();
        }

        assert_eq!(fs::read_to_string(&log_path).unwrap(), "hello-session-2\n");
        assert_eq!(
            fs::read_to_string(dir.join("streuen_chat.log.1")).unwrap(),
            "hello-session-1\n"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
