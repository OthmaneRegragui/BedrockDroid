//! Project-local Android Emulator discovery, AVD management, and lifecycle.
//!
//! The official Android Emulator is an SDK component, not system QEMU. This
//! crate keeps its AVDs, configuration, logs, and ADB registration inside the
//! BedrockDroid home. It never searches `~/.android`, an Android Studio SDK, or
//! `PATH`.

mod avd;
mod environment;
mod error;
mod fs;
mod gaming;
mod guest_files;
mod launch;
mod play;
mod resolution;
mod usage;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(test)]
mod tests;

pub use avd::{
    Avd, AvdSpec, AvdSummary, GpuMode, create_avd, delete_avd, list_avds, set_avd_launch_params,
    set_avd_resolution, update_avd,
};
pub use environment::{
    EmulatorEnvironment, EmulatorInstallation, EmulatorManifest, discover,
    ensure_sdk_platform_tools, parse_version_output, probe_version,
};
pub use error::EmulatorError;
pub use gaming::{
    FullscreenWatcher, GamingHotkey, GamingModeState, HotkeyWatcher, capture_pointer,
    release_pointer_capture, set_fullscreen, set_gaming_mode,
};
pub use guest_files::{
    FileTransferReport, GuestFolder, TransferDirection, open_host_dir, sync_and_open_in_android,
    sync_and_open_on_pc, transfer_files,
};
pub use launch::{
    EmulatorExit, EmulatorRunPaths, LaunchOptions, RunningEmulator, guest_vsync_hz, host_vsync_hz,
    isolated_adb, start, terminate_process,
};
pub use play::{
    GuestMemory, GuestMemoryPlan, MachineProfile, PLAY_FREEZE_PACKAGES, PLAY_KEEP_PACKAGES,
    PLAY_STOP_LAUNCHERS, PLAY_UNINSTALL_PACKAGES, PlayEvent, PlayMode, PlayOptions, PlayReport,
    RestoreReport, SCRCPY_PINNED_MAJOR, SCRCPY_PINNED_RELEASE, ScrcpyInstallation, ScrcpyQuality,
    build_scrcpy_args, ensure_launch_packages, find_scrcpy, find_scrcpy_in, parse_scrcpy_version,
    play, restore_play_apps, scrcpy_install_hint,
};
pub use resolution::{
    DEFAULT_MAX_HEIGHT, DEFAULT_MAX_WIDTH, ResolutionChoice, ResolutionPlan, density_for,
    fit_preserving_aspect, orient_panel, parse_max_resolution, parse_resolution_arg,
    resolve as resolve_resolution,
};
pub use usage::{AvdUsage, UsageMonitor};

#[cfg(windows)]
pub const EXECUTABLE_NAME: &str = "emulator.exe";
#[cfg(not(windows))]
pub const EXECUTABLE_NAME: &str = "emulator";

pub const DEFAULT_MEMORY_MIB: u32 = 2048;
pub const DEFAULT_CPUS: u8 = 2;
pub const DEFAULT_WIDTH: u32 = 1080;
pub const DEFAULT_HEIGHT: u32 = 1920;
pub const DEFAULT_DENSITY: u32 = 240;
pub const DEFAULT_DISK_GIB: u32 = 6;
pub const DEFAULT_BOOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
/// Android package launched by the GUI Play action and stored by new AVDs.
pub const MINECRAFT_PACKAGE: &str = "com.mojang.minecraftpe";
pub const MIN_PORT: u16 = 5554;
pub const MAX_PORT: u16 = 5584;
