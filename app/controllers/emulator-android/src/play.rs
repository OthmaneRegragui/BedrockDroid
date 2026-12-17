//! Headless emulator plus scrcpy play workflow.
//!
//! The emulator owns the Android device and scrcpy is only the display/input
//! client. Every process is started with an argv vector, and the private ADB
//! environment is passed to scrcpy so it cannot attach to the host's shared
//! ADB server.

use crate::{
    EmulatorError, EmulatorExit, GpuMode, LaunchOptions, RunningEmulator, host_vsync_hz,
    isolated_adb, start,
};
use android_adb::{Adb, AndroidDeviceInfo};
use bd_home::Home;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const SCRCPY_INSTALL_HINT: &str = "sudo dnf install scrcpy";

/// The newest scrcpy release built against SDL2.
///
/// The emulator's H.264 encoder converts the guest framebuffer to BT.601
/// limited-range YUV and leaves the SPS `video_signal_type` unset. SDL2 always
/// decodes such a stream with BT.601 coefficients, which matches the encoder.
/// scrcpy 4.0 migrated to SDL3, which treats an unspecified colorspace as
/// BT.709 limited and visibly shifts every hue. This release also carries UHID
/// mouse, keyboard, and gamepad support, so it keeps the full input bridge.
pub const SCRCPY_PINNED_RELEASE: &str = "v3.3.4";

/// Major version of [`SCRCPY_PINNED_RELEASE`].
///
/// Any 3.x client is SDL2-based and color-compatible; newer majors are kept
/// only as a fallback when no 3.x client can be installed.
pub const SCRCPY_PINNED_MAJOR: u32 = 3;

#[derive(Debug, Clone)]
pub struct ScrcpyInstallation {
    pub path: PathBuf,
    pub major: u32,
}

/// Video presets for the scrcpy stream. The guest encodes the stream in
/// software, so lowering the longest edge and frame rate leaves more vCPU time
/// for the game and keeps input latency down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrcpyQuality {
    /// Detect the machine and pick the lowest-latency preset that can hold
    /// 60 fps. Resolves to `Balanced` when the host and guest have headroom,
    /// and to `Performance` on constrained machines. High and Ultra are manual
    /// choices for sharpness because the guest encodes in software.
    #[default]
    Auto,
    /// Small and light: 960 px, 30 fps.
    Performance,
    /// Default balance: 1280 px, 60 fps.
    Balanced,
    /// Sharper text and 3D: 1920 px, 60 fps.
    High,
    /// Maximum sharpness on a high-DPI monitor: 2560 px, 60 fps.
    Ultra,
}

impl ScrcpyQuality {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Performance,
        Self::Balanced,
        Self::High,
        Self::Ultra,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (best for this machine)",
            Self::Performance => "Performance (960 px, 30 fps)",
            Self::Balanced => "Balanced (1280 px, 60 fps)",
            Self::High => "High (1920 px, 60 fps)",
            Self::Ultra => "Ultra (2560 px, 60 fps)",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "Detects host CPUs, host RAM, and the AVD's vCPUs, then picks the lowest-latency preset that can hold 60 fps: Balanced when there is headroom, Performance when the guest would be starved. High and Ultra stay manual choices for sharper text."
            }
            Self::Performance => {
                "Smallest stream at 6 Mbps and a 1280 px guest panel; best for slow hosts."
            }
            Self::Balanced => {
                "Recommended. 12 Mbps keeps text readable while leaving headroom for the guest."
            }
            Self::High => {
                "Sharp 1080p stream at 32 Mbps. The guest spends more CPU encoding, so the game may run slower."
            }
            Self::Ultra => {
                "2560 px guest panel and stream at 48 Mbps. Sharpest on a 4K monitor, but the guest renders and encodes four times the pixels of Balanced."
            }
        }
    }

    #[must_use]
    pub fn max_size(self) -> u32 {
        match self {
            // Callers resolve Auto before building scrcpy arguments; these
            // fallbacks keep the accessors total.
            Self::Auto | Self::Balanced => 1280,
            Self::Performance => 960,
            Self::High => 1920,
            Self::Ultra => 2560,
        }
    }

    #[must_use]
    pub fn max_fps(self) -> u32 {
        match self {
            Self::Performance => 30,
            Self::Auto | Self::Balanced | Self::High | Self::Ultra => 60,
        }
    }

    /// scrcpy's default is 8 Mbps, which is visibly soft for a 1080p stream
    /// with detailed terrain. Scale the encoder budget with the resolution.
    #[must_use]
    pub fn bit_rate(self) -> u32 {
        match self {
            Self::Performance => 6_000_000,
            Self::Auto | Self::Balanced => 12_000_000,
            Self::High => 32_000_000,
            Self::Ultra => 48_000_000,
        }
    }

    /// Guest panel cap used by a fullscreen play launch.
    ///
    /// A larger guest panel is the only way to make a 4K fullscreen window
    /// sharper: scrcpy can only mirror what Android renders. Performance keeps
    /// the guest light, Balanced and High match 1080p, and Ultra raises the
    /// panel to 2560x1600 so the stream is upscaled less on a high-DPI monitor.
    #[must_use]
    pub fn panel_cap(self) -> (u32, u32) {
        match self {
            Self::Performance => (1280, 800),
            Self::Auto | Self::Balanced | Self::High => (1920, 1080),
            Self::Ultra => (2560, 1600),
        }
    }

    /// Resolution request for a fullscreen play launch.
    #[must_use]
    pub fn auto_resolution(self) -> crate::ResolutionChoice {
        let (max_width, max_height) = self.panel_cap();
        crate::ResolutionChoice::Auto {
            max_width,
            max_height,
        }
    }

    /// Resolve `Auto` against the host and one AVD.
    ///
    /// The guest encodes the stream in software, so a bigger panel costs guest
    /// vCPU time and measured *higher* latency on a fast host: 1920 px measured
    /// about 68 ms versus about 49 ms at 1280 px. `Auto` therefore never picks
    /// High or Ultra; they stay manual choices for sharpness. When the machine
    /// has headroom, `Balanced` keeps text readable at 1280 px and 60 fps.
    /// Otherwise `Performance` gives the guest a smaller, slower stream so the
    /// game itself keeps running.
    #[must_use]
    pub fn resolve(self, profile: MachineProfile) -> Self {
        match self {
            Self::Auto => {
                if profile.has_headroom() {
                    Self::Balanced
                } else {
                    Self::Performance
                }
            }
            fixed => fixed,
        }
    }
}

/// Minimum host logical CPUs for `Auto` to select Balanced. The guest, scrcpy's
/// software decode, the compositor, and the desktop each need a core, and a
/// partly idle core must remain for background work.
const BALANCED_MIN_HOST_CPUS: u32 = 6;

/// Host cores that must remain outside the guest. scrcpy's software H.264
/// decode, the compositor, and the desktop all compete with guest vCPUs.
const BALANCED_RESERVED_HOST_CPUS: u32 = 2;

/// Minimum host RAM for `Auto` to select Balanced.
const BALANCED_MIN_HOST_MEMORY_MIB: u32 = 7 * 1024;

/// Host RAM that must remain outside the guest. The AVD's configured memory is
/// an upper bound, but leaving room for page cache and the desktop keeps the
/// emulator's disk images from thrashing.
const BALANCED_RESERVED_HOST_MEMORY_MIB: u32 = 4 * 1024;

/// An AVD with fewer vCPUs cannot encode a 1280 px stream and run a game at the
/// same time.
const BALANCED_MIN_AVD_CPUS: u32 = 2;

/// Host and AVD facts used by [`ScrcpyQuality::Auto`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineProfile {
    /// Logical host CPUs. Always at least 1.
    pub host_cpus: u32,
    /// Total host RAM in MiB, or `0` when the platform does not report it.
    pub host_memory_mib: u32,
    /// vCPUs configured for the AVD.
    pub avd_cpus: u32,
    /// Guest RAM configured for the AVD, in MiB.
    pub avd_memory_mib: u32,
}

impl MachineProfile {
    /// Detect host capacity and combine it with the AVD's configured resources.
    #[must_use]
    pub fn detect(avd: &crate::AvdSummary) -> Self {
        let host = platform::detect_host_capacity();
        Self {
            host_cpus: host.logical_cpus,
            host_memory_mib: host.memory_mib,
            avd_cpus: avd.cpus.map_or(u32::from(crate::DEFAULT_CPUS), u32::from),
            avd_memory_mib: avd.memory_mib.unwrap_or(crate::DEFAULT_MEMORY_MIB),
        }
    }

