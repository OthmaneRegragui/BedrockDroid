//! ADB discovery and narrow, serial-targeted device queries.
//!
//! Commands are passed as argv arrays and every device-targeted operation
//! requires an explicit serial. Device-shell commands only accept validated
//! package and component names; no caller-supplied command string is ever
//! interpolated.

use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};

const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const SHELL_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// A folder can contain Minecraft worlds and resource packs, so transfers get
/// much longer than a device query before being declared stuck.
const FILE_COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// Environment isolation applied to every ADB invocation.
///
/// A private HOME, Android user home, temp directory, and server port keep
/// BedrockDroid away from Android Studio's ADB server, keys, and device list.
#[derive(Debug, Clone)]
pub struct AdbIsolation {
    pub home: PathBuf,
    pub user_home: PathBuf,
    pub tmp_dir: PathBuf,
    pub server_port: u16,
}

impl AdbIsolation {
    pub fn validate(&self) -> Result<(), AdbError> {
        if self.server_port == 5037 {
            return Err(AdbError::Isolation(
                "port 5037 is the shared Android Studio ADB server port".to_owned(),
            ));
        }
        if self.server_port < 1024 {
            return Err(AdbError::Isolation(
                "privileged ADB server ports are not allowed".to_owned(),
            ));
        }
        Ok(())
    }

    /// Mirror the ADB key pair into `ANDROID_USER_HOME`.
    ///
    /// ADB writes `adbkey`/`adbkey.pub` under `HOME/.android`, but the official
    /// Android Emulator reads the host key from
    /// `ANDROID_USER_HOME/.android/adbkey.pub`. Keeping the two directories
    /// separate for other state is intentional; without this mirror the guest
    /// reports `unauthorized` and no device-targeted command works.
    pub fn ensure_key_mirror(&self) -> Result<(), AdbError> {
        mirror_adb_keys(&self.home, &self.user_home)
    }

    fn env_pairs(&self) -> Vec<(&'static str, OsString)> {
        vec![
            ("HOME", self.home.clone().into_os_string()),
            ("USERPROFILE", self.home.clone().into_os_string()),
            ("ANDROID_USER_HOME", self.user_home.clone().into_os_string()),
            ("TMPDIR", self.tmp_dir.clone().into_os_string()),
            ("TMP", self.tmp_dir.clone().into_os_string()),
            ("TEMP", self.tmp_dir.clone().into_os_string()),
            (
                "ANDROID_ADB_SERVER_PORT",
                OsString::from(self.server_port.to_string()),
            ),
            ("ADB_MDNS", OsString::from("0")),
            ("ADB_MDNS_OPENSCREEN", OsString::from("0")),
        ]
    }
}

#[derive(Debug, Error)]
pub enum AdbError {
    #[error(
        "ADB was not found in the project runtime. Run `bdctl runtime provision adb` or `bdctl runtime import`. Searched: {searched}"
    )]
    NotFound { searched: String },

    #[error("refusing to run ADB with an unsafe isolation setting: {0}")]
    Isolation(String),

    #[error("ADB command `{command}` failed: {details}")]
    Command { command: String, details: String },

    #[error("ADB command `{command}` timed out after {seconds}s")]
    Timeout { command: String, seconds: u64 },

    #[error("ADB output was not valid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),

    #[error("ADB I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("device `{serial}` is present but not ready for commands (state: {state})")]
    DeviceNotReady { serial: String, state: String },

    #[error("device `{serial}` did not finish booting within {seconds}s")]
    BootTimeout { serial: String, seconds: u64 },
}

#[derive(Debug, Clone, Serialize)]
pub struct AdbVersion {
    pub bridge_version: Option<String>,
    pub tool_version: Option<String>,
    pub raw: String,
}

