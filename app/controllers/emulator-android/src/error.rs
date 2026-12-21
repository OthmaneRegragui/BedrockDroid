//! Errors reported by the Android Emulator backend.

use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EmulatorError {
    #[error(
        "Android Emulator was not found under the project SDK. Run `bdctl emulator install` first. Searched: {searched}"
    )]
    NotFound { searched: String },

    #[error("invalid Android Emulator manifest at {path}: {details}")]
    Manifest { path: PathBuf, details: String },

    #[error("could not probe Android Emulator at {path}: {details}")]
    Probe { path: PathBuf, details: String },

    #[error("invalid Android Emulator configuration: {0}")]
    Invalid(String),

    #[error("the AVD `{name}` already exists at {path}; pass --force to replace it")]
    AvdExists { name: String, path: PathBuf },

    #[error("the AVD `{name}` was not found under {root}")]
    AvdNotFound { name: String, root: PathBuf },

    #[error("the installed system image is not usable: {0}")]
    Image(String),

    #[error("Android Emulator exited before boot completed ({status}); see {log}{details}")]
    EarlyExit {
        status: String,
        log: PathBuf,
        details: String,
    },

    #[error(
        "Android Emulator did not finish booting `{serial}` within {timeout_secs}s; see {log}{details}"
    )]
    BootTimeout {
        serial: String,
        timeout_secs: u64,
        log: PathBuf,
        details: String,
    },

    #[error(
        "Android device `{serial}` reported state `{state}` before boot completed; see {log}{details}"
    )]
    DeviceNotReady {
        serial: String,
        state: String,
        log: PathBuf,
        details: String,
    },

    #[error("could not start the Android Emulator: {0}")]
    Process(String),

    #[error("could not control the Android Emulator window: {0}")]
    Window(String),

    #[error("display resolution error: {0}")]
    Display(String),

    #[error(
        "scrcpy was not found in the project runtime or on PATH; Play downloads it on first use, or install it with `sudo dnf install scrcpy`"
    )]
    ScrcpyMissing,

    #[error("could not probe scrcpy at {path}: {details}")]
    ScrcpyProbe { path: PathBuf, details: String },

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error(transparent)]
    Home(#[from] bd_home::HomeError),

    #[error(transparent)]
    Adb(#[from] android_adb::AdbError),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl EmulatorError {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}