    /// Whether this machine can afford the larger Balanced stream.
    ///
    /// Unknown memory (`0`) never disqualifies a machine: the host's CPU count
    /// is always available, and guessing a memory limit would silently downgrade
    /// platforms whose capacity this build cannot read.
    #[must_use]
    pub fn has_headroom(self) -> bool {
        let enough_cpus = self.host_cpus >= BALANCED_MIN_HOST_CPUS;
        let guest_has_cores = self.avd_cpus >= BALANCED_MIN_AVD_CPUS;
        let guest_leaves_cores =
            self.avd_cpus.saturating_add(BALANCED_RESERVED_HOST_CPUS) <= self.host_cpus;
        let enough_memory = self.host_memory_mib == 0
            || (self.host_memory_mib >= BALANCED_MIN_HOST_MEMORY_MIB
                && self
                    .avd_memory_mib
                    .saturating_add(BALANCED_RESERVED_HOST_MEMORY_MIB)
                    <= self.host_memory_mib);
        enough_cpus && guest_has_cores && guest_leaves_cores && enough_memory
    }

    /// One-line description for the Play log.
    #[must_use]
    pub fn describe(self) -> String {
        let memory = match self.host_memory_mib {
            0 => "unknown host RAM".to_owned(),
            mib => format!("{:.1} GiB host RAM", f64::from(mib) / 1024.0),
        };
        format!(
            "{} host CPUs, {memory}, {} guest vCPUs",
            self.host_cpus, self.avd_cpus
        )
    }
}

/// Guest RAM and vCPU profiles for Play.
///
/// The emulator's `-memory` and `-cores` flags override the AVD configuration
/// for one session without rewriting it, so the same installation can still be
/// opened with its configured resources through `bdctl emulator run` or the
/// emulator window. `Auto` is the default because a 4 GiB host cannot give
/// Android the 8 GiB an AVD may have been configured with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestMemory {
    /// Size the guest from the host's CPU count and RAM, capped at 4 GiB and
    /// four vCPUs. Unknown host memory keeps the AVD value.
    #[default]
    Auto,
    /// Smallest playable guest for a 4 GiB host.
    Compact,
    /// More room for Play Store downloads and Google Play services; intended
    /// for 6-8 GiB hosts.
    Balanced,
    /// Keep the AVD's configured RAM and vCPUs.
    Full,
}

impl GuestMemory {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Compact, Self::Balanced, Self::Full];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (fit this PC)",
            Self::Compact => "Compact (1.5 GiB, 2 vCPU)",
            Self::Balanced => "Balanced (3 GiB, 4 vCPU)",
            Self::Full => "Full (AVD configuration)",
        }
    }

    /// Short profile name for one-line status text.
    #[must_use]
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Compact => "compact",
            Self::Balanced => "balanced",
            Self::Full => "full",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "Reads total host RAM and logical CPUs, keeps about 2.5 GiB outside the guest for the desktop, scrcpy, and QEMU, and never gives Play more than 4 GiB or four vCPUs. A 4 GiB host gets the compact guest; larger hosts keep their AVD's smaller settings."
            }
            Self::Compact => {
                "1.5 GiB and two vCPUs with a zero background-process cache, the cached-app freezer, and aggressive cache trimming. Intended for a 4 GiB host; the Play Store and Google Play services still run."
            }
            Self::Balanced => {
                "3 GiB and four vCPUs for 6-8 GiB hosts. Leaves more memory for Play Store downloads and Google Play services while still keeping the host responsive."
            }
            Self::Full => {
                "Passes no memory override, so the AVD keeps its configured RAM and vCPUs. Use this on a large host or when the installation was already sized for the machine."
            }
        }
    }

    /// Resolve this profile against the host and one AVD.
    #[must_use]
    pub fn resolve(self, profile: MachineProfile) -> GuestMemoryPlan {
        let avd_memory_mib = if profile.avd_memory_mib == 0 {
            crate::DEFAULT_MEMORY_MIB
        } else {
            profile.avd_memory_mib
        };
        let avd_cpus = profile.avd_cpus.max(1);
        let (memory_mib, cpus, effective_memory_mib, effective_cpus) = match self {
            Self::Full => (None, None, avd_memory_mib, avd_cpus),
            Self::Compact => {
                let memory = COMPACT_MEMORY_MIB.min(avd_memory_mib);
                let cpus = u32::from(COMPACT_CPUS).min(avd_cpus);
                (Some(memory), Some(cpus), memory, cpus)
            }
            Self::Balanced => {
                let memory = BALANCED_MEMORY_MIB.min(avd_memory_mib);
                let cpus = u32::from(BALANCED_CPUS).min(avd_cpus);
                (Some(memory), Some(cpus), memory, cpus)
            }
            Self::Auto => {
                let cpus = auto_cpus(profile.host_cpus, avd_cpus);
                let memory = if profile.host_memory_mib == 0 {
                    // Never guess on a platform without host memory data.
                    avd_memory_mib
                } else {
                    profile
                        .host_memory_mib
                        .saturating_sub(AUTO_HOST_RESERVE_MIB)
                        .clamp(COMPACT_MEMORY_MIB, AUTO_MAX_MEMORY_MIB)
                        .min(avd_memory_mib)
                };
                (Some(memory), Some(cpus), memory, cpus)
            }
        };
        // Guest tuning changes framework behavior, so tie it to a constrained
        // host rather than to a small AVD on a large machine. An explicit
        // Compact choice always enables it, and an unknown host never guesses.
        let low_memory = match self {
            Self::Compact => true,
            Self::Auto => {
                profile.host_memory_mib > 0 && profile.host_memory_mib < LOW_MEMORY_HOST_MIB
            }
            Self::Balanced | Self::Full => false,
        };
        GuestMemoryPlan {
            memory_mib,
            cpus: cpus.map(|cpus| u8::try_from(cpus).unwrap_or(u8::MAX)),
            effective_memory_mib,
            effective_cpus: u8::try_from(effective_cpus).unwrap_or(u8::MAX),
            low_memory,
        }
    }
}

/// The concrete emulator arguments and guest tuning produced by
/// [`GuestMemory::resolve`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GuestMemoryPlan {
    /// `-memory` value; `None` keeps the AVD configuration.
    pub memory_mib: Option<u32>,
    /// `-cores` value; `None` keeps the AVD configuration.
    pub cpus: Option<u8>,
    /// RAM the guest will actually have, for logs and tuning decisions.
    pub effective_memory_mib: u32,
    /// vCPUs the guest will actually have.
    pub effective_cpus: u8,
    /// Apply aggressive guest memory tuning (cached processes, freezer,
    /// rebuildable caches) for this session.
    pub low_memory: bool,
}

impl GuestMemoryPlan {
    /// One-line summary for the Play log.
    #[must_use]
    pub fn describe(self, profile: GuestMemory) -> String {
        if self.effective_memory_mib == 0 {
            return format!("{} profile (AVD configuration)", profile.short_label());
        }
        format!(
            "{} MiB guest RAM and {} vCPU ({}{})",
            self.effective_memory_mib,
            self.effective_cpus,
            profile.short_label(),
            if self.low_memory {
                ", low-memory tuning"
            } else {
                ""
            }
        )
    }
}

/// Smallest guest Play will run on a 4 GiB host.
const COMPACT_MEMORY_MIB: u32 = 1536;
const COMPACT_CPUS: u8 = 2;

/// More comfortable guest for 6-8 GiB hosts.
const BALANCED_MEMORY_MIB: u32 = 3072;
const BALANCED_CPUS: u8 = 4;

/// Auto never gives Play more than this. Minecraft does not need an 8 GiB
/// guest, and a smaller guest leaves more host page cache for the emulator's
/// disk images.
const AUTO_MAX_MEMORY_MIB: u32 = 4096;

/// Host RAM Auto keeps outside the guest for the desktop, scrcpy, QEMU
/// overhead, and page cache. A 4 GiB host therefore gets 1536 MiB.
const AUTO_HOST_RESERVE_MIB: u32 = 2560;

/// Guest vCPUs beyond four mostly add host scheduling pressure without helping
/// Minecraft.
const AUTO_MAX_CPUS: u8 = 4;