impl AdbVersion {
    /// A single-line description suitable for diagnostics output.
    #[must_use]
    pub fn summary(&self) -> String {
        match (&self.bridge_version, &self.tool_version) {
            (Some(bridge), Some(tool)) => format!("ADB {bridge}, platform-tools {tool}"),
            (Some(bridge), None) => bridge.clone(),
            (None, Some(tool)) => tool.clone(),
            (None, None) => self.raw.lines().next().unwrap_or("unknown").to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub details: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AndroidDeviceInfo {
    pub serial: String,
    pub boot_completed: bool,
    pub bootanim: Option<String>,
    pub sdk: Option<String>,
    pub release: Option<String>,
    pub abi: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Adb {
    path: PathBuf,
    isolation: Option<AdbIsolation>,
}

impl Adb {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            isolation: None,
        }
    }

    #[must_use]
    pub fn isolated(path: PathBuf, isolation: AdbIsolation) -> Self {
        Self {
            path,
            isolation: Some(isolation),
        }
    }

    /// Locate ADB only inside the project runtime directory.
    ///
    /// The official platform-tools layout (`platform-tools/adb`) and the
    /// manual-import layout (`bin/adb`) are supported. PATH, Android SDK
    /// variables, and Android Studio installations are deliberately ignored.
    pub fn discover_in(runtime_dir: &Path) -> Result<Self, AdbError> {
        let executable = if cfg!(windows) { "adb.exe" } else { "adb" };
        let candidates = [
            runtime_dir.join("platform-tools").join(executable),
            runtime_dir.join("bin").join(executable),
            runtime_dir.join(executable),
        ];
        for candidate in &candidates {
            if candidate.is_file() {
                return Ok(Self::new(candidate.clone()));
            }
        }
        Err(AdbError::NotFound {
            searched: candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", "),
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn version(&self) -> Result<AdbVersion, AdbError> {
        let output = self.run(&["version"], DEFAULT_COMMAND_TIMEOUT).await?;
        Ok(parse_version(&output))
    }

    pub async fn devices(&self) -> Result<Vec<AdbDevice>, AdbError> {
        let output = self
            .run(&["devices", "-l"], DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(parse_devices(&output))
    }

    pub async fn props(&self, serial: &str) -> Result<BTreeMap<String, String>, AdbError> {
        validate_serial(serial)?;
        let output = self
            .run(&["-s", serial, "shell", "getprop"], DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(parse_props(&output))
    }

    /// Read only the two properties needed to decide boot completion.
    ///
    /// The command string is a compile-time constant; only the validated serial
    /// is interpolated as a separate argv element. This avoids building a map
    /// of every Android property on every poll tick.
    pub async fn boot_state(&self, serial: &str) -> Result<(bool, bool), AdbError> {
        validate_serial(serial)?;
        let output = self
            .run(
                &[
                    "-s",
                    serial,
                    "shell",
                    "getprop sys.boot_completed; getprop init.svc.bootanim",
                ],
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        let mut values = output.lines();
        let boot_completed = values.next().is_some_and(|line| line.trim() == "1");
        let bootanim_stopped = values.next().is_some_and(|line| line.trim() == "stopped");
        Ok((boot_completed, bootanim_stopped))
    }

    pub async fn info(&self, serial: &str) -> Result<AndroidDeviceInfo, AdbError> {
        let props = self.props(serial).await?;
        Ok(AndroidDeviceInfo {
            serial: serial.to_owned(),
            boot_completed: props.get("sys.boot_completed").is_some_and(|v| v == "1"),
            bootanim: props.get("init.svc.bootanim").cloned(),
            sdk: props.get("ro.build.version.sdk").cloned(),
            release: props.get("ro.build.version.release").cloned(),
            abi: props.get("ro.product.cpu.abi").cloned(),
            model: props.get("ro.product.model").cloned(),
        })
    }

    /// Ask an Android Emulator instance to shut down through its console.
    ///
    /// Some emulator builds accept the command but answer `KO` with exit code
    /// 0. Treat that as a failure so callers can kill the emulator process
    /// instead of waiting for a shutdown that will never happen.
    pub async fn kill_emulator(&self, serial: &str) -> Result<(), AdbError> {
        validate_serial(serial)?;
        let output = self
            .run(&["-s", serial, "emu", "kill"], DEFAULT_COMMAND_TIMEOUT)
            .await?;
        if emulator_kill_rejected(&output) {
            return Err(AdbError::Command {
                command: format!("adb -s {serial} emu kill"),
                details: output.trim().to_owned(),
            });
        }
        Ok(())
    }

    /// Run a fixed argument vector through the device shell.
    ///
    /// Callers must only pass validated values. This adapter never builds a
    /// shell command from an interpolated string.
    pub async fn shell(&self, serial: &str, args: &[&str]) -> Result<String, AdbError> {
        validate_serial(serial)?;
        if args.is_empty() || args.iter().any(|arg| arg.is_empty() || arg.contains('\0')) {
            return Err(AdbError::Command {
                command: "adb -s <serial> shell".to_owned(),
                details: "the device-shell argument vector is empty or invalid".to_owned(),
            });
        }
        let mut shell_argv = vec!["-s", serial, "shell"];
        shell_argv.extend_from_slice(args);
        self.run(&shell_argv, SHELL_COMMAND_TIMEOUT).await
    }

    /// Disable auto-rotation and lock the guest display to the requested
    /// orientation. Android only honours `user_rotation` when accelerometer
    /// rotation is off, and WindowManager applies the change immediately
    /// through `wm set-user-rotation`.
    ///
    /// The rotation index is relative to the panel's natural orientation:
    /// `0` keeps landscape panels landscape, while `1` turns a portrait panel
    /// landscape. Comparing the requested orientation with `wm size` avoids
    /// rotating a native landscape AVD into portrait.
    pub async fn apply_orientation(&self, serial: &str, landscape: bool) -> Result<(), AdbError> {
        let natural_landscape = self
            .shell(serial, &["wm", "size"])
            .await
            .ok()
            .and_then(|output| parse_natural_landscape(&output))
            .unwrap_or(false);
        let rotation = if landscape == natural_landscape {
            "0"
        } else {
            "1"
        };
        self.shell(
            serial,
            &["settings", "put", "system", "accelerometer_rotation", "0"],
        )
        .await?;
        self.shell(
            serial,
            &["settings", "put", "system", "user_rotation", rotation],
        )
        .await?;
        self.shell(serial, &["wm", "set-user-rotation", "lock", rotation])
            .await?;
        Ok(())
    }

    /// Read the guest display's physical size from `wm size`.
    pub async fn physical_size(&self, serial: &str) -> Result<(u32, u32), AdbError> {
        let output = self.shell(serial, &["wm", "size"]).await?;
        parse_physical_size(&output).ok_or_else(|| AdbError::Command {
            command: "adb -s <serial> shell wm size".to_owned(),
            details: format!(
                "could not parse the physical display size: {}",
                output.trim()
            ),
        })
    }

    /// Keep the guest display awake and trim background work for gameplay.
    ///
    /// Android's display timeout otherwise makes a long-running emulator look
    /// frozen. The other settings stop cached apps, account sync, verification
    /// scans, and crash dialogs from consuming guest RAM and vCPU time while
    /// the single target game is running. All changes are persisted guest
    /// settings and are safe for a local, single-app AVD.
    async fn put_setting(
        &self,
        serial: &str,
        namespace: &str,
        key: &str,
        value: &str,
    ) -> Result<(), AdbError> {
        self.shell(serial, &["settings", "put", namespace, key, value])
            .await
            .map(|_| ())
    }

    pub async fn tune_interactive(&self, serial: &str) -> Result<(), AdbError> {
        self.put_setting(serial, "system", "screen_off_timeout", "2147483647")
            .await?;
        self.shell(serial, &["svc", "power", "stayon", "true"])
            .await?;
        self.put_setting(serial, "global", "window_animation_scale", "0.0")
            .await?;
        self.put_setting(serial, "global", "transition_animation_scale", "0.0")
            .await?;
        self.put_setting(serial, "global", "animator_duration_scale", "0.0")
            .await?;
        // Stop Wi-Fi background scanning from stealing emulator vCPU time.
        self.put_setting(serial, "global", "wifi_scan_always_enabled", "0")
            .await?;
        // RAM: keep at most one cached background process. Without this, GMS
        // and Play components stay resident and crowd out the game's heap.
        self.put_setting(serial, "global", "background_process_limit", "1")
            .await?;
        // No account sync or Wi-Fi wakeups in a local, always-connected AVD.
        self.put_setting(serial, "global", "auto_sync", "0").await?;
        self.put_setting(serial, "global", "wifi_wakeup_enabled", "0")
            .await?;
        // Skip package-verification scans; this AVD only runs known apps.
        self.put_setting(serial, "global", "package_verifier_enable", "0")
            .await?;
        self.put_setting(serial, "global", "verifier_verify_adb_installs", "0")
            .await?;
        // Crash and background-ANR dialogs steal focus and leave stray windows
        // on top of the game.
        self.put_setting(serial, "secure", "send_action_app_error", "0")
            .await?;
        self.put_setting(serial, "secure", "anr_show_background", "0")
            .await?;
        // Suppress the one-time immersive-mode confirmation so the bars never
        // flash back while an app-scoped policy is installed.
        self.put_setting(
            serial,
            "secure",
            "immersive_mode_confirmations",
            "confirmed",
        )
        .await?;
        // The scanned image ships with the panel at 102/255. A dim panel makes
        // every captured frame dark and crushes shadow gradients, so pin it at
        // full brightness with automatic adjustment and Night Light disabled.
        self.put_setting(serial, "system", "screen_brightness", "255")
            .await?;
        self.put_setting(serial, "system", "screen_brightness_mode", "0")
            .await?;
        self.put_setting(serial, "secure", "night_light_mode", "0")
            .await?;
        // Max out the streams a game uses so the guest never attenuates audio
        // before it reaches the emulator's host PulseAudio sink.
        for stream in ["music", "system", "notification"] {
            self.put_setting(serial, "system", &format!("volume_{stream}"), "15")
                .await?;
        }
        Ok(())
    }

    /// Tighten the guest for a low-memory Play session.
    ///
    /// No background process stays cached while the game is in front, the
    /// cached-app freezer is requested on images that support it (Android 11+;
    /// Android 10 accepts and ignores the setting), and rebuildable app caches
    /// and background processes are dropped before the game starts. Foreground
    /// apps and services, including the Play Store, are unaffected. Guest RAM
    /// and vCPU sizing are handled by the emulator launch profile.
    pub async fn tune_low_memory(&self, serial: &str) -> Result<(), AdbError> {
        self.put_setting(serial, "global", "background_process_limit", "0")
            .await?;
        self.put_setting(serial, "global", "cached_apps_freezer", "enabled")
            .await?;
        self.shell(serial, &["pm", "trim-caches", "256M"]).await?;
        self.shell(serial, &["am", "kill-all"]).await?;
        Ok(())
    }

    /// Copy a guest file or directory to a host path.
    ///
    /// Both paths are passed as separate argv values; no shell is involved on
    /// the host side. The remote path must be absolute and within shared
    /// Android storage so a caller cannot use ADB as a general root file tool.
    pub async fn pull(&self, serial: &str, remote: &str, local: &str) -> Result<String, AdbError> {
        validate_serial(serial)?;
        validate_shared_remote_path(remote)?;
        validate_transfer_path(local)?;
        self.run(&["-s", serial, "pull", remote, local], FILE_COMMAND_TIMEOUT)
            .await
    }

    /// Copy a host file or directory into guest shared storage.
    pub async fn push(&self, serial: &str, local: &str, remote: &str) -> Result<String, AdbError> {
        validate_serial(serial)?;
        validate_transfer_path(local)?;
        validate_shared_remote_path(remote)?;
        self.run(&["-s", serial, "push", local, remote], FILE_COMMAND_TIMEOUT)
            .await
    }

    /// Create a directory in guest shared storage.
    pub async fn make_shared_dir(&self, serial: &str, remote: &str) -> Result<(), AdbError> {
        validate_serial(serial)?;
        validate_shared_remote_path(remote)?;
        self.shell(serial, &["mkdir", "-p", remote]).await?;
        Ok(())
    }

    /// Open a shared-storage folder in the guest's file manager.
    ///
    /// `DocumentsUI` (AOSP's Files app) handles a VIEW intent whose data is a
    /// `content://com.android.externalstorage.documents/document/<id>` URI with
    /// the `vnd.android.document/directory` MIME type. That form works for both
    /// `/sdcard/Download` and the Minecraft app folder; the other URI forms are
    /// tried as fallbacks for OEM file managers.
    pub async fn open_shared_folder(&self, serial: &str, path: &str) -> Result<String, AdbError> {
        validate_serial(serial)?;
        validate_shared_remote_path(path)?;
        let mut last_error = None;
        for (uri, mime) in folder_view_intents(path) {
            match self.shell(serial, &am_start_view_args(&uri, mime)).await {
                Ok(output) if !am_start_failed(&output) => return Ok(output),
                Ok(output) => last_error = Some(output.trim().to_owned()),
                Err(error) => last_error = Some(error.to_string()),
            }
        }
        Err(AdbError::Command {
            command: format!("adb -s {serial} shell am start <folder>"),
            details: format!(
                "no guest file manager opened `{path}`: {}",
                last_error.unwrap_or_else(|| "no intent was accepted".to_owned())
            ),
        })
    }

    /// Disable a set of packages for the current user and reclaim their memory.
    ///
    /// Returns the packages whose state actually changed and any non-fatal
    /// failures (for example, a package that is not installed on this image).
    /// `pm disable-user` persists across reboots; [`Self::enable_packages`]
    /// restores the same list.
    pub async fn disable_packages(
        &self,
        serial: &str,
        packages: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let disabled_list = self
            .shell(serial, &["pm", "list", "packages", "-d"])
            .await
            .unwrap_or_default();
        let installed_list = self
            .shell(serial, &["pm", "list", "packages"])
            .await
            .unwrap_or_default();
        let already_disabled: Vec<&str> = disabled_list
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let installed: Vec<&str> = installed_list
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let mut changed = Vec::new();
        let mut errors = Vec::new();
        for package in packages {
            if let Err(error) = validate_package(package) {
                errors.push(format!("{package}: {error}"));
                continue;
            }
            if already_disabled.contains(package) {
                continue;
            }
            // An AVD image may not ship every package in the list; asking
            // PackageManager to disable a missing package only produces noise.
            if !installed.contains(package) {
                continue;
            }
            match self
                .shell(serial, &["pm", "disable-user", "--user", "0", package])
                .await
            {
                Ok(_) => changed.push((*package).to_owned()),
                Err(error) => errors.push(format!("{package}: {error}")),
            }
        }
        // Release processes that were still cached when their package was
        // disabled, and drop app caches that are safe to rebuild.
        let _ = self.shell(serial, &["am", "kill-all"]).await;
        let _ = self.shell(serial, &["pm", "trim-caches", "64M"]).await;
        (changed, errors)
    }

    /// Stop packages that are still running without changing their installed
    /// state. Used to evict the Android home launcher when a game takes over.
    pub async fn force_stop_packages(
        &self,
        serial: &str,
        packages: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let mut stopped = Vec::new();
        let mut errors = Vec::new();
        for package in packages {
            if let Err(error) = validate_package(package) {
                errors.push(format!("{package}: {error}"));
                continue;
            }
            match self.shell(serial, &["am", "force-stop", package]).await {
                Ok(_) => stopped.push((*package).to_owned()),
                Err(error) => errors.push(format!("{package}: {error}")),
            }
        }
        (stopped, errors)
    }

    /// Re-enable packages previously disabled by [`Self::disable_packages`].
    pub async fn enable_packages(
        &self,
        serial: &str,
        packages: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let enabled_list = self
            .shell(serial, &["pm", "list", "packages", "-e"])
            .await
            .unwrap_or_default();
        let known_list = self
            .shell(serial, &["pm", "list", "packages", "-u"])
            .await
            .unwrap_or_default();
        let already_enabled: Vec<&str> = enabled_list
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let known: Vec<&str> = known_list
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let mut changed = Vec::new();
        let mut errors = Vec::new();
        for package in packages {
            if let Err(error) = validate_package(package) {
                errors.push(format!("{package}: {error}"));
                continue;
            }
            if already_enabled.contains(package) {
                continue;
            }
            // Skip packages this system image does not contain at all; some
            // images omit `com.android.launcher3` or AR Core. A package that
            // exists but was uninstalled for the user is left to
            // [`Self::install_existing_packages`].
            if !known.contains(package) {
                continue;
            }
            // `pm enable` without `--user` resets both the per-user and the
            // component state. `--user 0` leaves system apps disabled again on
            // the next boot, so the full enable form is required here.
            match self.shell(serial, &["pm", "enable", package]).await {
                Ok(_) => changed.push((*package).to_owned()),
                Err(error) => errors.push(format!("{package}: {error}")),
            }
        }
        (changed, errors)
    }

    /// Remove packages for the owner user without deleting the system-image
    /// copy.
    ///
    /// `pm uninstall --user 0` drops the per-user install and its data while
    /// the read-only APK stays on the system image, so
    /// [`Self::install_existing_packages`] can restore it locally. Packages
    /// that are not installed on this image are skipped.
    pub async fn uninstall_packages(
        &self,
        serial: &str,
        packages: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let listing = self
            .shell(serial, &["pm", "list", "packages"])
            .await
            .unwrap_or_default();
        let installed: Vec<&str> = listing
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let mut changed = Vec::new();
        let mut errors = Vec::new();
        for package in packages {
            if let Err(error) = validate_package(package) {
                errors.push(format!("{package}: {error}"));
                continue;
            }
            if !installed.contains(package) {
                continue;
            }
            match self
                .shell(serial, &["pm", "uninstall", "--user", "0", package])
                .await
            {
                Ok(output) if output.trim() == "Success" => {
                    changed.push((*package).to_owned());
                }
                Ok(output) => errors.push(format!("{package}: {}", output.trim())),
                Err(error) => errors.push(format!("{package}: {error}")),
            }
        }
        if !changed.is_empty() {
            // Drop processes and caches left behind by the removed packages.
            let _ = self.shell(serial, &["am", "kill-all"]).await;
            let _ = self.shell(serial, &["pm", "trim-caches", "64M"]).await;
        }
        (changed, errors)
    }

    /// Reinstall packages previously removed with `pm uninstall --user 0`.
    ///
    /// Only packages that exist on the system image but are missing from the
    /// owner user are touched; installed packages are left to
    /// [`Self::enable_packages`], which fixes a disabled state.
    pub async fn install_existing_packages(
        &self,
        serial: &str,
        packages: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let all = self
            .shell(serial, &["pm", "list", "packages", "-u"])
            .await
            .unwrap_or_default();
        let installed = self
            .shell(serial, &["pm", "list", "packages"])
            .await
            .unwrap_or_default();
        let all: Vec<&str> = all
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let installed: Vec<&str> = installed
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .map(str::trim_end)
            .collect();
        let mut changed = Vec::new();
        let mut errors = Vec::new();
        for package in packages {
            if let Err(error) = validate_package(package) {
                errors.push(format!("{package}: {error}"));
                continue;
            }
            if !all.contains(package) || installed.contains(package) {
                continue;
            }
            match self
                .shell(serial, &["pm", "install-existing", "--user", "0", package])
                .await
            {
                Ok(_) => changed.push((*package).to_owned()),
                Err(error) => errors.push(format!("{package}: {error}")),
            }
        }
        (changed, errors)
    }

    /// Hide or restore the guest's status and navigation bars for every app.
    ///
    /// This is the gaming-mode form: a wildcard policy applies Android's sticky
    /// immersive mode to whichever app is in the foreground. For app-scoped
    /// hiding, use [`Self::set_immersive_mode_for_package`].
    pub async fn set_immersive_mode(&self, serial: &str, enabled: bool) -> Result<(), AdbError> {
        self.set_immersive_mode_for_package(serial, None, enabled)
            .await
    }

    /// Hide or restore the guest's status and navigation bars for one package.
    ///
    /// `policy_control` applies Android's sticky immersive mode without
    /// modifying the app: both bars are hidden and only return transiently on
    /// an edge swipe. Passing a package scopes the policy to that app, so
    /// Minecraft can run fullscreen while the Android home screen keeps its
    /// normal bars. Passing `None` keeps the wildcard behaviour used by gaming
    /// mode. Passing `false` clears the override and restores the normal bars.
    ///
    /// `policy_control` has been deprecated for apps but is still consumed by
    /// AOSP SystemUI on API 30+. Some builds only honour the per-bar keys, so
    /// the full policy is attempted first and the split status/navigation
    /// policy is used as a fallback. Every write is read back from the settings
    /// provider; a write that the provider accepts but does not persist is
    /// treated as a failed strategy. The one-time immersive confirmation is
    /// suppressed because otherwise Android can briefly restore both bars.
    pub async fn set_immersive_mode_for_package(
        &self,
        serial: &str,
        package: Option<&str>,
        enabled: bool,
    ) -> Result<(), AdbError> {
        validate_serial(serial)?;
        if let Some(package) = package {
            validate_package(package)?;
        }
        if !enabled {
            return self.clear_immersive_mode(serial).await;
        }

        if let Err(error) = self
            .shell(
                serial,
                &[
                    "settings",
                    "put",
                    "secure",
                    "immersive_mode_confirmations",
                    "confirmed",
                ],
            )
            .await
        {
            tracing::debug!(
                serial,
                %error,
                "could not suppress the immersive-mode confirmation"
            );
        }

        let target = package.unwrap_or("*");
        let full_policy = format!("immersive.full={target}");
        let split_policy = format!("immersive.status={target}:immersive.navigation={target}");
        let mut attempts = Vec::new();
        for (strategy, policy) in [
            ("immersive.full", full_policy.as_str()),
            ("immersive.status+navigation", split_policy.as_str()),
        ] {
            match self
                .shell(
                    serial,
                    &["settings", "put", "global", "policy_control", policy],
                )
                .await
            {
                Ok(_) => match self.read_policy_control(serial).await {
                    Ok(observed) if policy_control_hides_bars_for(&observed, package) => {
                        tracing::info!(
                            serial,
                            strategy,
                            %observed,
                            "Android system bars hidden"
                        );
                        return Ok(());
                    }
                    Ok(observed) => {
                        attempts.push(format!(
                            "{strategy}: policy_control reads back as `{observed}`"
                        ));
                        tracing::warn!(
                            serial,
                            strategy,
                            %observed,
                            "immersive policy did not persist"
                        );
                    }
                    Err(error) => {
                        attempts.push(format!("{strategy}: could not verify: {error}"));
                        tracing::warn!(
                            serial,
                            strategy,
                            %error,
                            "could not verify the immersive policy"
                        );
                    }
                },
                Err(error) => {
                    attempts.push(format!("{strategy}: {error}"));
                    tracing::warn!(
                        serial,
                        strategy,
                        %error,
                        "could not write the immersive policy"
                    );
                }
            }
        }

        Err(AdbError::Command {
            command: format!("adb -s {serial} shell settings put global policy_control"),
            details: format!(
                "no immersive policy was accepted; attempted {} strategies: {}",
                attempts.len(),
                attempts.join("; ")
            ),
        })
    }

    async fn clear_immersive_mode(&self, serial: &str) -> Result<(), AdbError> {
        let mut attempts = Vec::new();
        match self
            .shell(
                serial,
                &["settings", "put", "global", "policy_control", "null"],
            )
            .await
        {
            Ok(_) => match self.read_policy_control(serial).await {
                Ok(observed) if policy_control_cleared(&observed) => {
                    // Best effort: leave the device in its original state.
                    if let Err(error) = self
                        .shell(
                            serial,
                            &[
                                "settings",
                                "delete",
                                "secure",
                                "immersive_mode_confirmations",
                            ],
                        )
                        .await
                    {
                        tracing::debug!(
                            serial,
                            %error,
                            "could not clear the immersive-mode confirmation"
                        );
                    }
                    tracing::info!(serial, %observed, "Android system bars restored");
                    return Ok(());
                }
                Ok(observed) => attempts.push(format!(
                    "policy_control reads back as `{observed}` instead of `null`"
                )),
                Err(error) => attempts.push(format!("could not verify policy_control: {error}")),
            },
            Err(error) => attempts.push(format!("could not clear policy_control: {error}")),
        }

        Err(AdbError::Command {
            command: format!("adb -s {serial} shell settings put global policy_control null"),
            details: format!(
                "could not restore the Android system bars; attempts: {}",
                attempts.join("; ")
            ),
        })
    }

    async fn read_policy_control(&self, serial: &str) -> Result<String, AdbError> {
        let output = self
            .shell(serial, &["settings", "get", "global", "policy_control"])
            .await?;
        Ok(output.trim().to_owned())
    }

    /// Find the activity-manager task ID whose base component belongs to
    /// `package`.
    ///
    /// `am stack list` is compact and available on the API 29 images this
    /// project targets. Only a task whose base component belongs to `package`
    /// is accepted, so a task that merely has the package somewhere on its back
    /// stack cannot be locked by mistake. `dumpsys activity activities` is used
    /// only when the stack subcommand is unavailable: it is much slower, and
    /// the polling caller would otherwise pay that cost on every attempt.
    pub async fn find_task_id(&self, serial: &str, package: &str) -> Result<Option<u32>, AdbError> {
        validate_serial(serial)?;
        validate_package(package)?;
        if let Ok(output) = self.shell(serial, &["am", "stack", "list"]).await {
            return Ok(parse_task_id_from_stack_list(&output, package));
        }
        let output = self
            .shell(serial, &["dumpsys", "activity", "activities"])
            .await?;
        Ok(parse_task_id_from_dumpsys(&output, package))
    }

    /// Pin a package's task to the screen.
    ///
    /// `am task lock` calls `startSystemLockTaskMode`, which enters screen
    /// pinning without requiring a device owner or a manifest allowlist. The
    /// activity manager applies `STATUS_BAR_MASK_PINNED` for the duration of
    /// the session, so the status bar is blank, notifications and heads-up
    /// alerts are hidden, and the shade cannot be expanded. The pinned task
    /// owns the display, so Home, Recents, and Back are blocked as well. The
    /// task is polled for a short time because the activity manager may publish
    /// it a moment after `am start -W` returns.
    pub async fn lock_task_for_package(
        &self,
        serial: &str,
        package: &str,
    ) -> Result<u32, AdbError> {
        validate_serial(serial)?;
        validate_package(package)?;
        let _ = self
            .shell(
                serial,
                &["settings", "put", "global", "lock_to_app_enabled", "1"],
            )
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(task_id) = self.find_task_id(serial, package).await? {
                let task = task_id.to_string();
                // `am task lock` posts the state transition to the activity
                // manager's handler, so its "is (not) in lockTaskMode" line
                // races the actual transition and is not a reliable result.
                // A zero exit status means the command was accepted; a task
                // that is not in the foreground fails the command instead.
                self.shell(serial, &["am", "task", "lock", task.as_str()])
                    .await?;
                return Ok(task_id);
            }
            if Instant::now() >= deadline {
                return Err(AdbError::Command {
                    command: format!("adb -s {serial} shell am task lock <task>"),
                    details: format!("no activity-manager task for `{package}` appeared within 3s"),
                });
            }
            sleep(Duration::from_millis(500)).await;
        }
    }

    /// End system lock-task mode for the current session.
    pub async fn unlock_task(&self, serial: &str) -> Result<(), AdbError> {
        validate_serial(serial)?;
        self.shell(serial, &["am", "task", "lock", "stop"]).await?;
        Ok(())
    }

    /// Resolve and launch an installed package's default launcher activity.
    ///
    /// The package name is validated before it reaches the device shell. If
    /// `cmd package resolve-activity` does not return a component, the launcher
    /// intent is delivered through `monkey` instead.
    pub async fn launch_package(&self, serial: &str, package: &str) -> Result<String, AdbError> {
        validate_package(package)?;
        // Reclaim memory held by boot-time cached processes before the game
        // starts. Best effort: a device with no background processes returns a
        // harmless non-zero status.
        let _ = self.shell(serial, &["am", "kill-all"]).await;
        let resolved = self
            .shell(
                serial,
                &["cmd", "package", "resolve-activity", "--brief", package],
            )
            .await
            .ok()
            .and_then(|output| parse_component(&output));

        if let Some(component) = resolved {
            let output = self
                .shell(serial, &["am", "start", "-W", "-n", &component])
                .await?;
            if launch_failed(&output) {
                return Err(AdbError::Command {
                    command: format!("adb -s {serial} shell am start -W -n {component}"),
                    details: output.trim().to_owned(),
                });
            }
            return Ok(format!("Launched {component}"));
        }

        let output = self
            .shell(
                serial,
                &[
                    "monkey",
                    "-p",
                    package,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
            )
            .await?;
        if launch_failed(&output) {
            return Err(AdbError::Command {
                command: format!("adb -s {serial} shell monkey -p {package}"),
                details: output.trim().to_owned(),
            });
        }
        Ok(format!("Launched {package}"))
    }

    /// Wait for a serial-targeted device to become usable and finish booting.
    pub async fn wait_for_boot(
        &self,
        serial: &str,
        wait: Duration,
    ) -> Result<AndroidDeviceInfo, AdbError> {
        validate_serial(serial)?;
        let deadline = Instant::now() + wait;
        // Once the serial is in `device` state, listing devices on every tick
        // is redundant: a targeted property read is enough until boot ends.
        let mut device_ready = false;
        // The emulator briefly reports `unauthorized` or `offline` while its
        // adb daemon starts and injects the host key. Allow a grace period so a
        // fast readiness check does not fail a boot that would settle itself.
        let mut not_ready_since: Option<Instant> = None;
        let mut last_state = String::new();
        let state_grace = Duration::from_secs(30);
        loop {
            if !device_ready {
                let device = self
                    .devices()
                    .await?
                    .into_iter()
                    .find(|device| device.serial == serial);
                match device {
                    Some(device) if device.state != "device" => {
                        last_state = device.state;
                        let since = *not_ready_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= state_grace || Instant::now() >= deadline {
                            return Err(AdbError::DeviceNotReady {
                                serial: serial.to_owned(),
                                state: last_state,
                            });
                        }
                    }
                    Some(_) => {
                        device_ready = true;
                        not_ready_since = None;
                        last_state.clear();
                    }
                    None => {}
                }
            }

            if device_ready {
                match self.boot_state(serial).await {
                    Ok((boot_completed, bootanim_stopped))
                        if boot_completed || bootanim_stopped =>
                    {
                        match self.info(serial).await {
                            Ok(info) => return Ok(info),
                            Err(error) => {
                                // Transient full-property failure; rediscover
                                // the device before retrying.
                                tracing::debug!(%error, serial, "property read during boot wait");
                                device_ready = false;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::debug!(%error, serial, "property read during boot wait");
                        // The device may have gone away; rediscover it before
                        // issuing more serial-targeted commands.
                        device_ready = false;
                    }
                }
            }

            if Instant::now() >= deadline {
                return Err(AdbError::BootTimeout {
                    serial: serial.to_owned(),
                    seconds: wait.as_secs(),
                });
            }
            sleep(Duration::from_secs(1)).await;
        }
    }

    async fn run(&self, args: &[&str], wait: Duration) -> Result<String, AdbError> {
        let command_display = format!("adb {}", args.join(" "));
        let mut command = Command::new(&self.path);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Some(isolation) = &self.isolation {
            isolation.validate()?;
            isolation.ensure_key_mirror()?;
            command.envs(isolation.env_pairs());
            for name in [
                "ANDROID_HOME",
                "ANDROID_SDK_ROOT",
                "ANDROID_AVD_HOME",
                "ANDROID_EMULATOR_HOME",
                "ANDROID_PREFS_ROOT",
                "ANDROID_SDK_HOME",
                "ADB_VENDOR_KEYS",
            ] {
                command.env_remove(name);
            }
        }
        let output = timeout(wait, command.output())
            .await
            .map_err(|_| AdbError::Timeout {
                command: command_display.clone(),
                seconds: wait.as_secs(),
            })??;

        if !output.status.success() {
            let stderr = String::from_utf8(output.stderr)?;
            let stdout = String::from_utf8(output.stdout)?;
            return Err(AdbError::Command {
                command: command_display,
                details: if stderr.trim().is_empty() {
                    format!("exit {}: {}", output.status, stdout.trim())
                } else {
                    format!("exit {}: {}", output.status, stderr.trim())
                },
            });
        }
        Ok(String::from_utf8(output.stdout)?)
    }
}

/// Some emulator builds answer an unsupported console command with `KO` while
/// still exiting successfully.
fn emulator_kill_rejected(output: &str) -> bool {
    output.trim_start().starts_with("KO")
}

/// Read the physical panel dimensions from `wm size`.
fn parse_physical_size(output: &str) -> Option<(u32, u32)> {
    output.lines().find_map(|line| {
        let dimensions = line.trim().strip_prefix("Physical size: ")?;
        let (width, height) = dimensions.split_once('x')?;
        Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
    })
}

/// Read the panel's natural orientation from `wm size`. A native landscape
/// panel displays landscape at rotation `0`; a portrait panel needs rotation
/// `1` for landscape.
fn parse_natural_landscape(output: &str) -> Option<bool> {
    output.lines().find_map(|line| {
        let dimensions = line.trim().strip_prefix("Physical size: ")?;
        let (width, height) = dimensions.split_once('x')?;
        let width: u32 = width.trim().parse().ok()?;
        let height: u32 = height.trim().parse().ok()?;
        Some(width > height)
    })
}

/// Parse a task ID from `am stack list` output. Task lines look like:
/// `taskId=12: com.example.app/com.example.app.MainActivity ... visible=true`.
fn parse_task_id_from_stack_list(output: &str, package: &str) -> Option<u32> {
    let mut fallback = None;
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("taskId=") else {
            continue;
        };
        let Some((id, component)) = rest.split_once(':') else {
            continue;
        };
        let Ok(id) = id.trim().parse::<u32>() else {
            continue;
        };
        let Some((task_package, _)) = component.trim().split_once('/') else {
            continue;
        };
        if task_package != package {
            continue;
        }
        if line.contains("visible=true") || line.contains("visible= true") {
            return Some(id);
        }
        fallback.get_or_insert(id);
    }
    fallback
}

/// Parse a task ID from `dumpsys activity activities` output. Task records look
/// like `* Task{...#12 type=standard A=com.example.app U=0 visible=true}`.
fn parse_task_id_from_dumpsys(output: &str, package: &str) -> Option<u32> {
    let marker = format!("A={package}");
    for line in output.lines() {
        if !line.split_whitespace().any(|token| token == marker) {
            continue;
        }
        let Some((_, after)) = line.split_once("Task{") else {
            continue;
        };
        let Some((_, after_hash)) = after.split_once('#') else {
            continue;
        };
        let digits: String = after_hash
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(id) = digits.parse::<u32>() {
            return Some(id);
        }
    }
    None
}

/// Ordered folder-view intents for a shared-storage path.
///
/// AOSP `DocumentsUI` resolves the `document/` URI with the directory MIME
/// type directly to its browse view for both `/sdcard/Download` and app-specific
/// folders. The `tree/` and `file://` forms are fallback attempts for OEM file
/// managers that register different intent filters.
fn folder_view_intents(path: &str) -> [(String, &'static str); 3] {
    let document_id = external_storage_document_id(path);
    [
        (
            format!("content://com.android.externalstorage.documents/document/{document_id}"),
            "vnd.android.document/directory",
        ),
        (
            format!("content://com.android.externalstorage.documents/tree/{document_id}"),
            "vnd.android.document/tree",
        ),
        (format!("file://{path}"), "resource/folder"),
    ]
}

/// Build the `am start` argument vector. `Adb::shell` prepends `shell`, so this
/// must not include one.
fn am_start_view_args<'a>(uri: &'a str, mime: &'a str) -> [&'a str; 8] {
    [
        "am",
        "start",
        "-a",
        "android.intent.action.VIEW",
        "-d",
        uri,
        "-t",
        mime,
    ]
}

/// Build the `DocumentsProvider` document ID for a path in shared storage.
fn external_storage_document_id(path: &str) -> String {
    let relative = path
        .strip_prefix("/sdcard/")
        .or_else(|| path.strip_prefix("/storage/emulated/0/"))
        .unwrap_or_default();
    let encoded = relative
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F");
    format!("primary%3A{encoded}")
}

/// `am start` can exit successfully while reporting that nothing handled the
/// intent, so check its output as well as the exit status.
fn am_start_failed(output: &str) -> bool {
    let lowered = output.to_ascii_lowercase();
    lowered.contains("error")
        || lowered.contains("activity not started")
        || lowered.contains("no component found")
        || lowered.contains("inaccessible")
        || lowered.contains("not found")
}

/// Reject paths that would escape Android shared storage or that ADB cannot
/// safely forward as one argument.
fn validate_shared_remote_path(remote: &str) -> Result<(), AdbError> {
    let cleaned =
        remote.strip_suffix("/.").map_or(
            remote,
            |prefix| if prefix.is_empty() { "/" } else { prefix },
        );
    let valid = cleaned.starts_with("/sdcard/")
        || cleaned.starts_with("/storage/emulated/0/")
        || matches!(cleaned, "/sdcard" | "/storage/emulated/0");
    if !valid || cleaned.contains('\0') || cleaned.split('/').any(|part| part == "..") {
        return Err(AdbError::Command {
            command: "adb -s <serial> shell/push/pull".to_owned(),
            details: format!("refusing to use `{remote}` outside Android shared storage"),
        });
    }
    Ok(())
}

fn validate_transfer_path(path: &str) -> Result<(), AdbError> {
    let cleaned = path
        .strip_suffix("/.")
        .map_or(path, |prefix| if prefix.is_empty() { "/" } else { prefix });
    if cleaned.is_empty() || cleaned.contains('\0') {
        return Err(AdbError::Command {
            command: "adb -s <serial> push/pull".to_owned(),
            details: "empty or invalid transfer path".to_owned(),
        });
    }
    Ok(())
}

/// Mirror ADB's key pair from the private `HOME` into the Android user home.
/// See [`AdbIsolation::ensure_key_mirror`].
pub fn mirror_adb_keys(home: &Path, user_home: &Path) -> Result<(), AdbError> {
    let source = home.join(".android");
    let destination = user_home.join(".android");
    for name in ["adbkey", "adbkey.pub"] {
        let from = source.join(name);
        let Ok(contents) = fs::read(&from) else {
            continue;
        };
        fs::create_dir_all(&destination).map_err(|source| {
            AdbError::Isolation(format!(
                "could not create {}: {source}",
                destination.display()
            ))
        })?;
        let to = destination.join(name);
        if fs::read(&to).ok().as_deref() != Some(contents.as_slice()) {
            fs::write(&to, &contents).map_err(|source| {
                AdbError::Isolation(format!("could not write {}: {source}", to.display()))
            })?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if name == "adbkey" { 0o600 } else { 0o644 };
            fs::set_permissions(&to, fs::Permissions::from_mode(mode)).map_err(|source| {
                AdbError::Isolation(format!(
                    "could not set permissions on {}: {source}",
                    to.display()
                ))
            })?;
        }
    }
    Ok(())
}

fn validate_serial(serial: &str) -> Result<(), AdbError> {
    if serial.is_empty() || serial.starts_with('-') || serial.contains(char::is_whitespace) {
        return Err(AdbError::Command {
            command: "adb -s <serial>".to_owned(),
            details: format!("invalid device serial `{serial}`"),
        });
    }
    Ok(())
}

/// Android package names are dot-separated identifiers. Restricting them to
/// this ASCII set also keeps them safe when ADB forwards them to the guest
/// shell.
#[must_use]
pub fn valid_package_name(package: &str) -> bool {
    !package.is_empty()
        && package.split('.').all(|segment| {
            let mut characters = segment.chars();
            characters
                .next()
                .is_some_and(|character| character.is_ascii_alphabetic())
                && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
}

fn validate_package(package: &str) -> Result<(), AdbError> {
    if valid_package_name(package) {
        Ok(())
    } else {
        Err(AdbError::Command {
            command: "adb -s <serial> shell am start".to_owned(),
            details: format!("invalid Android package name `{package}`"),
        })
    }
}

fn valid_component(component: &str) -> bool {
    let Some((package, activity)) = component.split_once('/') else {
        return false;
    };
    valid_package_name(package)
        && !activity.is_empty()
        && !activity.ends_with('.')
        && activity.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '$')
        })
}

fn parse_component(output: &str) -> Option<String> {
    output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| valid_component(line))
        .map(str::to_owned)
}

fn launch_failed(output: &str) -> bool {
    [
        "Error:",
        "Error type",
        "Exception",
        "No activities found",
        "Events injected: 0",
    ]
    .iter()
    .any(|needle| output.contains(needle))
}

fn parse_version(output: &str) -> AdbVersion {
    let raw = output.trim().to_owned();
    let mut bridge_version = None;
    let mut tool_version = None;
    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Android Debug Bridge version ") {
            bridge_version = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("Version ") {
            tool_version = Some(value.to_owned());
        }
    }
    AdbVersion {
        bridge_version,
        tool_version,
        raw,
    }
}

fn parse_devices(output: &str) -> Vec<AdbDevice> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with("List of devices attached")
                || line.starts_with('*')
                || line.starts_with("adb server")
            {
                return None;
            }

            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_owned();
            let raw_state = parts.next()?;
            let state = if raw_state == "no" && line.contains("no permissions") {
                "no_permissions".to_owned()
            } else {
                raw_state.to_owned()
            };
            let details = parts
                .filter_map(|part| {
                    part.split_once(':')
                        .map(|(key, value)| (key.to_owned(), value.to_owned()))
                })
                .collect::<BTreeMap<_, _>>();
            Some(AdbDevice {
                serial,
                state,
                details,
            })
        })
        .collect()
}

/// A policy hides both bars when it either targets full immersive mode or
/// explicitly hides the status and navigation bars for the requested package.
/// `None` means the wildcard policy that applies to every app.
fn policy_control_hides_bars_for(value: &str, package: Option<&str>) -> bool {
    let target = package.unwrap_or("*");
    let matches = |key: &str| {
        value.trim().split(':').any(|entry| {
            entry.split_once('=').is_some_and(|(candidate, packages)| {
                candidate.trim() == key && packages.split(',').any(|name| name.trim() == target)
            })
        })
    };
    matches("immersive.full") || (matches("immersive.status") && matches("immersive.navigation"))
}

fn policy_control_cleared(value: &str) -> bool {
    matches!(value.trim(), "" | "null")
}

fn parse_props(output: &str) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    for line in output.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once("]: [") else {
            continue;
        };
        let key = key.trim_start_matches('[').trim();
        let value = value.strip_suffix(']').unwrap_or(value).trim();
        if !key.is_empty() {
            props.insert(key.to_owned(), value.to_owned());
        }
    }
    props
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_console_ko_reply() {
        assert!(emulator_kill_rejected("KO: unknown command, try 'help'\n"));
        assert!(!emulator_kill_rejected("OK\n"));
        assert!(!emulator_kill_rejected(""));
    }

