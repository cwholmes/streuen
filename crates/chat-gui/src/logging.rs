use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_error::ErrorLayer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::config::ProjectConfig;

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_MAX_LOG_FILES: usize = 5;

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
        if self.current_size > 0 && self.current_size.saturating_add(buf.len() as u64) > self.max_bytes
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

pub struct RotatingWriterGuard {
    inner: Arc<Mutex<RotatingFileInner>>,
}

impl Write for RotatingWriterGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.inner.lock().unwrap();
        guard.write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self.inner.lock().unwrap();
        guard.flush_file()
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

pub fn initialize_logging(proj_config: &ProjectConfig) -> color_eyre::Result<()> {
    let log_path = proj_config.data_dir().join("streuen_chat_gui.log");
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

    tracing_subscriber::registry()
        .with(file_subscriber)
        .with(ErrorLayer::default())
        .init();

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn rotating_writer_caps_backups() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("streuen_gui_log_test_{nanos}"));
        let log_path = dir.join("streuen_chat_gui.log");

        let writer = RotatingFileWriter::new(&log_path, 20, 3).unwrap();
        let mut w = writer.make_writer();
        for i in 0..6 {
            writeln!(w, "line-{i:02}-payload").unwrap();
        }
        w.flush().unwrap();

        assert!(log_path.exists());
        assert!(dir.join("streuen_chat_gui.log.1").exists());
        assert!(dir.join("streuen_chat_gui.log.2").exists());
        assert!(!dir.join("streuen_chat_gui.log.3").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