/// Auto turns on aggressive guest memory tuning below this much host memory.
const LOW_MEMORY_HOST_MIB: u32 = 6 * 1024;

fn auto_cpus(host_cpus: u32, avd_cpus: u32) -> u32 {
    host_cpus
        .saturating_sub(BALANCED_RESERVED_HOST_CPUS)
        .clamp(2, u32::from(AUTO_MAX_CPUS))
        .min(avd_cpus)
        .max(1)
}

/// Packages that must stay enabled for Minecraft, Google sign-in, and the Play
/// Store to work. Play enables these before freezing anything, so an AVD that
/// an older build or the user disabled the store on still gets a usable
/// session. WebView, the package installers, and the permission controller are
/// dependencies of the store and of Minecraft's Microsoft sign-in flow; they
/// stay enabled (and are skipped when an image does not ship them).
/// [`PLAY_STOP_LAUNCHERS`] are enabled too and then force-stopped: their state
/// stays clean for the next emulator-window session.
pub const PLAY_KEEP_PACKAGES: &[&str] = &[
    "com.mojang.minecraftpe",
    "com.google.android.gms",
    "com.google.android.gsf",
    "com.android.vending",
    // Play Store and GMS shared libraries and runtime support.
    "com.google.android.ext.services",
    "com.google.android.ext.shared",
    // WebView renders Play sign-in and Minecraft's Microsoft account pages.
    "com.google.android.webview",
    "com.android.webview",
    // Installing Minecraft and granting its runtime permissions.
    "com.google.android.packageinstaller",
    "com.android.packageinstaller",
    "com.google.android.permissioncontroller",
    "com.android.permissioncontroller",
];

/// Optional user apps removed from the owner user for a Play session.
///
/// `pm uninstall --user 0` drops the data and the per-user install while the
/// system-image copy stays in read-only storage, so `restore_play_apps` can
/// reinstall them later without a network download. These are the heavy,
/// user-facing apps the game does not need; disabling them kept their data and
/// package registration around, while uninstalling reclaims both. Calendar,
/// the camera, Android Auto, Gmail, Maps, and speech recognition/search are
/// deliberately in this list rather than the freeze list.
pub const PLAY_UNINSTALL_PACKAGES: &[&str] = &[
    "com.google.android.calendar",
    "com.android.camera2",
    "com.google.android.projection.gearhead",
    "com.google.android.gm",
    "com.google.android.apps.maps",
    // The Google app carries voice search and the assistant entry points.
    "com.google.android.googlequicksearchbox",
    // Speech Recognition & Synthesis.
    "com.google.android.tts",
    "com.google.android.youtube",
    "com.google.android.videos",
    "com.google.android.music",
    "com.google.android.apps.docs",
    "com.google.android.apps.messaging",
    "com.google.android.apps.tachyon",
    "com.google.android.deskclock",
    "com.google.android.apps.photos",
    "com.android.dialer",
    "com.google.android.markup",
    "com.google.android.soundpicker",
    "com.google.ar.core",
];

/// Apps that are not needed for a single-game kiosk session but are cheap to
/// disable and restore. Disabling these reclaims guest RAM; Google Play
/// services, the Play Store, Minecraft, and all core Android services stay
/// enabled. The home launcher is not here: it is force-stopped instead, so a
/// later emulator-window launch still has a working home screen.
pub const PLAY_FREEZE_PACKAGES: &[&str] = &[
    "com.google.android.inputmethod.latin",
    "com.android.chrome",
    "com.android.printspooler",
    "com.google.android.printservice.recommendation",
    "com.android.bips",
    "com.android.cellbroadcastreceiver",
    "com.android.smspush",
    "com.android.carrierdefaultapp",
    "com.android.simappdialog",
    "com.android.stk",
    "com.android.traceur",
    "com.android.dynsystem",
    "com.android.managedprovisioning",
    "com.android.emulator.multidisplay",
    "com.android.musicfx",
    "com.android.egg",
    "com.android.contacts",
    "com.android.dreams.basic",
    "com.android.bookmarkprovider",
    "com.android.providers.partnerbookmarks",
    "com.android.providers.calendar",
    "com.android.wallpaper.livepicker",
    "com.android.wallpaperbackup",
    "com.google.android.apps.wallpaper",
    "com.google.android.apps.wallpaper.nexus",
    "com.google.android.apps.pixelmigrate",
    "com.google.android.apps.restore",
    "com.breel.wallpapers18",
    "com.ustwo.lwp",
    "com.google.android.contactkeys",
    "com.google.android.onetimeinitializer",
    "com.google.android.partnersetup",
    "com.google.android.syncadapters.contacts",
    "com.android.emergency",
    "com.android.apps.tag",
    "com.android.companiondevicemanager",
];

/// Home-screen packages evicted from memory whenever Play takes over. They are
/// enabled (never disabled) so the emulator-window launch still reaches a home
/// screen, and only force-stopped for the pinned Play session.
pub const PLAY_STOP_LAUNCHERS: &[&str] = &[
    "com.google.android.apps.nexuslauncher",
    "com.android.launcher3",
];

/// Result of restoring the guest after a Play session froze or removed apps.
#[derive(Debug, Default)]
pub struct RestoreReport {
    /// Frozen packages whose state actually changed back to enabled.
    pub enabled: usize,
    /// Uninstalled packages reinstalled for the owner user.
    pub reinstalled: usize,
    pub errors: Vec<String>,
}

/// Re-enable the packages a non-Play launch needs to reach the home screen.
///
/// Non-Play launches call this after boot. Play itself never disables the
/// launcher, but an AVD touched by an older build may still have it disabled;
/// enabling it here guarantees the emulator-window session comes up with a
/// working home screen. The game, Play services, and the store are included so
/// a guest that was left in a partial state recovers too. Frozen apps stay
/// disabled: that is the requested kiosk state, not a fault to repair.
pub async fn ensure_launch_packages(adb: &Adb, serial: &str) -> RestoreReport {
    let mut packages = PLAY_KEEP_PACKAGES.to_vec();
    packages.extend_from_slice(PLAY_STOP_LAUNCHERS);
    let (enabled, errors) = adb.enable_packages(serial, &packages).await;
    RestoreReport {
        enabled: enabled.len(),
        reinstalled: 0,
        errors,
    }
}

/// Re-enable frozen apps and reinstall the apps Play removed for the owner.
///
/// Used by `bdctl emulator restore-apps` when the user wants the stock guest
/// back. Reinstalling uses the system-image copy, not the network.
pub async fn restore_play_apps(adb: &Adb, serial: &str) -> RestoreReport {
    let (reinstalled, mut errors) = adb
        .install_existing_packages(serial, PLAY_UNINSTALL_PACKAGES)
        .await;
    let mut packages = PLAY_KEEP_PACKAGES.to_vec();
    packages.extend_from_slice(PLAY_FREEZE_PACKAGES);
    packages.extend_from_slice(PLAY_UNINSTALL_PACKAGES);
    packages.extend_from_slice(PLAY_STOP_LAUNCHERS);
    let (enabled, enable_errors) = adb.enable_packages(serial, &packages).await;
    errors.extend(enable_errors);
    RestoreReport {
        enabled: enabled.len(),
        reinstalled: reinstalled.len(),
        errors,
    }
}

/// Display and input backend used by a play session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    /// Boot the emulator headless and attach scrcpy for video, UHID input, and
    /// bidirectional clipboard sync. Guest audio still reaches the host through
    /// the emulator's audio backend.
    #[default]
    Scrcpy,
    /// Use the emulator's own window instead. Host keyboard works, but mouse
    /// input is translated to touches and no UHID devices reach the guest.
    Windowed,
}

#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct PlayOptions {
    pub avd: String,
    pub orientation: String,
    pub auto_run_package: Option<String>,
    /// Panel request when `update_resolution` is set. Ignored when
    /// `scrcpy_quality` is `Auto`, which derives the cap from the resolved
    /// preset after detecting the machine.
    pub resolution: crate::ResolutionChoice,
    /// Rewrite the AVD panel before launching when it differs from the plan.
    pub update_resolution: bool,
    pub boot_timeout: Duration,
    /// Renderer for the emulator; `Auto` resolves to `Host`.
    pub gpu: GpuMode,
    /// Open the display fullscreen: the scrcpy window in scrcpy mode, or the
    /// emulator window in direct mode.
    pub fullscreen: bool,
    /// scrcpy stream resolution and frame-rate preset. `Auto` resolves
    /// against the host and this AVD when the session starts.
    pub scrcpy_quality: ScrcpyQuality,
    /// Guest RAM and vCPU profile. `Auto` sizes the VM from the host so a
    /// 4 GiB machine can still run Minecraft, the Play Store, and Play
    /// services.
    pub guest_memory: GuestMemory,
    /// Which frontend owns the display and host input.
    pub mode: PlayMode,
    /// Disable apps that a single-game kiosk session does not need, freeing
    /// guest RAM before the target app starts.
    pub freeze_apps: bool,
    /// Treat SIGINT as a request to close the frontend and shut the emulator
    /// down. The GUI disables this so it does not install a process-wide handler.
    pub handle_ctrl_c: bool,
}