    #[test]
    fn parses_adb_version() {
        let output = "Android Debug Bridge version 1.0.41\nVersion 37.0.0-android-tools\nInstalled as /usr/bin/adb\n";
        let version = parse_version(output);
        assert_eq!(version.bridge_version.as_deref(), Some("1.0.41"));
        assert_eq!(
            version.tool_version.as_deref(),
            Some("37.0.0-android-tools")
        );
        assert_eq!(
            version.summary(),
            "ADB 1.0.41, platform-tools 37.0.0-android-tools"
        );
    }

    #[test]
    fn parses_devices_with_details() {
        let output = "List of devices attached\nemulator-5554 device product:sdk_phone_x86 model:sdk_phone_x86 transport_id:1\n192.168.1.2:5555 unauthorized\n\n";
        let devices = parse_devices(output);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].state, "device");
        assert_eq!(
            devices[0].details.get("model").map(String::as_str),
            Some("sdk_phone_x86")
        );
        assert_eq!(devices[1].state, "unauthorized");
    }

    #[test]
    fn parses_no_permissions_state() {
        let output = "List of devices attached\nabc no permissions (user in plugdev group); see [http://developer.android.com/tools/device.html]\n";
        let devices = parse_devices(output);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].state, "no_permissions");
    }

    #[test]
    fn parses_getprop_output() {
        let output = "[sys.boot_completed]: [1]\n[ro.build.version.sdk]: [34]\n[ro.product.cpu.abi]: [x86_64]\n";
        let props = parse_props(output);
        assert_eq!(
            props.get("sys.boot_completed").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            props.get("ro.build.version.sdk").map(String::as_str),
            Some("34")
        );
        assert_eq!(
            props.get("ro.product.cpu.abi").map(String::as_str),
            Some("x86_64")
        );
    }

    #[test]
    fn rejects_bad_serials_before_running_adb() {
        assert!(validate_serial("").is_err());
        assert!(validate_serial("-oops").is_err());
        assert!(validate_serial("two words").is_err());
        assert!(validate_serial("emulator-5554").is_ok());
    }

    #[test]
    fn reads_natural_panel_orientation() {
        assert_eq!(
            parse_natural_landscape("Physical size: 1080x1920\n"),
            Some(false)
        );
        assert_eq!(
            parse_natural_landscape("Physical size: 1920x1080\n"),
            Some(true)
        );
        assert_eq!(
            parse_natural_landscape("Physical size: 1080x1920\nOverride size: 720x1280\n"),
            Some(false)
        );
        assert_eq!(parse_natural_landscape("error: no display"), None);
    }

    #[test]
    fn parses_task_ids_from_stack_list() {
        let output = "Stack id=1 bounds=[0,0][1920,1080] displayId=0 userId=0\n\
                      taskId=231: com.android.dialer/com.android.dialer.main.impl.MainActivity bounds=[0,0][1920,1080] userId=0 visible= true\n\
                      taskId=12: com.mojang.minecraftpe/com.mojang.minecraftpe.MainActivity bounds=[0,0][1920,1080] userId=0 visible= true\n";
        assert_eq!(
            parse_task_id_from_stack_list(output, "com.mojang.minecraftpe"),
            Some(12)
        );
        assert_eq!(
            parse_task_id_from_stack_list(output, "com.android.dialer"),
            Some(231)
        );
        assert_eq!(
            parse_task_id_from_stack_list(output, "com.example.missing"),
            None
        );
    }

    #[test]
    fn parses_task_ids_from_dumpsys() {
        let output = "  * Task{8f3a1c #12 type=standard A=com.mojang.minecraftpe U=0 visible=true mode=fullscreen}\n\
                      * Task{8f3a1d #13 type=standard A=com.android.settings U=0 visible=false}\n";
        assert_eq!(
            parse_task_id_from_dumpsys(output, "com.mojang.minecraftpe"),
            Some(12)
        );
        assert_eq!(
            parse_task_id_from_dumpsys(output, "com.example.missing"),
            None
        );
        // A package name that is only a prefix of another package must not
        // match.
        assert_eq!(parse_task_id_from_dumpsys(output, "com.mojang"), None);
    }

    #[test]
    fn mirrors_adb_keys_into_the_android_user_home() {
        let root = std::env::temp_dir().join(format!("bd-key-mirror-{}", std::process::id()));
        let home = root.join("home");
        let user_home = root.join("user");
        fs::create_dir_all(home.join(".android")).expect("home .android");
        fs::write(home.join(".android").join("adbkey"), b"private key").expect("key");
        fs::write(home.join(".android").join("adbkey.pub"), b"public key").expect("pubkey");
        mirror_adb_keys(&home, &user_home).expect("first mirror");
        mirror_adb_keys(&home, &user_home).expect("idempotent mirror");
        assert_eq!(
            fs::read(user_home.join(".android").join("adbkey")).expect("mirrored key"),
            b"private key"
        );
        assert_eq!(
            fs::read(user_home.join(".android").join("adbkey.pub")).expect("mirrored pubkey"),
            b"public key"
        );
        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn encodes_external_storage_document_ids() {
        assert_eq!(
            external_storage_document_id("/sdcard/Download"),
            "primary%3ADownload"
        );
        assert_eq!(
            external_storage_document_id(
                "/storage/emulated/0/Android/data/com.mojang.minecraftpe/files"
            ),
            "primary%3AAndroid%2Fdata%2Fcom.mojang.minecraftpe%2Ffiles"
        );
        assert!(am_start_failed("Error type 3: Activity not started"));
        assert!(am_start_failed(
            "/system/bin/sh: shell: inaccessible or not found"
        ));
        assert!(!am_start_failed(
            "Starting: Intent { act=android.intent.action.VIEW }"
        ));
    }

    #[test]
    fn opens_shared_folders_with_documentsui_directory_intent() {
        let (uri, mime) = &folder_view_intents("/sdcard/Download")[0];
        assert_eq!(
            uri,
            "content://com.android.externalstorage.documents/document/primary%3ADownload"
        );
        assert_eq!(mime, &"vnd.android.document/directory");

        let (minecraft_uri, _) =
            &folder_view_intents("/sdcard/Android/data/com.mojang.minecraftpe/files")[0];
        assert_eq!(
            minecraft_uri,
            "content://com.android.externalstorage.documents/document/primary%3AAndroid%2Fdata%2Fcom.mojang.minecraftpe%2Ffiles"
        );

        // `Adb::shell` adds `shell` itself; a duplicate would run
        // `adb shell shell am start ...` and never open the folder.
        let args = am_start_view_args(uri, mime);
        assert_eq!(args[0], "am");
        assert!(!args.contains(&"shell"));
    }

    #[test]
    fn restricts_file_transfers_to_shared_android_storage() {
        assert!(validate_shared_remote_path("/sdcard/Download").is_ok());
        assert!(validate_shared_remote_path("/sdcard/Download/.").is_ok());
        assert!(
            validate_shared_remote_path(
                "/storage/emulated/0/Android/data/com.mojang.minecraftpe/files"
            )
            .is_ok()
        );
        assert!(validate_shared_remote_path("/data/data/com.mojang.minecraftpe").is_err());
        assert!(validate_shared_remote_path("/sdcard/../data").is_err());
        assert!(validate_shared_remote_path("relative/path").is_err());
    }

    #[test]
    fn validates_android_package_names() {
        assert!(valid_package_name("com.mojang.minecraftpe"));
        assert!(valid_package_name("com.android.settings"));
        assert!(valid_package_name("android"));
        assert!(!valid_package_name(""));
        assert!(!valid_package_name(".com.example"));
        assert!(!valid_package_name("com..example"));
        assert!(!valid_package_name("com.example;rm"));
        assert!(!valid_package_name("com.1example"));
        assert!(!valid_package_name("com.example/app"));
    }

    #[test]
    fn parses_launcher_components() {
        let output = "priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=true\ncom.mojang.minecraftpe/com.mojang.minecraftpe.MainActivity\n";
        assert_eq!(
            parse_component(output).as_deref(),
            Some("com.mojang.minecraftpe/com.mojang.minecraftpe.MainActivity")
        );
        assert_eq!(parse_component("No activity found\n").as_deref(), None);
        assert_eq!(
            parse_component("com.example/.Main; rm -rf /\n").as_deref(),
            None
        );
    }

    #[test]
    fn detects_failed_launch_output() {
        assert!(launch_failed(
            "Error type 3\nError: Activity class does not exist"
        ));
        assert!(launch_failed(
            "** No activities found to run, monkey aborted."
        ));
        assert!(!launch_failed("Status: ok\nActivity: com.example/.Main"));
    }

    #[test]
    fn recognizes_immersive_policy_values() {
        assert!(policy_control_hides_bars_for("immersive.full=*", None));
        assert!(policy_control_hides_bars_for(
            "immersive.status=*:immersive.navigation=*",
            None
        ));
        assert!(!policy_control_hides_bars_for(
            "immersive.full=com.mojang.minecraftpe",
            None
        ));
        assert!(!policy_control_hides_bars_for("immersive.status=*", None));
        assert!(!policy_control_hides_bars_for(
            "immersive.navigation=*",
            None
        ));
        assert!(!policy_control_hides_bars_for("null", None));
        assert!(!policy_control_hides_bars_for("", None));
    }

    #[test]
    fn recognizes_package_scoped_immersive_policy() {
        assert!(policy_control_hides_bars_for(
            "immersive.full=com.mojang.minecraftpe",
            Some("com.mojang.minecraftpe")
        ));
        assert!(policy_control_hides_bars_for(
            "immersive.status=com.mojang.minecraftpe:immersive.navigation=com.mojang.minecraftpe",
            Some("com.mojang.minecraftpe")
        ));
        assert!(!policy_control_hides_bars_for(
            "immersive.full=com.android.settings",
            Some("com.mojang.minecraftpe")
        ));
        assert!(!policy_control_hides_bars_for(
            "immersive.status=com.mojang.minecraftpe",
            Some("com.mojang.minecraftpe")
        ));
        assert!(!policy_control_hides_bars_for(
            "immersive.full=*",
            Some("com.mojang.minecraftpe")
        ));
    }

    #[test]
    fn recognizes_a_cleared_policy() {
        assert!(policy_control_cleared("null"));
        assert!(policy_control_cleared(" null \n"));
        assert!(policy_control_cleared(""));
        assert!(!policy_control_cleared("immersive.full=*"));
    }

    #[test]
    fn rejects_the_shared_adb_port() {
        let isolation = AdbIsolation {
            home: PathBuf::from("/tmp/bd/home"),
            user_home: PathBuf::from("/tmp/bd/user"),
            tmp_dir: PathBuf::from("/tmp/bd/tmp"),
            server_port: 5037,
        };
        assert!(isolation.validate().is_err());
    }

    #[test]
    fn isolation_environment_is_project_local() {
        let isolation = AdbIsolation {
            home: PathBuf::from("/tmp/bd/home"),
            user_home: PathBuf::from("/tmp/bd/user"),
            tmp_dir: PathBuf::from("/tmp/bd/tmp"),
            server_port: 21_337,
        };
        isolation.validate().expect("valid isolation");
        let env: BTreeMap<_, _> = isolation.env_pairs().into_iter().collect();
        assert_eq!(
            env.get("HOME").map(OsString::as_os_str),
            Some(Path::new("/tmp/bd/home").as_os_str())
        );
        assert_eq!(
            env.get("ANDROID_USER_HOME").map(OsString::as_os_str),
            Some(Path::new("/tmp/bd/user").as_os_str())
        );
        assert_eq!(
            env.get("ANDROID_ADB_SERVER_PORT").map(OsString::as_os_str),
            Some(OsString::from("21337").as_os_str())
        );
    }

    #[test]
    fn discovers_only_inside_the_project_runtime() {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let runtime =
            std::env::temp_dir().join(format!("bd-adb-runtime-{}-{id}", std::process::id()));
        let platform_tools = runtime.join("platform-tools");
        std::fs::create_dir_all(&platform_tools).expect("runtime");
        let executable = platform_tools.join(if cfg!(windows) { "adb.exe" } else { "adb" });
        std::fs::write(&executable, b"not executed").expect("adb placeholder");
        let adb = Adb::discover_in(&runtime).expect("discover");
        assert_eq!(adb.path(), executable.as_path());
        let missing = Adb::discover_in(&runtime.join("missing")).expect_err("must fail");
        assert!(matches!(missing, AdbError::NotFound { .. }));
        let _ = std::fs::remove_dir_all(runtime);
    }
}
