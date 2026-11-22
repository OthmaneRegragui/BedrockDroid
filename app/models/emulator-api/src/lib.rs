//! Backend-neutral emulator types.
//!
//! The full lifecycle trait is intentionally not defined yet. Milestone 0 only
//! proves a concrete QEMU start/query/stop path; freezing a trait before the
//! Android display and ADB work is understood would be premature.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accel {
    Auto,
    Kvm,
    Whpx,
    Hvf,
    Tcg,
}

impl Accel {
    #[must_use]
    pub fn qemu_name(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Kvm => Some("kvm"),
            Self::Whpx => Some("whpx"),
            Self::Hvf => Some("hvf"),
            Self::Tcg => Some("tcg"),
        }
    }

    #[must_use]
    pub fn from_qemu_name(name: &str) -> Option<Self> {
        match name {
            "kvm" => Some(Self::Kvm),
            "whpx" => Some(Self::Whpx),
            "hvf" => Some(Self::Hvf),
            "tcg" => Some(Self::Tcg),
            _ => None,
        }
    }

    /// Hardware acceleration is required by default for the intended gaming
    /// use case. TCG remains available only as an explicit developer choice.
    #[must_use]
    pub fn is_hardware(self) -> bool {
        matches!(self, Self::Kvm | Self::Whpx | Self::Hvf)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskFormat {
    Raw,
    Qcow2,
}

impl DiskFormat {
    #[must_use]
    pub fn qemu_driver(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Qcow2 => "qcow2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    Headless,
    Gtk,
    Sdl,
}

impl DisplayMode {
    #[must_use]
    pub fn qemu_arg(self) -> &'static str {
        match self {
            Self::Headless => "none",
            Self::Gtk => "gtk",
            Self::Sdl => "sdl",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmSpec {
    pub name: String,
    pub disk_image: PathBuf,
    pub disk_format: DiskFormat,
    pub memory_mib: u32,
    pub vcpus: u8,
    pub accel: Accel,
    pub display: DisplayMode,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SpecError {
    #[error("VM name must be 1-64 characters of A-Z, a-z, 0-9, '.', '_' or '-'")]
    InvalidName,
    #[error("memory must be between 256 and 131072 MiB")]
    InvalidMemory,
    #[error("vCPU count must be between 1 and 64")]
    InvalidVcpus,
    #[error("disk image does not exist or is not a regular file: {0}")]
    MissingDisk(PathBuf),
    #[error("acceleration must be resolved before starting QEMU; `auto` is not a QEMU accelerator")]
    UnresolvedAccel,
}

impl VmSpec {
    /// Validates local invariants and the disk path. No network or QEMU access.
    pub fn validate(&self) -> Result<(), SpecError> {
        if self.name.is_empty()
            || self.name.len() > 64
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(SpecError::InvalidName);
        }
        if !(256..=131_072).contains(&self.memory_mib) {
            return Err(SpecError::InvalidMemory);
        }
        if !(1..=64).contains(&self.vcpus) {
            return Err(SpecError::InvalidVcpus);
        }
        if !self.disk_image.is_file() {
            return Err(SpecError::MissingDisk(self.disk_image.clone()));
        }
        if self.accel == Accel::Auto {
            return Err(SpecError::UnresolvedAccel);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VmState {
    Running,
    Paused,
    Shutdown,
    InternalError,
    GuestPanicked,
    Transitional,
    Unknown,
}

impl VmState {
    #[must_use]
    pub fn from_qmp(status: &str) -> Self {
        match status {
            "running" => Self::Running,
            "paused" | "suspended" => Self::Paused,
            "shutdown" => Self::Shutdown,
            "internal-error" => Self::InternalError,
            "guest-panicked" => Self::GuestPanicked,
            "prelaunch" | "inmigrate" | "postmigrate" | "finish-migrate" | "save-vm" | "colo" => {
                Self::Transitional
            }
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn valid_spec(path: PathBuf) -> VmSpec {
        VmSpec {
            name: "test-vm".to_owned(),
            disk_image: path,
            disk_format: DiskFormat::Raw,
            memory_mib: 1024,
            vcpus: 2,
            accel: Accel::Tcg,
            display: DisplayMode::Headless,
        }
    }

    fn temp_disk(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("bedrockdroid-spec-{}-{name}", std::process::id()));
        let mut file = std::fs::File::create(&path).expect("create temp disk");
        file.write_all(b"not a real disk").expect("write temp disk");
        path
    }

    #[test]
    fn accepts_valid_spec() {
        let path = temp_disk("valid.raw");
        let spec = valid_spec(path.clone());
        assert_eq!(spec.validate(), Ok(()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_path_traversal_in_name() {
        let path = temp_disk("name.raw");
        let mut spec = valid_spec(path.clone());
        spec.name = "../escape".to_owned();
        assert_eq!(spec.validate(), Err(SpecError::InvalidName));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_auto_accel_at_start() {
        let path = temp_disk("accel.raw");
        let mut spec = valid_spec(path.clone());
        spec.accel = Accel::Auto;
        assert_eq!(spec.validate(), Err(SpecError::UnresolvedAccel));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_missing_disk() {
        let mut spec = valid_spec(std::env::temp_dir().join("does-not-exist-bedrockdroid.img"));
        spec.disk_image = std::env::temp_dir().join("does-not-exist-bedrockdroid.img");
        assert!(matches!(spec.validate(), Err(SpecError::MissingDisk(_))));
    }

    #[test]
    fn maps_qmp_status() {
        assert_eq!(VmState::from_qmp("running"), VmState::Running);
        assert_eq!(VmState::from_qmp("paused"), VmState::Paused);
        assert_eq!(VmState::from_qmp("wat"), VmState::Unknown);
    }
}
