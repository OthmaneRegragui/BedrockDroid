//! Application-level diagnostics for the feasibility proof of concept.

use android_adb::{Adb, AdbDevice, AdbIsolation, AdbVersion};
use bd_home::{Home, IgnoredAndroidPath};
use emulator_qemu::QemuInstallation;
use platform::{HostInfo, VirtualizationStatus};
use serde::Serialize;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct Component<T> {
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl<T> Component<T> {
    fn ok(details: T) -> Self {
        Self {
            found: true,
            details: Some(details),
            error: None,
        }
    }

    fn error(error: impl Into<String>) -> Self {
        Self {
            found: false,
            details: None,
            error: Some(error.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdbProbe {
    pub path: PathBuf,
    pub version: AdbVersion,
    pub devices: Vec<AdbDevice>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IsolationReport {
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
    pub images_dir: PathBuf,
    pub layout_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout_error: Option<String>,
    pub adb_server_port: u16,
    pub ignored_android_paths: Vec<IgnoredAndroidPath>,
    /// Every tool lookup is rooted in `home`; PATH and Android SDK variables
    /// are not consulted.
    pub project_local_tools_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub generated_at_unix_secs: u64,
    pub host: HostInfo,
    pub isolation: IsolationReport,
    pub qemu: Component<QemuInstallation>,
    pub adb: Component<AdbProbe>,
    pub readiness: Readiness,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    /// Host, project-local QEMU, acceleration, and project-local ADB are
    /// present. This says nothing about Android images, graphics, Google Play,
    /// or Minecraft.
    HostReadyForVmSpike,
    Incomplete,
}

#[allow(clippy::too_many_lines)]
pub async fn doctor(home: &Home) -> DoctorReport {
    let host = platform::probe_host();
    let layout_error = home.ensure_layout().err().map(|error| error.to_string());
    let isolation = IsolationReport {
        home: home.root().to_path_buf(),
        runtime_dir: home.runtime_dir(),
        images_dir: home.images_dir(),
        layout_ready: layout_error.is_none(),
        layout_error: layout_error.clone(),
        adb_server_port: home.adb_server_port(),
        ignored_android_paths: home.ignored_android_paths().to_vec(),
        project_local_tools_only: true,
    };
    let qemu = probe_qemu(home);
    let adb = probe_adb(home).await;

    let mut warnings = Vec::new();
    if let Some(error) = layout_error {
        warnings.push(format!(
            "could not create the project-local layout at {}: {error}",
            home.root().display()
        ));
    }
    let existing_android_paths: Vec<String> = home
        .ignored_android_paths()
        .iter()
        .filter(|entry| entry.exists)
        .map(|entry| format!("{} ({})", entry.path.display(), entry.variable))
        .collect();
    if !existing_android_paths.is_empty() {
        warnings.push(format!(
            "existing Android SDK/AVD/Android Studio paths are ignored and will not be read or modified: {}",
            existing_android_paths.join(", ")
        ));
    }
    if host.virtualization.status != VirtualizationStatus::Available {
        warnings.push(format!(
            "host virtualization is {} for `{}`: {}",
            match host.virtualization.status {
                VirtualizationStatus::Available => "available",
                VirtualizationStatus::Unavailable => "unavailable",
                VirtualizationStatus::Unknown => "unknown",
            },
            host.virtualization
                .expected_accel
                .unwrap_or("no expected accelerator"),
            host.virtualization.blockers.join("; ")
        ));
    }
    if let (Some(installation), Some(expected)) =
        (qemu.details.as_ref(), host.virtualization.expected_accel)
        && !installation.supports_accel(expected)
    {
        warnings.push(format!(
            "QEMU at {} does not report the host accelerator `{expected}`; available: {:?}",
            installation.path.display(),
            installation.accelerators
        ));
    }
    if let Some(error) = &qemu.error {
        warnings.push(format!(
            "QEMU probe failed: {error}. Run `bdctl runtime provision qemu`."
        ));
    }
    if let Some(error) = &adb.error {
        warnings.push(format!(
            "ADB probe failed: {error}. Run `bdctl runtime provision adb`."
        ));
    }
    if let Some(probe) = &adb.details
        && probe.devices.is_empty()
    {
        warnings.push(
            "ADB found no attached devices. Start a guest or connect an authorized device before using adb wait/info."
                .to_owned(),
        );
    }
    warnings.push(
        "This build is a foundation proof of concept: Google Play sign-in and Minecraft installation are not implemented."
            .to_owned(),
    );
    warnings.push(
        "No reviewed QEMU-bootable Android image is configured. Booting Android, graphics, Google Play certification, and Minecraft compatibility remain unproven."
            .to_owned(),
    );

    let accel_supported = qemu.details.as_ref().is_some_and(|installation| {
        host.virtualization
            .expected_accel
            .is_none_or(|accel| installation.supports_accel(accel))
    });
    let readiness = if qemu.found
        && adb.found
        && isolation.layout_ready
        && accel_supported
        && host.virtualization.status == VirtualizationStatus::Available
    {
        Readiness::HostReadyForVmSpike
    } else {
        Readiness::Incomplete
    };

    DoctorReport {
        generated_at_unix_secs: now_unix_secs(),
        host,
        isolation,
        qemu,
        adb,
        readiness,
        warnings,
    }
}

fn probe_qemu(home: &Home) -> Component<QemuInstallation> {
    match emulator_qemu::discover_in(&home.runtime_dir()) {
        Ok(installation) => Component::ok(installation),
        Err(error) => Component::error(error.to_string()),
    }
}

async fn probe_adb(home: &Home) -> Component<AdbProbe> {
    let adb = match Adb::discover_in(&home.runtime_dir()) {
        Ok(adb) => adb,
        Err(error) => return Component::error(error.to_string()),
    };
    let path = adb.path().to_path_buf();
    let adb = Adb::isolated(
        path.clone(),
        AdbIsolation {
            home: home.android_home(),
            user_home: home.android_user_home(),
            tmp_dir: home.tmp_dir(),
            server_port: home.adb_server_port(),
        },
    );
    let version = match adb.version().await {
        Ok(version) => version,
        Err(error) => return Component::error(error.to_string()),
    };
    let devices = match adb.devices().await {
        Ok(devices) => devices,
        Err(error) => return Component::error(error.to_string()),
    };
    Component::ok(AdbProbe {
        path,
        version,
        devices,
    })
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}
