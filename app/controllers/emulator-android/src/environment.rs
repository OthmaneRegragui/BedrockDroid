//! Project-local emulator discovery and the private process environment.

use crate::EXECUTABLE_NAME;
use crate::error::EmulatorError;
use bd_home::Home;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tokio::process::Command;

const ANDROID_ENV_VARS: &[&str] = &[
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_USER_HOME",
    "ANDROID_PREFS_ROOT",
    "ANDROID_AVD_HOME",
    "ANDROID_EMULATOR_HOME",
    "ANDROID_SDK_HOME",
    "ADB_VENDOR_KEYS",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorManifest {
    /// Absolute path to the emulator executable.
    pub path: PathBuf,
    pub revision: String,
    pub source_url: String,
    pub sha1: String,
    pub license_id: String,
    pub installed_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmulatorInstallation {
    pub root: PathBuf,
    pub executable: PathBuf,
    pub manifest: Option<EmulatorManifest>,
}

/// Locate the emulator only inside `sdk/emulator` under the project home.
pub fn discover(home: &Home) -> Result<EmulatorInstallation, EmulatorError> {
    let root = home.sdk_dir().join("emulator");
    let executable = root.join(EXECUTABLE_NAME);
    if !executable.is_file() {
        return Err(EmulatorError::NotFound {
            searched: executable.display().to_string(),
        });
    }

    let manifest_path = root.join("provision.json");
    let manifest = if manifest_path.is_file() {
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|source| EmulatorError::io(&manifest_path, source))?;
        let manifest: EmulatorManifest =
            serde_json::from_str(&text).map_err(|error| EmulatorError::Manifest {
                path: manifest_path.clone(),
                details: error.to_string(),
            })?;
        home.ensure_inside(&manifest.path, home.root())?;
        Some(manifest)
    } else {
        None
    };

    Ok(EmulatorInstallation {
        root,
        executable,
        manifest,
    })
}

/// Run `emulator -version` with the same private environment used at launch.
pub fn probe_version(home: &Home, executable: &Path) -> Result<String, EmulatorError> {
    let mut command = std::process::Command::new(executable);
    command.arg("-version");
    EmulatorEnvironment::new(home, false).apply_std(&mut command);
    let output = command.output().map_err(|source| EmulatorError::Probe {
        path: executable.to_path_buf(),
        details: source.to_string(),
    })?;
    if !output.status.success() {
        return Err(EmulatorError::Probe {
            path: executable.to_path_buf(),
            details: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_version_output(&combined).ok_or_else(|| EmulatorError::Probe {
        path: executable.to_path_buf(),
        details: "version output did not contain an Android emulator version".to_owned(),
    })
}

#[must_use]
pub fn parse_version_output(output: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim();
        let Some(index) = line.find("Android emulator version ") else {
            continue;
        };
        let rest = &line[index + "Android emulator version ".len()..];
        let version = rest.split_whitespace().next()?;
        if !version.is_empty() {
            return Some(version.to_owned());
        }
    }
    None
}

/// Environment shared by version probes and launched emulator processes.
#[derive(Debug, Clone)]
pub struct EmulatorEnvironment {
    home: PathBuf,
    sdk_root: PathBuf,
    avd_home: PathBuf,
    user_home: PathBuf,
    tmp_dir: PathBuf,
    adb_server_port: u16,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    windowed: bool,
}

impl EmulatorEnvironment {
    #[must_use]
    pub fn new(home: &Home, windowed: bool) -> Self {
        Self {
            home: home.android_home(),
            sdk_root: home.sdk_dir(),
            avd_home: home.avd_dir(),
            user_home: home.android_user_home(),
            tmp_dir: home.tmp_dir(),
            adb_server_port: home.adb_server_port(),
            windowed,
        }
    }

    #[must_use]
    pub fn env_pairs(&self) -> Vec<(&'static str, OsString)> {
        #[allow(unused_mut)]
        let mut pairs = vec![
            ("HOME", self.home.clone().into_os_string()),
            ("USERPROFILE", self.home.clone().into_os_string()),
            ("ANDROID_USER_HOME", self.user_home.clone().into_os_string()),
            ("ANDROID_AVD_HOME", self.avd_home.clone().into_os_string()),
            ("ANDROID_EMULATOR_HOME", self.home.clone().into_os_string()),
            ("ANDROID_SDK_ROOT", self.sdk_root.clone().into_os_string()),
            ("ANDROID_HOME", self.sdk_root.clone().into_os_string()),
            ("TMPDIR", self.tmp_dir.clone().into_os_string()),
            ("TMP", self.tmp_dir.clone().into_os_string()),
            ("TEMP", self.tmp_dir.clone().into_os_string()),
            ("TEST_TMPDIR", self.tmp_dir.clone().into_os_string()),
            ("ANDROID_TMP", self.tmp_dir.join("android").into_os_string()),
            (
                "ANDROID_ADB_SERVER_PORT",
                OsString::from(self.adb_server_port.to_string()),
            ),
            ("ADB_MDNS", OsString::from("0")),
            ("ADB_MDNS_OPENSCREEN", OsString::from("0")),
        ];
        #[cfg(target_os = "linux")]
        if self.windowed {
            // The official Linux package ships a Qt xcb platform plugin only.
            // Forcing xcb makes the window behavior deterministic under a
            // Wayland session through XWayland.
            pairs.push(("QT_QPA_PLATFORM", OsString::from("xcb")));
        }
        pairs
    }

    pub fn apply_std(&self, command: &mut std::process::Command) {
        for name in ANDROID_ENV_VARS {
            command.env_remove(name);
        }
        for (key, value) in self.env_pairs() {
            command.env(key, value);
        }
    }

    pub fn apply(&self, command: &mut Command) {
        for name in ANDROID_ENV_VARS {
            command.env_remove(name);
        }
        for (key, value) in self.env_pairs() {
            command.env(key, value);
        }
    }
}

/// The emulator validates its SDK root by looking for `platform-tools/`.
/// Platform-tools is provisioned under `runtime/`; expose it in the normal SDK
/// layout through a contained symlink on Unix or an NTFS junction on Windows.
/// Junctions do not require the Windows symlink privilege (error 1314).
pub fn ensure_sdk_platform_tools(home: &Home) -> Result<(), EmulatorError> {
    let sdk = home.sdk_dir();
    std::fs::create_dir_all(&sdk).map_err(|source| EmulatorError::io(&sdk, source))?;
    let destination = sdk.join("platform-tools");
    if destination.is_dir() {
        return Ok(());
    }
    if destination.symlink_metadata().is_ok() {
        return Err(EmulatorError::Invalid(format!(
            "{} exists but is not a directory",
            destination.display()
        )));
    }

    let source = home.runtime_dir().join("platform-tools");
    if !source.is_dir() {
        return Err(EmulatorError::Invalid(format!(
            "{} is missing; run `bdctl runtime provision adb --accept-license` first",
            source.display()
        )));
    }
    create_dir_symlink(&source, &destination)
        .map_err(|source| EmulatorError::io(&destination, source))?;
    home.ensure_inside(&destination, home.root())?;
    Ok(())
}

#[cfg(unix)]
fn create_dir_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

#[cfg(windows)]
fn create_dir_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    junction::create(source, destination)
}
