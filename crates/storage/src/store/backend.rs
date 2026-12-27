#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(not(target_arch = "wasm32"))]
use zeroize::{Zeroize, ZeroizeOnDrop};

#[cfg(not(target_arch = "wasm32"))]
use crate::crypto::EncryptedAtRestEnvelope;
use crate::error::StorageError;

use super::LocalNodeState;

/// Pluggable persistence backend (`FileStorage` on native, `MemoryStorage` in tests/WASM).
pub trait StorageBackend: Send + Sync {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError>;
    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError>;
}

/// In-memory persistence backend (suitable for tests and WASM sessions).
#[derive(Default)]
pub struct MemoryStorage {
    state: Mutex<Option<LocalNodeState>>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }
}

impl StorageBackend for MemoryStorage {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.clone())
    }

    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(state.clone());
        Ok(())
    }
}

/// Atomic filesystem storage backend for native platforms with optional **Argon2id + AES-256-GCM**
/// encryption at rest (controlled via `STREUEN_PASSPHRASE` or `FileStorage::with_passphrase`)
/// and restrictive `0o600` file permissions on Unix.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct FileStorage {
    #[zeroize(skip)]
    path: PathBuf,
    passphrase: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileStorage {
    /// Construct a `FileStorage` backed by `<data_dir>/streuen_state.json`, enabling at-rest
    /// encryption automatically when `STREUEN_PASSPHRASE` is non-empty.
    pub fn new(data_dir: &Path) -> Self {
        let passphrase = std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty());
        Self {
            path: data_dir.join("streuen_state.json"),
            passphrase,
        }
    }

    /// Construct a `FileStorage` with an explicit encryption passphrase.
    pub fn with_passphrase(data_dir: &Path, passphrase: String) -> Self {
        Self {
            path: data_dir.join("streuen_state.json"),
            passphrase: Some(passphrase),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_encrypted_at_rest(&self) -> bool {
        self.passphrase.is_some()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn restrict_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StorageBackend for FileStorage {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError> {
        if !self.path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read(&self.path)?;
        let json_bytes = if let Ok(env) = serde_json::from_slice::<EncryptedAtRestEnvelope>(&raw) {
            let pass = self.passphrase.as_deref().ok_or_else(|| {
                StorageError::Crypto(
                    "state file is encrypted; set STREUEN_PASSPHRASE to unlock".into(),
                )
            })?;
            env.decrypt(pass)?
        } else {
            raw
        };
        let state: LocalNodeState = serde_json::from_slice(&json_bytes)?;
        state.identity_chain.verify()?;
        Ok(Some(state))
    }

    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json_bytes = serde_json::to_vec_pretty(state)?;
        let out_bytes = if let Some(pass) = self.passphrase.as_deref() {
            let envelope = EncryptedAtRestEnvelope::encrypt(&json_bytes, pass)?;
            serde_json::to_vec_pretty(&envelope)?
        } else {
            json_bytes
        };
        let tmp_path = self.path.with_extension("json.tmp");
        std::fs::write(&tmp_path, out_bytes)?;
        restrict_permissions(&tmp_path);
        std::fs::rename(&tmp_path, &self.path)?;
        restrict_permissions(&self.path);
        Ok(())
    }
}
