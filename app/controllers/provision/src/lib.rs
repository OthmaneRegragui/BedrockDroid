//! Contained, hash-verified provisioning for BedrockDroid.
//!
//! Every artifact is downloaded into the project home, verified against the
//! size and checksum published by its official source, and extracted under
//! that same home. Nothing is installed system-wide.

pub mod adb;
pub mod android;
pub mod apkindex;
pub mod archive;
pub mod download;
pub mod emulator;
pub mod images;
pub mod qemu;
pub mod scrcpy;
pub mod xml;

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProvisionError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("download failed for {url}: {details}")]
    Download { url: String, details: String },

    #[error("size mismatch for {url}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        url: String,
        expected: u64,
        actual: u64,
    },

    #[error("SHA-1 mismatch for {url}: expected {expected}, got {actual}")]
    HashMismatch {
        url: String,
        expected: String,
        actual: String,
    },

    #[error("SHA-256 mismatch for {url}: expected {expected}, got {actual}")]
    Sha256Mismatch {
        url: String,
        expected: String,
        actual: String,
    },

    #[error("archive error at {path}: {details}")]
    Archive { path: PathBuf, details: String },

    #[error("unsupported operation: {0}")]
    Unsupported(String),

    #[error("refusing to overwrite existing {path}; pass --force to replace it")]
    Exists { path: PathBuf },

    #[error("component metadata error: {0}")]
    Metadata(String),

    #[error("repository error: {0}")]
    Repository(String),

    #[error(transparent)]
    Home(#[from] bd_home::HomeError),

    #[error(transparent)]
    Qemu(#[from] emulator_qemu::QemuError),

    #[error(transparent)]
    Emulator(#[from] emulator_android::EmulatorError),

    #[error(transparent)]
    Adb(#[from] android_adb::AdbError),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl ProvisionError {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Linux,
    Macos,
    Windows,
}

impl HostOs {
    #[must_use]
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else if cfg!(windows) {
            Some(Self::Windows)
        } else {
            None
        }
    }

    #[must_use]
    pub fn google_name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macosx",
            Self::Windows => "windows",
        }
    }
}

/// ABI used by official Android system images for the host architecture.
#[must_use]
pub fn host_android_abi() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x86_64"),
        "aarch64" => Some("arm64-v8a"),
        _ => None,
    }
}

#[must_use]
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub(crate) fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), ProvisionError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
    }
    let temporary = path.with_extension("json.part");
    let text = serde_json::to_vec_pretty(value)?;
    std::fs::write(&temporary, text).map_err(|source| ProvisionError::io(&temporary, source))?;
    std::fs::rename(&temporary, path).map_err(|source| ProvisionError::io(path, source))
}

pub(crate) fn remove_if_present(path: &Path) -> Result<(), ProvisionError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ProvisionError::io(path, source)),
    }
}

pub(crate) fn ensure_absent(path: &Path, force: bool) -> Result<(), ProvisionError> {
    if !path.exists() || force {
        return Ok(());
    }
    Err(ProvisionError::Exists {
        path: path.to_path_buf(),
    })
}

pub(crate) fn remove_tree_checked(home: &bd_home::Home, path: &Path) -> Result<(), ProvisionError> {
    let checked = home.ensure_inside(path, home.root())?;
    if checked == home.root() {
        return Err(ProvisionError::Metadata(
            "refusing to remove the project home itself".to_owned(),
        ));
    }
    match std::fs::remove_dir_all(&checked) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ProvisionError::io(&checked, source)),
    }
}
