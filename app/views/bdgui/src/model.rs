//! Application model: launcher state and the data types it manages.
//!
//! This module knows nothing about rendering. The controller mutates the state
//! and the view reads it through `pub(crate)` fields.

use crate::update::ReleaseInfo;
use bd_home::Home;
use eframe::egui;
use emulator_android::{
    AvdSpec, AvdSummary, AvdUsage, GamingHotkey, GpuMode, GuestFolder, GuestMemory, HotkeyWatcher,
    ScrcpyQuality,
};
use provision::android::{AndroidImage, AndroidTag};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Component {
    Adb,
    Emulator,
}

impl Component {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Adb => "Android platform-tools",
            Self::Emulator => "Android Emulator",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunPhase {
    Idle,
    Starting,
    Booting,
    Running,
    Stopping,
}

impl RunPhase {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Starting => "Starting emulator",
            Self::Booting => "Waiting for Android boot",
            Self::Running => "Android is running",
            Self::Stopping => "Stopping emulator",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Play,
    Installations,
    Settings,
    Activity,
}

impl Page {
    pub(crate) const ALL: [Self; 4] = [
        Self::Play,
        Self::Installations,
        Self::Settings,
        Self::Activity,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Installations => "Installations",
            Self::Settings => "Settings",
            Self::Activity => "Activity",
        }
    }

    pub(crate) fn subtitle(self) -> &'static str {
        match self {
            Self::Play => "Launch your Android installation.",
            Self::Installations => "Create, tune, or remove Android virtual devices.",
            Self::Settings => "Components and defaults for new installations.",
            Self::Activity => "Everything BedrockDroid did this session.",
        }
    }
}

/// Sections of the Settings page, shown one at a time as tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Components,
    Emulator,
    Updates,
    Images,
    Project,
}

impl SettingsTab {
    pub(crate) const ALL: [Self; 5] = [
        Self::Components,
        Self::Emulator,
        Self::Updates,
        Self::Images,
        Self::Project,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Components => "Components",
            Self::Emulator => "Emulator",
            Self::Updates => "Updates",
            Self::Images => "System images",
            Self::Project => "Project home",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EditState {
    pub(crate) name: String,
    pub(crate) api: String,
    pub(crate) tag: String,
    pub(crate) abi: String,
    pub(crate) memory_mib: u32,
    pub(crate) cpus: u8,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) density: u32,
    pub(crate) disk_gib: u32,
    pub(crate) orientation: String,
    pub(crate) gpu: GpuMode,
    pub(crate) auto_run_package: String,
}

impl EditState {
    pub(crate) fn from_summary(avd: &AvdSummary) -> Self {
        let defaults = AvdSpec::default();
        Self {
            name: avd.name.clone(),
            api: avd.api.clone().unwrap_or(defaults.api),
            tag: avd.tag.clone().unwrap_or(defaults.tag),
            abi: avd.abi.clone().unwrap_or(defaults.abi),
            memory_mib: avd.memory_mib.unwrap_or(defaults.memory_mib),
            cpus: avd.cpus.unwrap_or(defaults.cpus),
            width: avd.width.unwrap_or(defaults.width),
            height: avd.height.unwrap_or(defaults.height),
            density: avd.density.unwrap_or(defaults.density),
            disk_gib: avd.disk_gib.unwrap_or(defaults.disk_gib),
            orientation: avd.orientation.clone().unwrap_or(defaults.orientation),
            gpu: avd.gpu.unwrap_or(defaults.gpu),
            auto_run_package: avd.auto_run_package.clone().unwrap_or_default(),
        }
    }

    pub(crate) fn spec(&self) -> AvdSpec {
        AvdSpec {
            name: self.name.clone(),
            api: self.api.clone(),
            tag: self.tag.clone(),
            abi: self.abi.clone(),
            memory_mib: self.memory_mib,
            cpus: self.cpus,
            width: self.width,
            height: self.height,
            density: self.density,
            disk_gib: self.disk_gib,
            orientation: self.orientation.clone(),
            gpu: self.gpu,
            auto_run_package: self.auto_run_package.trim().to_owned(),
        }
    }