#[derive(Debug, Clone)]
pub enum PlayEvent {
    Stage(String),
    Warning(String),
    Resolution {
        width: u32,
        height: u32,
        density: u32,
        source: Option<String>,
        updated: bool,
    },
    Started {
        serial: String,
        pid: u32,
        log_dir: PathBuf,
    },
    Booted(AndroidDeviceInfo),
    ScrcpyStarted {
        version: String,
        /// Whether this scrcpy version forwards a UHID gamepad.
        gamepad: bool,
    },
    Note(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayReport {
    pub avd: String,
    pub serial: String,
    pub mode: PlayMode,
    pub scrcpy_version: String,
    pub scrcpy_exit_code: Option<i32>,
    pub emulator: EmulatorExit,
}

/// Raise the host-side volume of the emulator's PulseAudio sink input.
///
/// The guest streams are already at maximum; this closes the remaining gap to
/// the volume the rest of the desktop plays at. `pactl` is optional, so a
/// missing or unsuccessful utility only produces a warning.
async fn boost_host_audio() -> Result<usize, String> {
    let output = tokio::process::Command::new("pactl")
        .args(["list", "sink-inputs"])
        .output()
        .await
        .map_err(|error| format!("could not run `pactl list sink-inputs`: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "`pactl list sink-inputs` exited with {}",
            output.status
        ));
    }
    let listing = String::from_utf8_lossy(&output.stdout);
    let mut raised = 0;
    for block in listing.split("Sink Input #").skip(1) {
        if !block.contains("application.process.binary = \"qemu-system-x86_64\"") {
            continue;
        }
        let Some(index) = block.lines().next().map(str::trim) else {
            continue;
        };
        if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        for args in [
            vec!["set-sink-input-volume", index, "150%"],
            vec!["set-sink-input-mute", index, "0"],
        ] {
            let status = tokio::process::Command::new("pactl")
                .args(&args)
                .output()
                .await
                .map_err(|error| format!("could not run `pactl {}`: {error}", args[0]))?;
            if !status.status.success() {
                return Err(format!("`pactl {} {index}` failed", args[0]));
            }
        }
        raised += 1;
    }
    Ok(raised)
}

/// Run the full play workflow: optionally match the AVD panel to the monitor,
/// boot the emulator, then hand the display either to the emulator window or to
/// a scrcpy client with UHID mouse, keyboard, and (scrcpy 3+) gamepad input.
#[allow(clippy::too_many_lines)]
pub async fn play<F>(
    home: &Home,
    options: &PlayOptions,
    mut emit: F,
) -> Result<PlayReport, EmulatorError>
where
    F: FnMut(PlayEvent),
{
    home.ensure_layout()?;
    let summary = crate::list_avds(home)?
        .into_iter()
        .find(|avd| avd.name == options.avd)
        .ok_or_else(|| EmulatorError::AvdNotFound {
            name: options.avd.clone(),
            root: home.avd_dir(),
        })?;

    // Auto resolves against this machine before anything uses the preset: the
    // panel cap for a fullscreen launch and the scrcpy argv must agree on the
    // same preset, or the stream would mirror a panel larger than it can encode.
    let mut profile = MachineProfile::detect(&summary);
    // Resolve memory first: scrcpy quality Auto should judge headroom from the
    // guest this session will actually boot, not the AVD's larger config.
    let memory = options.guest_memory.resolve(profile);
    profile.avd_memory_mib = memory.effective_memory_mib;
    profile.avd_cpus = u32::from(memory.effective_cpus);
    let quality = options.scrcpy_quality.resolve(profile);
    emit(PlayEvent::Note(format!(
        "Guest memory: {}.",
        memory.describe(options.guest_memory)
    )));
    if memory.low_memory {
        emit(PlayEvent::Note(
            "Low-memory tuning: a zero background-process cache, the cached-app freezer, and \
             aggressive cache trimming are enabled for this session."
                .to_owned(),
        ));
    }
    let resolution = if options.scrcpy_quality == ScrcpyQuality::Auto {
        quality.auto_resolution()
    } else {
        options.resolution
    };
    if options.scrcpy_quality == ScrcpyQuality::Auto {
        emit(PlayEvent::Note(format!(
            "Auto quality: {} for {}.",
            quality.label(),
            profile.describe()
        )));
    }

    let expected_size = if options.update_resolution {
        match crate::resolve_resolution(resolution, &options.orientation) {
            Ok(plan) => {
                let updated =
                    summary.width != Some(plan.width) || summary.height != Some(plan.height);
                if updated {
                    crate::set_avd_resolution(
                        home,
                        &options.avd,
                        plan.width,
                        plan.height,
                        plan.density,
                    )?;
                }
                emit(PlayEvent::Resolution {
                    width: plan.width,
                    height: plan.height,
                    density: plan.density,
                    source: plan.source().map(|source| source.label().to_owned()),
                    updated,
                });
                Some((plan.width, plan.height))
            }
            Err(error) => {
                emit(PlayEvent::Warning(format!(
                    "could not auto-detect the monitor ({error}); keeping the AVD resolution"
                )));
                summary.width.zip(summary.height)
            }
        }
    } else {
        summary.width.zip(summary.height)
    };

    let scrcpy = if options.mode == PlayMode::Scrcpy {
        Some(find_scrcpy_in(home)?)
    } else {
        None
    };
    if let Some(found) = &scrcpy
        && found.major > SCRCPY_PINNED_MAJOR
    {
        emit(PlayEvent::Warning(format!(
            "scrcpy {}.x assumes BT.709 for the emulator's BT.601 stream, so colors will be \
             shifted; install scrcpy {SCRCPY_PINNED_RELEASE} for exact colors.",
            found.major
        )));
    }
    let adb = isolated_adb(home)?;

    emit(PlayEvent::Stage(if options.mode == PlayMode::Scrcpy {
        "Starting the Android Emulator without a window".to_owned()
    } else {
        "Starting the Android Emulator window".to_owned()
    }));
    let (mut running, info) = boot_with_fallback(home, options, memory, &adb, &mut emit).await?;

    emit(PlayEvent::Booted(info.clone()));
    if options.mode == PlayMode::Windowed
        && options.fullscreen
        && let Err(error) = running.enter_fullscreen()
    {
        emit(PlayEvent::Warning(format!(
            "could not make the emulator window fullscreen: {error}"
        )));
    }
    let serial = running.serial().to_owned();
    if let Err(error) = adb.tune_interactive(&serial).await {
        emit(PlayEvent::Warning(format!(
            "could not apply the emulator performance profile: {error}"
        )));
    }
    if memory.low_memory
        && let Err(error) = adb.tune_low_memory(&serial).await
    {
        emit(PlayEvent::Warning(format!(
            "could not apply the low-memory guest profile: {error}"
        )));
    }
    match boost_host_audio().await {
        Ok(0) => emit(PlayEvent::Note(
            "Guest audio is at full volume; no emulator sink input was found on the host."
                .to_owned(),
        )),
        Ok(count) => emit(PlayEvent::Note(format!(
            "Raised host audio for {count} emulator sink input(s) to 150%."
        ))),
        Err(error) => emit(PlayEvent::Warning(format!(
            "could not raise host audio volume: {error}"
        ))),
    }
    if let Err(error) = adb
        .apply_orientation(&serial, options.orientation == "landscape")
        .await
    {
        emit(PlayEvent::Warning(format!(
            "could not lock the {} orientation: {error}",
            options.orientation
        )));
    }
    // Keep the game, Play services, and the store enabled. This repairs an AVD
    // that an older session or the user left disabled before anything
    // destructive runs.
    let (kept, keep_errors) = adb.enable_packages(&serial, PLAY_KEEP_PACKAGES).await;
    if !kept.is_empty() {
        emit(PlayEvent::Note(format!(
            "Re-enabled {} required package(s) for Minecraft, Play services, and the store.",
            kept.len()
        )));
    }
    for error in keep_errors {
        emit(PlayEvent::Warning(format!(
            "could not re-enable a required package: {error}"
        )));
    }
    if options.freeze_apps {
        // Remove the heavy user apps outright: `pm uninstall --user 0` drops the
        // per-user install and its data while the system image keeps the APK,
        // so `restore_play_apps` can bring everything back offline.
        let (removed, remove_errors) = adb
            .uninstall_packages(&serial, PLAY_UNINSTALL_PACKAGES)
            .await;
        emit(PlayEvent::Note(format!(
            "Removed {} unused app(s) from the owner user.",
            removed.len()
        )));
        for error in remove_errors {
            emit(PlayEvent::Warning(format!(
                "could not remove an unused app: {error}"
            )));
        }
        let (changed, errors) = adb.disable_packages(&serial, PLAY_FREEZE_PACKAGES).await;
        emit(PlayEvent::Note(format!(
            "Freed guest memory by disabling {} unused packages.",
            changed.len()
        )));
        for error in errors {
            emit(PlayEvent::Warning(format!(
                "could not freeze an app: {error}"
            )));
        }
    }
    // Play never leaves the launcher disabled, only stopped. Enabling first
    // also repairs an AVD that an older build or the user left without a home
    // screen.
    let _ = adb.enable_packages(&serial, PLAY_STOP_LAUNCHERS).await;
    // Evict the Android home launcher from memory before the game comes forward.
    // This is temporary (no package state change), so it also applies when app
    // freezing is turned off.
    let (stopped_launchers, launcher_errors) =
        adb.force_stop_packages(&serial, PLAY_STOP_LAUNCHERS).await;
    if !stopped_launchers.is_empty() {
        emit(PlayEvent::Note(format!(
            "Stopped the Android home launcher ({} package(s)); it will not return while Play is pinned.",
            stopped_launchers.len()
        )));
    }
    for error in launcher_errors {
        emit(PlayEvent::Warning(format!(
            "could not stop the Android home launcher: {error}"
        )));
    }
    if let Some(package) = options.auto_run_package.as_deref() {
        // Install the app-scoped immersive policy before the activity comes
        // forward so the status and navigation bars never flash during
        // startup. Other apps, including the Android home screen, keep them.
        if let Err(error) = adb
            .set_immersive_mode_for_package(&serial, Some(package), true)
            .await
        {
            emit(PlayEvent::Warning(format!(
                "could not hide the Android system bars for `{package}`: {error}"
            )));
        }
        match adb.launch_package(&serial, package).await {
            Ok(details) => {
                emit(PlayEvent::Note(format!("Auto-run: {details}")));
                // Pinning the task also blanks the status bar, hides
                // notifications and heads-up alerts, and blocks the shade:
                // the activity manager applies STATUS_BAR_MASK_PINNED for the
                // lifetime of the lock-task session.
                match adb.lock_task_for_package(&serial, package).await {
                    Ok(task_id) => emit(PlayEvent::Note(format!(
                        "Kiosk mode: task {task_id} is pinned; Home, Recents, Back, the \
                         notification shade, and heads-up alerts are blocked."
                    ))),
                    Err(error) => emit(PlayEvent::Warning(format!(
                        "could not pin `{package}` to the screen: {error}"
                    ))),
                }
            }
            Err(error) => emit(PlayEvent::Warning(format!(
                "could not auto-run `{package}`: {error}"
            ))),
        }
    } else {
        // A previous session may have left a wildcard policy behind; the
        // Android home screen should keep its normal bars.
        if let Err(error) = adb.set_immersive_mode(&serial, false).await {
            emit(PlayEvent::Warning(format!(
                "could not restore the Android system bars: {error}"
            )));
        }
    }

    if let Some((width, height)) = expected_size {
        match adb.physical_size(&serial).await {
            Ok((actual_w, actual_h)) if (actual_w, actual_h) != (width, height) => {
                emit(PlayEvent::Warning(format!(
                    "guest wm size reports {actual_w}x{actual_h}, expected {width}x{height}; \
                     the emulator may have ignored the AVD panel"
                )));
            }
            Ok(_) => emit(PlayEvent::Note(format!(
                "Guest display matches the AVD panel ({width}x{height})."
            ))),
            Err(error) => emit(PlayEvent::Warning(format!(
                "could not verify the guest display with `wm size`: {error}"
            ))),
        }
    }

    if options.mode == PlayMode::Windowed {
        emit(PlayEvent::Note(
            "Using the emulator window; guest audio reaches the host through the emulator."
                .to_owned(),
        ));
        emit(PlayEvent::Stage(if options.fullscreen {
            "Playing in the fullscreen emulator window".to_owned()
        } else {
            "Playing in the emulator window".to_owned()
        }));
        // The emulator window is the display, so no frontend detaches and the
        // kiosk task stays pinned for the whole session. Closing the window (or
        // Ctrl-C) shuts the emulator down, which ends the guest with it.
        let emulator = if options.handle_ctrl_c {
            running.wait_for_close(&adb).await
        } else {
            running.wait_for_exit().await
        };
        return finish(None, emulator, options, &serial, None);
    }

    let scrcpy = scrcpy.expect("scrcpy installation is required in scrcpy mode");
    let args = build_scrcpy_args(&serial, scrcpy.major, options.fullscreen, quality);
    emit(PlayEvent::Note(format!(
        "scrcpy stream: up to {} px, {} fps, {} Mbps.",
        quality.max_size(),
        quality.max_fps(),
        quality.bit_rate() / 1_000_000
    )));
    emit(PlayEvent::Stage(if options.fullscreen {
        "Opening the fullscreen scrcpy window".to_owned()
    } else {
        "Opening the scrcpy window".to_owned()
    }));

    let mut command = Command::new(&scrcpy.path);
    command.args(&args);
    apply_scrcpy_environment(home, &adb, &mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = running.shutdown(&adb).await;
            return Err(EmulatorError::ScrcpyProbe {
                path: scrcpy.path,
                details: error.to_string(),
            });
        }
    };
    emit(PlayEvent::ScrcpyStarted {
        version: scrcpy_version_string(scrcpy.major),
        gamepad: scrcpy.major >= 3,
    });

