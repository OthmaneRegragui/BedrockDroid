//! QEMU discovery and process lifecycle.
//!
//! This crate owns all QEMU command-line construction and QMP handling. No
//! argument is ever passed through a shell.

mod qmp;
mod version;
mod vm;

pub use qmp::QmpEndpoint;
pub use version::{
    QemuInstallation, QemuInvocation, QemuRuntimeManifest, QemuVersion, discover_in,
    probe_invocation, probe_path,
};
pub use vm::{QemuVm, RunPaths, RunSummary, build_qemu_args};

use emulator_api::SpecError;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum QemuError {
    #[error(
        "QEMU was not found in the project runtime. Run `bdctl runtime provision qemu` or `bdctl runtime import`. Searched: {searched}"
    )]
    NotFound { searched: String },

    #[error("invalid QEMU runtime manifest {path}: {details}")]
    Manifest { path: PathBuf, details: String },

    #[error(
        "QEMU runtime manifest path {path} is outside the project home {home}; refusing to execute it"
    )]
    UnsafeManifestPath { path: PathBuf, home: PathBuf },

    #[error("could not probe QEMU at {path}: {details}")]
    Probe { path: PathBuf, details: String },

    #[error(
        "QEMU does not support the requested accelerator `{requested}`; this build reports: {available:?}"
    )]
    UnsupportedAccel {
        requested: String,
        available: Vec<String>,
    },

    #[error(
        "QEMU does not support the requested display backend `{requested}`; this build reports: {available:?}"
    )]
    UnsupportedDisplay {
        requested: String,
        available: Vec<String>,
    },

    #[error("QEMU target `{target}` is not supported by this build of BedrockDroid")]
    UnsupportedTarget { target: String },

    #[error("QEMU exited before QMP became ready ({status}); see {stderr_log}{details}")]
    EarlyExit {
        status: String,
        stderr_log: PathBuf,
        details: String,
    },

    #[error("QEMU reached QMP but did not report a running state; observed {status}")]
    UnexpectedState { status: String },

    #[error(
        "QMP did not become ready at {endpoint} within {timeout_secs}s: {last_error}; see {stderr_log}"
    )]
    QmpUnavailable {
        endpoint: String,
        timeout_secs: u64,
        last_error: String,
        stderr_log: PathBuf,
    },

    #[error(
        "the disk image path is not valid UTF-8, which QEMU blockdev JSON cannot represent: {0}"
    )]
    NonUtf8Path(PathBuf),

    #[error("invalid VM specification: {0}")]
    Spec(#[from] SpecError),

    #[error("QMP protocol error: {0}")]
    Qmp(#[from] qmp::QmpError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