    pub(crate) fn tag_label(&self) -> &'static str {
        match self.tag.as_str() {
            "google_apis" => "Google APIs",
            "google_apis_playstore" => "Google Play",
            _ => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchTarget {
    /// Boot Android and start Minecraft.
    Minecraft,
    /// Boot Android without starting an app.
    Android,
}

pub(crate) enum InstallationAction {
    Play(String),
    OpenAndroid(String),
    Edit(String),
    Delete(String),
    Select(String),
}

#[derive(Clone)]
pub(crate) struct Config {
    pub(crate) name: String,
    pub(crate) api: String,
    pub(crate) tag: AndroidTag,
    pub(crate) abi: String,
    pub(crate) memory_mib: u32,
    pub(crate) cpus: u8,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) density: u32,
    pub(crate) disk_gib: u32,
    pub(crate) orientation: String,
    pub(crate) auto_run_package: String,
    pub(crate) headless: bool,
}

impl Default for Config {
    fn default() -> Self {
        let defaults = emulator_android::AvdSpec::default();
        Self {
            name: defaults.name,
            api: defaults.api,
            tag: AndroidTag::GooglePlay,
            abi: defaults.abi,
            memory_mib: emulator_android::DEFAULT_MEMORY_MIB,
            cpus: emulator_android::DEFAULT_CPUS,
            width: emulator_android::DEFAULT_WIDTH,
            height: emulator_android::DEFAULT_HEIGHT,
            density: emulator_android::DEFAULT_DENSITY,
            disk_gib: emulator_android::DEFAULT_DISK_GIB,
            orientation: defaults.orientation,
            // The GUI no longer asks for an auto-run package; Play always
            // starts Minecraft, and new AVDs keep the same default for CLI use.
            auto_run_package: emulator_android::MINECRAFT_PACKAGE.to_owned(),
            headless: false,
        }
    }
}

impl Config {
    pub(crate) fn spec(&self, gpu: GpuMode) -> AvdSpec {
        AvdSpec {
            name: self.name.trim().to_owned(),
            api: self.api.trim().to_owned(),
            tag: self.tag.id().to_owned(),
            abi: self.abi.trim().to_owned(),
            memory_mib: self.memory_mib,
            cpus: self.cpus,
            width: self.width,
            height: self.height,
            density: self.density,
            disk_gib: self.disk_gib,
            orientation: self.orientation.clone(),
            gpu,
            auto_run_package: self.auto_run_package.trim().to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct LauncherSettings {
    pub(crate) gpu: GpuMode,
    /// Start windowed launches fullscreen after Android boots.
    pub(crate) fullscreen: bool,
    /// Use scrcpy for the Play window and UHID mouse, keyboard, and gamepad
    /// input. This is the default: the emulator window maps mouse to touch and
    /// does not expose real HID devices to the guest. Guest audio still reaches
    /// the host through the emulator's audio backend in either mode.
    pub(crate) use_scrcpy: bool,
    /// Disable unused guest apps before Play to free RAM for the game.
    pub(crate) freeze_apps: bool,
    /// scrcpy stream resolution and frame-rate preset.
    pub(crate) scrcpy_quality: ScrcpyQuality,
    /// Guest RAM and vCPU profile for Play.
    pub(crate) guest_memory: GuestMemory,
    /// Check the official GitHub releases when the launcher starts.
    pub(crate) check_updates_on_start: bool,
    /// Release tag whose update prompt was dismissed with Ignore.
    pub(crate) ignored_update_version: Option<String>,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            gpu: GpuMode::Auto,
            fullscreen: true,
            use_scrcpy: true,
            freeze_apps: true,
            scrcpy_quality: ScrcpyQuality::Auto,
            guest_memory: GuestMemory::Auto,
            check_updates_on_start: true,
            ignored_update_version: None,
        }
    }
}

impl LauncherSettings {
    pub(crate) fn load(home: &Home) -> Result<Self, String> {
        let path = home.launcher_settings_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub(crate) fn save(&self, home: &Home) -> Result<(), String> {
        home.ensure_layout().map_err(|error| error.to_string())?;
        let path = home.launcher_settings_path();
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| format!("could not encode launcher settings: {error}"))?;
        std::fs::write(&path, format!("{text}\n"))
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}

#[derive(Clone)]
pub(crate) struct InstalledImage {
    pub(crate) api: String,
    pub(crate) tag: AndroidTag,
    pub(crate) abi: String,
    pub(crate) revision: String,
}

impl InstalledImage {
    pub(crate) fn label(&self) -> String {
        format!(
            "Android {} · {} · {}",
            self.api,
            self.tag.display(),
            self.abi
        )
    }