    let scrcpy_status = if options.handle_ctrl_c {
        tokio::select! {
            status = child.wait() => status,
            _ = tokio::signal::ctrl_c() => {
                emit(PlayEvent::Warning(
                    "Ctrl-C received; closing scrcpy and the emulator".to_owned(),
                ));
                let _ = child.start_kill();
                let status = child.wait().await;
                let _ = adb.unlock_task(&serial).await;
                let emulator = running.shutdown(&adb).await;
                return finish(scrcpy_path_code(&status), emulator, options, &serial, Some(scrcpy.major));
            }
        }
    } else {
        child.wait().await
    };
    let emulator = {
        // Leave lock task mode first so a stuck emulator cannot keep the guest
        // pinned with no scrcpy window attached.
        let _ = adb.unlock_task(&serial).await;
        running.shutdown(&adb).await
    };
    finish(
        scrcpy_status.ok().and_then(|status| status.code()),
        emulator,
        options,
        &serial,
        Some(scrcpy.major),
    )
}

fn finish(
    scrcpy_exit_code: Option<i32>,
    emulator: Result<EmulatorExit, EmulatorError>,
    options: &PlayOptions,
    serial: &str,
    scrcpy_major: Option<u32>,
) -> Result<PlayReport, EmulatorError> {
    Ok(PlayReport {
        avd: options.avd.clone(),
        serial: serial.to_owned(),
        mode: options.mode,
        scrcpy_version: scrcpy_major.map_or_else(|| "none".to_owned(), scrcpy_version_string),
        scrcpy_exit_code,
        emulator: emulator?,
    })
}

fn scrcpy_path_code(status: &Result<std::process::ExitStatus, std::io::Error>) -> Option<i32> {
    status
        .as_ref()
        .ok()
        .and_then(std::process::ExitStatus::code)
}

async fn boot_with_fallback<F>(
    home: &Home,
    options: &PlayOptions,
    memory: GuestMemoryPlan,
    adb: &Adb,
    emit: &mut F,
) -> Result<(RunningEmulator, AndroidDeviceInfo), EmulatorError>
where
    F: FnMut(PlayEvent),
{
    let primary = if options.gpu == GpuMode::Auto {
        GpuMode::Host
    } else {
        options.gpu
    };
    match boot_once(home, options, memory, adb, primary, emit).await {
        Ok(pair) => Ok(pair),
        Err(first) if primary == GpuMode::Swangle => Err(first),
        Err(first) => {
            emit(PlayEvent::Warning(format!(
                "{} GPU launch failed ({first}); retrying with the software-safe swangle renderer",
                primary.label()
            )));
            boot_once(home, options, memory, adb, GpuMode::Swangle, emit).await
        }
    }
}

async fn boot_once<F>(
    home: &Home,
    options: &PlayOptions,
    memory: GuestMemoryPlan,
    adb: &Adb,
    gpu: GpuMode,
    emit: &mut F,
) -> Result<(RunningEmulator, AndroidDeviceInfo), EmulatorError>
where
    F: FnMut(PlayEvent),
{
    let launch = LaunchOptions {
        avd: options.avd.clone(),
        headless: options.mode == PlayMode::Scrcpy,
        gpu,
        memory_mib: memory.memory_mib,
        cpus: memory.cpus,
        port: 0,
        boot_timeout: options.boot_timeout,
        fullscreen: false,
        // Composition at the monitor rate keeps a 60 fps game's newest frame
        // moving to the encoder on the next vsync instead of the next 60 Hz
        // tick. This removes the 60 Hz frame-phase beat that locked the stream
        // at either 66 ms or 83 ms at 1280 px; 120 Hz measured a steady 46-48 ms.
        vsync_hz: host_vsync_hz(),
    };
    let mut running = start(home, &launch)?;
    if let Some(vsync_hz) = launch.vsync_hz {
        emit(PlayEvent::Note(format!(
            "Guest display vsync raised to {vsync_hz} Hz to match the monitor."
        )));
    }
    emit(PlayEvent::Started {
        serial: running.serial().to_owned(),
        pid: running.pid(),
        log_dir: running.paths().run_dir.clone(),
    });
    match running.wait_for_boot(adb, options.boot_timeout).await {
        Ok(info) => Ok((running, info)),
        Err(error) => {
            let _ = running.shutdown(adb).await;
            Err(error)
        }
    }
}

/// Find scrcpy on `PATH`.
pub fn find_scrcpy() -> Result<ScrcpyInstallation, EmulatorError> {
    let path = find_on_path("scrcpy").ok_or(EmulatorError::ScrcpyMissing)?;
    probe_scrcpy(path)
}