    pub(crate) fn matches(&self, api: &str, tag: AndroidTag, abi: &str) -> bool {
        self.api == api && self.tag == tag && self.abi == abi
    }
}

#[derive(Clone, Default)]
pub(crate) struct StatusSnapshot {
    pub(crate) adb: bool,
    pub(crate) emulator: bool,
    pub(crate) emulator_revision: Option<String>,
    pub(crate) images: Vec<InstalledImage>,
    pub(crate) images_error: Option<String>,
    pub(crate) avds: Vec<AvdSummary>,
    /// Major version of scrcpy in the project runtime or on `PATH`, or `None`
    /// when it is missing.
    pub(crate) scrcpy_major: Option<u32>,
}

impl StatusSnapshot {
    pub(crate) fn all_ready(&self) -> bool {
        self.adb && self.emulator && !self.images.is_empty()
    }
}

pub(crate) struct LicenseDialog {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) reply: mpsc::Sender<bool>,
}

#[derive(Debug, Clone)]
pub(crate) enum UpdateStatus {
    Idle,
    Checking,
    UpToDate { latest: String },
    Available(ReleaseInfo),
    Ignored(ReleaseInfo),
    Failed(String),
}

pub(crate) enum Event {
    Stage(String),
    Log(String),
    License(LicenseDialog),
    Status(StatusSnapshot),
    CatalogLoaded(Vec<AndroidImage>),
    CatalogFailed(String),
    UpdateChecked {
        result: Result<ReleaseInfo, String>,
        manual: bool,
    },
    AvdCreated(String),
    Started {
        serial: String,
        log_dir: PathBuf,
        pid: u32,
    },
    Booted {
        details: String,
    },
    /// A gaming-mode hotkey was pressed on the emulator window.
    GamingHotkey(GamingHotkey),
    /// The emulator window hotkey listener is ready to be stored by the model.
    HotkeysReady(HotkeyWatcher),
    /// scrcpy is forwarding host input through UHID.
    InputReady {
        details: String,
    },
    /// Automatic input integration could not start; the windowed path is used.
    InputUnavailable {
        reason: String,
    },
    /// A gaming-mode transition completed on a background job.
    GamingMode {
        enabled: bool,
        result: Result<emulator_android::GamingModeState, String>,
    },
    Stopped {
        success: bool,
        details: String,
    },
    Done,
    Failed(String),
}

pub(crate) enum Job {
    RefreshStatus,
    SetupAll(AvdSpec),
    Install(Component),
    InstallImage(AndroidImage),
    Create(AvdSpec),
    Update {
        name: String,
        spec: AvdSpec,
    },
    Delete {
        name: String,
    },
    Launch {
        avd: String,
        repaint: egui::Context,
        headless: bool,
        gpu: GpuMode,
        orientation: String,
        auto_run: Option<String>,
        fullscreen: bool,
        /// Attach scrcpy UHID input instead of using the emulator window.
        integrated_input: bool,
        /// scrcpy stream preset when `integrated_input` is set.
        scrcpy_quality: ScrcpyQuality,
        /// Guest RAM and vCPU profile.
        guest_memory: GuestMemory,
        /// Disable unused guest apps to free RAM before the target app starts.
        freeze_apps: bool,
    },
    Stop {
        serial: String,
        pid: Option<u32>,
    },
    GamingMode {
        pid: u32,
        serial: String,
        enabled: bool,
    },
    /// Sync the staged PC folder into the guest and open it in Android.
    OpenInAndroid {
        folder: GuestFolder,
        serial: String,
    },
    /// Sync the guest folder into the staged PC folder and open it on the PC.
    OpenOnPc {
        folder: GuestFolder,
        serial: String,
    },
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct BedrockGui {
    /// Lets background threads request an immediate repaint without a timer.
    pub(crate) repaint: egui::Context,
    /// Rasterized launcher logo for the in-app top bar.
    pub(crate) logo: egui::TextureHandle,
    pub(crate) home: Home,
    pub(crate) config: Config,
    pub(crate) settings: LauncherSettings,
    pub(crate) status: StatusSnapshot,
    pub(crate) page: Page,
    /// Selected tab inside the Settings page.
    pub(crate) settings_tab: SettingsTab,
    pub(crate) selected_avd: String,
    /// Latest live RAM/CPU samples for every running VM.
    pub(crate) vm_usage: Vec<AvdUsage>,
    /// Samples arrive here from a background thread that owns the `/proc` scan.
    pub(crate) usage_rx: Option<mpsc::Receiver<Vec<AvdUsage>>>,
    /// Signals the background usage sampler to stop when a session ends.
    pub(crate) usage_stop: Option<Arc<AtomicBool>>,
    pub(crate) creating: bool,
    pub(crate) edit: Option<EditState>,
    pub(crate) delete_confirm: Option<String>,
    pub(crate) log: Vec<String>,
    pub(crate) busy: Option<String>,
    pub(crate) catalog: Option<Vec<AndroidImage>>,
    pub(crate) catalog_choice: Option<usize>,
    pub(crate) catalog_error: Option<String>,
    pub(crate) catalog_loading: bool,
    pub(crate) update_status: UpdateStatus,
    pub(crate) update_prompt_open: bool,
    pub(crate) license: Option<LicenseDialog>,
    pub(crate) run_phase: RunPhase,
    pub(crate) run_avd: Option<String>,
    pub(crate) run_serial: Option<String>,
    pub(crate) run_pid: Option<u32>,
    pub(crate) run_headless: bool,
    /// Whether the running session forwards host input through scrcpy UHID.
    pub(crate) run_integrated: bool,
    /// Human-readable description of the active input bridge.
    pub(crate) run_input_details: String,
    /// Whether gaming mode (immersive bars + pointer capture) is on.
    pub(crate) gaming: bool,
    /// Guards against overlapping F11/ESC transitions.
    pub(crate) gaming_pending: bool,
    /// Owns the X11 key grabs; dropping it releases them.
    pub(crate) hotkeys: Option<HotkeyWatcher>,
    pub(crate) run_details: String,
    pub(crate) tx: mpsc::Sender<Event>,
    pub(crate) rx: mpsc::Receiver<Event>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_scrcpy_uhid_input() {
        let settings: LauncherSettings = serde_json::from_str("{}").expect("empty settings object");
        assert!(settings.use_scrcpy);
        assert_eq!(settings.scrcpy_quality, ScrcpyQuality::Auto);
        assert_eq!(settings.guest_memory, GuestMemory::Auto);
    }

    #[test]
    fn guest_memory_round_trips() {
        let settings: LauncherSettings =
            serde_json::from_str(r#"{"gpu":"auto","fullscreen":true,"guest_memory":"compact"}"#)
                .expect("settings object");
        assert_eq!(settings.guest_memory, GuestMemory::Compact);
    }

    #[test]
    fn legacy_settings_use_scrcpy_uhid_input() {
        let settings: LauncherSettings =
            serde_json::from_str(r#"{"gpu":"auto","fullscreen":false}"#)
                .expect("legacy settings object");
        assert!(settings.use_scrcpy);
        assert!(!settings.fullscreen);
        assert_eq!(settings.scrcpy_quality, ScrcpyQuality::Auto);
    }

    #[test]
    fn new_installations_default_to_minecraft() {
        assert_eq!(
            Config::default().auto_run_package,
            emulator_android::MINECRAFT_PACKAGE
        );
    }

    #[test]
    fn scrcpy_quality_round_trips() {
        let settings: LauncherSettings = serde_json::from_str(
            r#"{"gpu":"auto","fullscreen":true,"scrcpy_quality":"performance"}"#,
        )
        .expect("settings object");
        assert_eq!(settings.scrcpy_quality, ScrcpyQuality::Performance);
    }

    #[test]
    fn explicit_scrcpy_opt_out_is_preserved() {
        let settings: LauncherSettings =
            serde_json::from_str(r#"{"gpu":"host","fullscreen":true,"use_scrcpy":false}"#)
                .expect("settings object");
        assert!(!settings.use_scrcpy);
    }

    #[test]
    fn update_settings_default_and_round_trip() {
        let legacy: LauncherSettings = serde_json::from_str(r#"{"gpu":"auto","fullscreen":true}"#)
            .expect("legacy settings object");
        assert!(legacy.check_updates_on_start);
        assert_eq!(legacy.ignored_update_version, None);

        let mut settings = legacy;
        settings.check_updates_on_start = false;
        settings.ignored_update_version = Some("v0.2.0".to_owned());
        let encoded = serde_json::to_string(&settings).expect("settings JSON");
        let decoded: LauncherSettings = serde_json::from_str(&encoded).expect("settings object");
        assert!(!decoded.check_updates_on_start);
        assert_eq!(decoded.ignored_update_version.as_deref(), Some("v0.2.0"));
    }
}