/// Find the best scrcpy installation in the project runtime or on `PATH`.
///
/// Project-local copies are installed by `provision::scrcpy`. SDL2-based 3.x
/// releases are preferred over newer 4+ releases: the guest encoder writes
/// BT.601 limited-range YUV without color metadata, which SDL2 assumes and
/// SDL3's BT.709 assumption renders wrong. A working `BEDROCKDROID_SCRCPY`
/// override is honored as-is (including a newer release, which triggers a color
/// warning); a broken override is ignored so it cannot block Play.
pub fn find_scrcpy_in(home: &Home) -> Result<ScrcpyInstallation, EmulatorError> {
    if let Some(path) = std::env::var_os("BEDROCKDROID_SCRCPY")
        && let Ok(found) = probe_scrcpy(PathBuf::from(path))
    {
        return Ok(found);
    }

    let mut candidates = Vec::new();
    let runtime = home.runtime_dir().join("scrcpy");
    for candidate in path_candidates(&runtime, "scrcpy") {
        if candidate.is_file() {
            candidates.push(candidate);
        }
    }
    if let Ok(entries) = std::fs::read_dir(&runtime) {
        for entry in entries.flatten() {
            for candidate in path_candidates(&entry.path(), "scrcpy") {
                if candidate.is_file() {
                    candidates.push(candidate);
                }
            }
        }
    }
    if let Some(path) = find_on_path("scrcpy") {
        candidates.push(path);
    }

    let mut best: Option<ScrcpyInstallation> = None;
    let mut first_error: Option<EmulatorError> = None;
    for candidate in candidates {
        match probe_scrcpy(candidate) {
            Ok(found) => {
                if best
                    .as_ref()
                    .is_none_or(|current| prefer_sdl2_scrcpy(&found, current))
                {
                    best = Some(found);
                }
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    best.ok_or_else(|| first_error.unwrap_or(EmulatorError::ScrcpyMissing))
}

/// Prefer an SDL2-based 3.x client even when a newer SDL3 release is present,
/// because only SDL2 decodes the guest's untagged BT.601 stream with the
/// matching matrix. Newer releases remain a fallback when no 3.x client exists.
fn prefer_sdl2_scrcpy(candidate: &ScrcpyInstallation, current: &ScrcpyInstallation) -> bool {
    match (
        candidate.major == SCRCPY_PINNED_MAJOR,
        current.major == SCRCPY_PINNED_MAJOR,
    ) {
        (true, false) => true,
        (false, true) => false,
        _ => candidate.major > current.major,
    }
}

fn probe_scrcpy(path: PathBuf) -> Result<ScrcpyInstallation, EmulatorError> {
    let output = std::process::Command::new(&path)
        .arg("--version")
        .output()
        .map_err(|error| EmulatorError::ScrcpyProbe {
            path: path.clone(),
            details: error.to_string(),
        })?;
    if !output.status.success() {
        return Err(EmulatorError::ScrcpyProbe {
            path: path.clone(),
            details: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let major = parse_scrcpy_version(&combined)
        .0
        .ok_or_else(|| EmulatorError::ScrcpyProbe {
            path: path.clone(),
            details: "version output did not contain a scrcpy version".to_owned(),
        })?;
    Ok(ScrcpyInstallation { path, major })
}

/// Parse `scrcpy 3.3.1 <https://github.com/Genymobile/scrcpy>` output.
#[must_use]
pub fn parse_scrcpy_version(output: &str) -> (Option<u32>, String) {
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("scrcpy ") else {
            continue;
        };
        let version = rest.split_whitespace().next().unwrap_or_default();
        let major = version
            .trim_start_matches('v')
            .split('.')
            .next()
            .and_then(|value| value.parse::<u32>().ok());
        return (major, version.to_owned());
    }
    (None, String::new())
}

/// Build the scrcpy argv vector. UHID keyboard and mouse input requires scrcpy
/// 2.x, and the gamepad flag only exists in scrcpy 3.x. Audio forwarding stays
/// off: the emulator owns guest audio output when its host backend is
/// available, and scrcpy's capture needs Android 11+ so it is ineffective for
/// older AVDs anyway. Video follows the selected quality preset so the guest
/// encoder does not compete with the game for vCPU time.
///
/// No color codec options are passed. The emulator's encoder emits BT.601
/// limited-range YUV and never writes the VUI color metadata, and it ignores
/// `color-range`, `color-standard`, and `color-transfer`; the client is pinned
/// to an SDL2-based release ([`SCRCPY_PINNED_RELEASE`]), whose fixed BT.601
/// decoder matches it. Asking for full-range BT.709 would only break encoders
/// that do honor the request, because the SDL2 client would still read the
/// result as BT.601 limited.
///
/// scrcpy 5+ attempts VAAPI hardware decoding by default. The guest's software
/// H.264 encoder emits Constrained Baseline, which this host's VAAPI driver
/// does not expose, so FFmpeg fails the hardware init on every connection and
/// falls back to software. Forcing software decoding removes those errors and
/// the wasted init attempt; older scrcpy versions do not know `--hwdec`.
#[must_use]
pub fn build_scrcpy_args(
    serial: &str,
    scrcpy_major: u32,
    fullscreen: bool,
    quality: ScrcpyQuality,
) -> Vec<String> {
    let mut args = vec![
        "-s".to_owned(),
        serial.to_owned(),
        "--no-audio".to_owned(),
        format!("--max-size={}", quality.max_size()),
        format!("--max-fps={}", quality.max_fps()),
        format!("--video-bit-rate={}", quality.bit_rate()),
        // Clipboard autosync stays at its default (enabled) so text can be
        // copied and pasted in both directions between host and guest.
        "--stay-awake".to_owned(),
    ];
    if scrcpy_major >= 2 {
        // 2.0 renamed the codec and buffer options; older clients reject the
        // new spelling outright.
        args.push("--video-codec=h264".to_owned());
        // Keep the decoder queue empty. Any positive buffer adds latency
        // without improving throughput on a local ADB connection.
        args.push("--video-buffer=0".to_owned());
    }
    if scrcpy_major >= 5 {
        // VAAPI hardware decode cannot handle the guest's Constrained Baseline
        // H.264 stream here; skip the failing init and decode in software.
        args.push("--hwdec=disabled".to_owned());
    }
    if fullscreen {
        args.push("--fullscreen".to_owned());
    }
    if scrcpy_major >= 2 {
        args.push("--keyboard=uhid".to_owned());
        args.push("--mouse=uhid".to_owned());
    }
    if scrcpy_major >= 3 {
        args.push("--gamepad=uhid".to_owned());
    }
    args
}

fn apply_scrcpy_environment(home: &Home, adb: &Adb, command: &mut Command) {
    command
        .env("ADB", adb.path())
        .env(
            "ANDROID_ADB_SERVER_PORT",
            home.adb_server_port().to_string(),
        )
        .env("HOME", home.android_home())
        .env("USERPROFILE", home.android_home())
        .env("ANDROID_USER_HOME", home.android_user_home())
        .env("TMPDIR", home.tmp_dir())
        .env("TMP", home.tmp_dir())
        .env("TEMP", home.tmp_dir());
}

fn scrcpy_version_string(major: u32) -> String {
    format!("{major}.x")
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for candidate in path_candidates(&directory, name) {
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn path_candidates(directory: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = vec![directory.join(format!("{name}.exe"))];
        if let Some(extensions) = std::env::var_os("PATHEXT") {
            for extension in extensions.to_string_lossy().split(';') {
                let extension = extension.trim_start_matches('.');
                if !extension.is_empty() {
                    candidates.push(directory.join(format!("{name}.{extension}")));
                }
            }
        }
        candidates
    }
    #[cfg(not(windows))]
    {
        vec![directory.join(name)]
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The install command printed when scrcpy is missing.
#[must_use]
pub fn scrcpy_install_hint() -> &'static str {
    SCRCPY_INSTALL_HINT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_defaults_to_scrcpy_uhid_input() {
        assert_eq!(PlayMode::default(), PlayMode::Scrcpy);
    }

    #[test]
    fn parses_scrcpy_3_version() {
        let (major, version) =
            parse_scrcpy_version("scrcpy 3.3.1 <https://github.com/Genymobile/scrcpy>\n");
        assert_eq!(major, Some(3));
        assert_eq!(version, "3.3.1");
    }

    #[test]
    fn parses_scrcpy_2_version() {
        let (major, version) = parse_scrcpy_version("scrcpy 2.4\n");
        assert_eq!(major, Some(2));
        assert_eq!(version, "2.4");
    }

    #[test]
    fn rejects_unknown_version_output() {
        assert_eq!(parse_scrcpy_version("not scrcpy\n"), (None, String::new()));
    }

    #[test]
    fn builds_scrcpy_args_for_modern_guest() {
        let args = build_scrcpy_args("emulator-5554", 3, true, ScrcpyQuality::Balanced);
        assert_eq!(
            args,
            [
                "-s",
                "emulator-5554",
                "--no-audio",
                "--max-size=1280",
                "--max-fps=60",
                "--video-bit-rate=12000000",
                "--stay-awake",
                "--video-codec=h264",
                "--video-buffer=0",
                "--fullscreen",
                "--keyboard=uhid",
                "--mouse=uhid",
                "--gamepad=uhid",
            ]
        );
    }

    #[test]
    fn quality_presets_control_size_frame_rate_and_bitrate() {
        let performance = build_scrcpy_args("emulator-5554", 3, false, ScrcpyQuality::Performance);
        assert!(performance.iter().any(|arg| arg == "--max-size=960"));
        assert!(performance.iter().any(|arg| arg == "--max-fps=30"));
        assert!(
            performance
                .iter()
                .any(|arg| arg == "--video-bit-rate=6000000")
        );

        let balanced = build_scrcpy_args("emulator-5554", 3, false, ScrcpyQuality::Balanced);
        assert!(balanced.iter().any(|arg| arg == "--max-size=1280"));
        assert!(
            balanced
                .iter()
                .any(|arg| arg == "--video-bit-rate=12000000")
        );

        let high = build_scrcpy_args("emulator-5554", 3, false, ScrcpyQuality::High);
        assert!(high.iter().any(|arg| arg == "--max-size=1920"));
        assert!(high.iter().any(|arg| arg == "--max-fps=60"));
        assert!(high.iter().any(|arg| arg == "--video-bit-rate=32000000"));

        let ultra = build_scrcpy_args("emulator-5554", 3, false, ScrcpyQuality::Ultra);
        assert!(ultra.iter().any(|arg| arg == "--max-size=2560"));
        assert!(ultra.iter().any(|arg| arg == "--max-fps=60"));
        assert!(ultra.iter().any(|arg| arg == "--video-bit-rate=48000000"));
    }

    #[test]
    fn leaves_color_metadata_to_the_sdl2_client() {
        for major in 1..=5 {
            let args = build_scrcpy_args("emulator-5554", major, false, ScrcpyQuality::Balanced);
            assert!(
                !args.iter().any(|arg| arg.contains("--video-codec-options")),
                "{major}"
            );
        }
    }

    #[test]
    fn scrcpy_5_disables_unusable_vaapi_decode() {
        let args = build_scrcpy_args("emulator-5554", 5, false, ScrcpyQuality::Balanced);
        assert!(args.iter().any(|arg| arg == "--hwdec=disabled"));
        for major in 1..=4 {
            let args = build_scrcpy_args("emulator-5554", major, false, ScrcpyQuality::Balanced);
            assert!(!args.iter().any(|arg| arg.contains("--hwdec")), "{major}");
        }
    }

    #[test]
    fn quality_presets_cap_the_guest_panel() {
        assert_eq!(ScrcpyQuality::Performance.panel_cap(), (1280, 800));
        assert_eq!(ScrcpyQuality::Balanced.panel_cap(), (1920, 1080));
        assert_eq!(ScrcpyQuality::High.panel_cap(), (1920, 1080));
        assert_eq!(ScrcpyQuality::Ultra.panel_cap(), (2560, 1600));
    }

    fn profile(
        host_cpus: u32,
        host_memory_mib: u32,
        avd_cpus: u32,
        avd_memory_mib: u32,
    ) -> MachineProfile {
        MachineProfile {
            host_cpus,
            host_memory_mib,
            avd_cpus,
            avd_memory_mib,
        }
    }

    #[test]
    fn auto_memory_shrinks_a_four_gib_host_to_compact() {
        assert_eq!(GuestMemory::default(), GuestMemory::Auto);
        // A 4 GiB host with any AVD: 4096 - 2560 = 1536 MiB and two vCPUs.
        let four_gib = profile(4, 4096, 6, 8192);
        let plan = GuestMemory::Auto.resolve(four_gib);
        assert_eq!(plan.memory_mib, Some(1536));
        assert_eq!(plan.cpus, Some(2));
        assert_eq!(plan.effective_memory_mib, 1536);
        assert_eq!(plan.effective_cpus, 2);
        assert!(plan.low_memory);
        assert!(
            plan.describe(GuestMemory::Auto)
                .contains("low-memory tuning")
        );
    }

    #[test]
    fn auto_memory_scales_with_the_host_and_caps_at_four_gib() {
        // 6 GiB host: 6144 - 2560 = 3584 MiB, four vCPUs, no guest tuning.
        let six_gib = GuestMemory::Auto.resolve(profile(8, 6 * 1024, 6, 8192));
        assert_eq!(six_gib.memory_mib, Some(3584));
        assert_eq!(six_gib.cpus, Some(4));
        assert!(!six_gib.low_memory);

        // A large host still gets at most 4096 MiB for Play.
        let large = GuestMemory::Auto.resolve(profile(16, 32 * 1024, 6, 8192));
        assert_eq!(large.memory_mib, Some(4096));
        assert_eq!(large.cpus, Some(4));

        // Never raise the guest above the AVD's configured memory.
        let small_avd = GuestMemory::Auto.resolve(profile(16, 32 * 1024, 2, 2048));
        assert_eq!(small_avd.memory_mib, Some(2048));
        assert_eq!(small_avd.cpus, Some(2));
    }

    #[test]
    fn explicit_memory_profiles_are_capped_by_the_avd() {
        let avd = profile(16, 32 * 1024, 6, 8192);
        assert_eq!(
            GuestMemory::Compact.resolve(avd).memory_mib,
            Some(COMPACT_MEMORY_MIB)
        );
        assert_eq!(
            GuestMemory::Balanced.resolve(avd).memory_mib,
            Some(BALANCED_MEMORY_MIB)
        );
        let full = GuestMemory::Full.resolve(avd);
        assert_eq!(full.memory_mib, None);
        assert_eq!(full.cpus, None);
        assert_eq!(full.effective_memory_mib, 8192);
        assert_eq!(full.effective_cpus, 6);
        assert!(!full.low_memory);

        // A smaller AVD is never inflated by a preset.
        let small = profile(4, 4096, 1, 1024);
        let compact = GuestMemory::Compact.resolve(small);
        assert_eq!(compact.memory_mib, Some(1024));
        assert_eq!(compact.cpus, Some(1));
        assert!(compact.low_memory);
    }

    #[test]
    fn auto_memory_keeps_the_avd_when_host_memory_is_unknown() {
        let unknown = GuestMemory::Auto.resolve(profile(8, 0, 6, 2048));
        assert_eq!(unknown.memory_mib, Some(2048));
        assert_eq!(unknown.cpus, Some(4));
        assert!(!unknown.low_memory);
    }

    #[test]
    fn auto_defaults_and_picks_balanced_with_headroom() {
        assert_eq!(ScrcpyQuality::default(), ScrcpyQuality::Auto);
        // The development host: 16 CPUs, 13.4 GiB, and an 8 GiB / 6 vCPU AVD.
        let capable = profile(16, 13_709, 6, 8192);
        assert!(capable.has_headroom());
        assert_eq!(
            ScrcpyQuality::Auto.resolve(capable),
            ScrcpyQuality::Balanced
        );
    }

    #[test]
    fn auto_picks_performance_when_the_host_is_small() {
        let few_cpus = profile(4, 16_384, 2, 2048);
        assert!(!few_cpus.has_headroom());
        assert_eq!(
            ScrcpyQuality::Auto.resolve(few_cpus),
            ScrcpyQuality::Performance
        );

        let little_ram = profile(16, 4 * 1024, 2, 2048);
        assert_eq!(
            ScrcpyQuality::Auto.resolve(little_ram),
            ScrcpyQuality::Performance
        );
    }

    #[test]
    fn auto_picks_performance_when_the_guest_is_starved() {
        let one_vcpu = profile(16, 16_384, 1, 2048);
        assert_eq!(
            ScrcpyQuality::Auto.resolve(one_vcpu),
            ScrcpyQuality::Performance
        );

        // Six guest vCPUs on a six-core host leave nothing for the encoder.
        let all_cores = profile(6, 16_384, 6, 2048);
        assert_eq!(
            ScrcpyQuality::Auto.resolve(all_cores),
            ScrcpyQuality::Performance
        );

        // A 4 GiB AVD on a 7 GiB host cannot reserve enough host RAM.
        let tight_ram = profile(16, 7 * 1024, 2, 4 * 1024);
        assert_eq!(
            ScrcpyQuality::Auto.resolve(tight_ram),
            ScrcpyQuality::Performance
        );
    }

    #[test]
    fn auto_does_not_downgrade_on_unknown_host_memory() {
        let unknown = profile(16, 0, 4, 8192);
        assert!(unknown.has_headroom());
        assert_eq!(
            ScrcpyQuality::Auto.resolve(unknown),
            ScrcpyQuality::Balanced
        );
    }

    #[test]
    fn explicit_presets_ignore_the_machine_profile() {
        let small = profile(2, 2 * 1024, 1, 1024);
        for preset in [
            ScrcpyQuality::Performance,
            ScrcpyQuality::Balanced,
            ScrcpyQuality::High,
            ScrcpyQuality::Ultra,
        ] {
            assert_eq!(preset.resolve(small), preset);
        }
    }

    #[test]
    fn machine_profile_describes_itself() {
        let capable = profile(16, 13_709, 6, 2048);
        let text = capable.describe();
        assert!(text.contains("16 host CPUs"));
        assert!(text.contains("13.4 GiB host RAM"));
        assert!(text.contains("6 guest vCPUs"));
        assert!(
            profile(16, 0, 6, 2048)
                .describe()
                .contains("unknown host RAM")
        );
    }

    #[test]
    fn omits_fullscreen_when_disabled() {
        let args = build_scrcpy_args("emulator-5554", 3, false, ScrcpyQuality::Balanced);
        assert!(!args.iter().any(|arg| arg == "--fullscreen"));
        assert!(args.iter().any(|arg| arg == "--keyboard=uhid"));
        assert!(args.iter().any(|arg| arg == "--gamepad=uhid"));
    }

    #[test]
    fn omits_gamepad_for_scrcpy_2() {
        let args = build_scrcpy_args("emulator-5554", 2, true, ScrcpyQuality::Balanced);
        assert!(args.iter().any(|arg| arg == "--keyboard=uhid"));
        assert!(args.iter().any(|arg| arg == "--mouse=uhid"));
        assert!(!args.iter().any(|arg| arg == "--gamepad=uhid"));
    }

    #[test]
    fn omits_uhid_for_scrcpy_1() {
        let args = build_scrcpy_args("emulator-5554", 1, true, ScrcpyQuality::Balanced);
        assert!(!args.iter().any(|arg| arg.contains("=uhid")));
        assert!(!args.iter().any(|arg| arg == "--video-codec=h264"));
        assert!(!args.iter().any(|arg| arg == "--video-buffer=0"));
        assert!(!args.iter().any(|arg| arg == "--no-clipboard-autosync"));
    }

    #[test]
    fn keeps_clipboard_autosync_enabled_for_all_scrcpy_versions() {
        for major in 1..=5 {
            let args = build_scrcpy_args("emulator-5554", major, false, ScrcpyQuality::Balanced);
            assert!(!args.iter().any(|arg| arg == "--no-clipboard-autosync"));
        }
    }

    #[test]
    fn always_disables_audio() {
        for major in 1..=3 {
            let args = build_scrcpy_args("emulator-5554", major, true, ScrcpyQuality::Balanced);
            assert!(args.iter().any(|arg| arg == "--no-audio"));
        }
    }

    #[test]
    fn exposes_the_fedora_install_hint() {
        assert_eq!(scrcpy_install_hint(), "sudo dnf install scrcpy");
    }

    #[cfg(unix)]
    #[test]
    fn finds_project_local_scrcpy() {
        use bd_home::{AndroidEnvironment, Home};
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root =
            std::env::temp_dir().join(format!("bd-scrcpy-find-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp root");
        let home = Home::resolve(
            Some(&root.join("project")),
            &root,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        let directory = home.runtime_dir().join("scrcpy").join("3.99.0");
        std::fs::create_dir_all(&directory).expect("scrcpy directory");
        let script = directory.join("scrcpy");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'scrcpy 3.99.0 <https://github.com/Genymobile/scrcpy>'\n",
        )
        .expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("executable");

        let found = find_scrcpy_in(&home).expect("project scrcpy");
        assert_eq!(found.major, SCRCPY_PINNED_MAJOR);
        assert_eq!(found.path, script);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn prefers_sdl2_scrcpy_over_newer_release() {
        use bd_home::{AndroidEnvironment, Home};
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root =
            std::env::temp_dir().join(format!("bd-scrcpy-prefer-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp root");
        let home = Home::resolve(
            Some(&root.join("project")),
            &root,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        let runtime = home.runtime_dir().join("scrcpy");
        let mut scripts = Vec::new();
        for version in ["5.0.1", "3.3.4"] {
            let directory = runtime.join(version);
            std::fs::create_dir_all(&directory).expect("scrcpy directory");
            let script = directory.join("scrcpy");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho 'scrcpy {version} <https://github.com/Genymobile/scrcpy>'\n"
                ),
            )
            .expect("script");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("executable");
            scripts.push(script);
        }

        let found = find_scrcpy_in(&home).expect("project scrcpy");
        assert_eq!(found.major, SCRCPY_PINNED_MAJOR);
        assert_eq!(found.path, scripts[1]);
        assert_eq!(SCRCPY_PINNED_RELEASE, "v3.3.4");
        let _ = std::fs::remove_dir_all(root);
    }
}
