//! Command-line schema: clap types and argument conversions.

use clap::{Parser, Subcommand, ValueEnum};
use emulator_android::{GpuMode, GuestFolder, GuestMemory, ScrcpyQuality};
use emulator_api::{Accel, DiskFormat, DisplayMode};
use provision::android::AndroidTag;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "bdctl",
    version,
    about = "BedrockDroid feasibility proof-of-concept CLI",
    long_about = "BedrockDroid is an Android gaming environment manager. Every runtime, image, and run directory lives under the project home. Existing Android SDK/AVD installations are never selected or modified. This build still does not boot Android or launch Minecraft."
)]
pub(crate) struct Cli {
    /// Project-local state root. Defaults to BEDROCKDROID_HOME or ./.bedrockdroid.
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) home: Option<PathBuf>,
    #[arg(long, global = true, value_enum, default_value_t = LogFormat::Pretty)]
    pub(crate) log_format: LogFormat,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum LogFormat {
    Pretty,
    Json,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Report host, virtualization, QEMU, and ADB status.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Inspect QEMU without starting a guest.
    Qemu {
        #[command(subcommand)]
        command: QemuCommand,
    },
    /// Exercise the QEMU lifecycle through QMP.
    Vm {
        #[command(subcommand)]
        command: VmCommand,
    },
    /// Inspect and wait for Android devices through ADB.
    Adb {
        #[command(subcommand)]
        command: AdbCommand,
    },
    /// Manage the contained project-local runtime.
    Runtime {
        #[command(subcommand)]
        command: RuntimeCommand,
    },
    /// Manage project-local disk images.
    Image {
        #[command(subcommand)]
        command: ImageCommand,
    },
    /// Browse and install official Google-services Android images.
    Android {
        #[command(subcommand)]
        command: AndroidCommand,
    },
    /// Manage the official Android Emulator and project-local AVDs.
    Emulator {
        #[command(subcommand)]
        command: EmulatorCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum RuntimeCommand {
    /// Show the project home and the components installed in it.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Download verified official components into the project runtime.
    Provision {
        #[command(subcommand)]
        component: ProvisionComponent,
    },
    /// Import an existing local component into the project runtime.
    Import {
        #[command(subcommand)]
        component: ImportComponent,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProvisionComponent {
    /// Install a contained Alpine musl QEMU runtime (Linux x86_64).
    Qemu {
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Download official Android platform-tools into the project runtime.
    Adb {
        /// Accept the official Android SDK license for platform-tools.
        #[arg(long)]
        accept_license: bool,
        /// Print the license text without installing.
        #[arg(long)]
        print_license: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ImportComponent {
    /// Copy a local QEMU binary (and optional data directory) into the runtime.
    Qemu {
        #[arg(long, value_name = "FILE")]
        binary: PathBuf,
        #[arg(long, value_name = "DIR")]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Copy a local ADB binary into the runtime.
    Adb {
        #[arg(long, value_name = "FILE")]
        binary: PathBuf,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ImageCommand {
    /// Create a blank sparse raw disk under the project images directory.
    Create {
        name: String,
        #[arg(long, default_value_t = provision::images::default_size_gib())]
        size_gib: u64,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// List project-local disk images.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Import an existing local disk image into the project.
    Import {
        name: String,
        #[arg(long, value_name = "FILE")]
        source: PathBuf,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum AndroidCommand {
    /// List official Google APIs and Google Play system images.
    Catalog {
        #[arg(long, value_enum)]
        tag: Option<AndroidTagArg>,
        #[arg(long, value_name = "ABI")]
        abi: Option<String>,
        /// Print the full license text for each entry.
        #[arg(long)]
        full_license: bool,
        #[arg(long)]
        json: bool,
    },
    /// Install one official image after an explicit license acceptance.
    Install {
        /// API level as published by Google, for example 36 or 36.1.
        #[arg(long)]
        api: String,
        #[arg(long, value_enum, default_value_t = AndroidTagArg::GooglePlay)]
        tag: AndroidTagArg,
        #[arg(long, value_name = "ABI")]
        abi: Option<String>,
        /// Accept the official image license (`--print-license` shows it).
        #[arg(long)]
        accept_license: bool,
        /// Print the license text without installing.
        #[arg(long)]
        print_license: bool,
        #[arg(long)]
        keep_archive: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// List images installed under the project SDK.
    Installed {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AndroidTagArg {
    GoogleApis,
    GooglePlay,
}

impl From<AndroidTagArg> for AndroidTag {
    fn from(value: AndroidTagArg) -> Self {
        match value {
            AndroidTagArg::GoogleApis => Self::GoogleApis,
            AndroidTagArg::GooglePlay => Self::GooglePlay,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum EmulatorCommand {
    /// Resolve the stable official emulator package and show its license.
    Plan {
        #[arg(long)]
        json: bool,
    },
    /// Download and install the stable official emulator (license required).
    Install {
        /// Accept the official Android SDK license for the emulator.
        #[arg(long)]
        accept_license: bool,
        /// Print the license text without installing.
        #[arg(long)]
        print_license: bool,
        #[arg(long)]
        keep_archive: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Report the installed emulator and project-local AVDs.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Manage project-local AVDs under the BedrockDroid home.
    Avd {
        #[command(subcommand)]
        command: AvdCommand,
    },
    /// Launch a project AVD, wait for Android, and stay until it closes.
    Run {
        #[arg(long, value_name = "NAME")]
        avd: String,
        /// Do not create a window; use `bdctl adb` to inspect the guest.
        #[arg(long)]
        headless: bool,
        /// Keep the emulator windowed instead of starting fullscreen.
        #[arg(long)]
        no_fullscreen: bool,
        #[arg(long, value_enum, default_value_t = GpuArg::Auto)]
        gpu: GpuArg,
        #[arg(long, value_name = "MIB")]
        memory_mib: Option<u32>,
        #[arg(long)]
        cpus: Option<u8>,
        /// Even emulator console port in 5554-5584; 0 selects a free pair.
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[arg(long, default_value_t = 300)]
        boot_timeout_secs: u64,
    },
    /// Boot the AVD and start the configured app with full UHID mouse, keyboard,
    /// and gamepad input. Guest audio reaches the host through the emulator's
    /// audio backend; clipboard text syncs both ways between host and guest.
    Play {
        #[arg(long, value_name = "NAME")]
        avd: String,
        /// Keep the display window out of fullscreen.
        #[arg(long)]
        no_fullscreen: bool,
        #[arg(long, value_enum, default_value_t = GpuArg::Auto)]
        gpu: GpuArg,
        /// scrcpy stream preset: also sets the guest panel cap for a fullscreen launch.
        #[arg(long, value_enum, default_value_t = ScrcpyQualityArg::Auto)]
        quality: ScrcpyQualityArg,
        /// Guest RAM and vCPU profile. Auto sizes the VM from host RAM and
        /// CPUs: a 4 GiB host gets 1.5 GiB / 2 vCPU and aggressive guest
        /// memory tuning.
        #[arg(long, value_enum, default_value_t = MemoryArg::Auto)]
        memory: MemoryArg,
        /// Rewrite the AVD panel to match the host monitor before booting.
        #[arg(long)]
        match_display: bool,
        /// Use the emulator window instead of scrcpy. Keyboard works, but mouse
        /// input is translated to touches and no UHID devices reach the guest.
        #[arg(long)]
        windowed: bool,
        /// Keep unused guest apps installed and enabled. By default Play
        /// disables them to free RAM for the game.
        #[arg(long)]
        no_freeze: bool,
        #[arg(long, default_value_t = 300)]
        boot_timeout_secs: u64,
    },
    /// Re-enable the guest apps that Play disabled to free RAM.
    RestoreApps {
        #[arg(long, value_name = "NAME", default_value = "bd-api29")]
        avd: String,
        #[arg(long, default_value_t = 300)]
        boot_timeout_secs: u64,
    },
    /// Copy Android's Download or Minecraft folder between the guest and
    /// `<home>/shared` on this PC.
    Files {
        #[command(subcommand)]
        action: FilesCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum FilesCommand {
    /// Show the host and guest paths used by a curated folder.
    Info {
        #[arg(value_enum)]
        folder: FolderArg,
    },
    /// Copy a folder from the running Android guest to this PC.
    Pull {
        #[arg(value_enum)]
        folder: FolderArg,
        #[arg(long, short = 's', default_value = "emulator-5554")]
        serial: String,
        #[arg(long)]
        json: bool,
    },
    /// Copy a folder from this PC into the running Android guest.
    Push {
        #[arg(value_enum)]
        folder: FolderArg,
        #[arg(long, short = 's', default_value = "emulator-5554")]
        serial: String,
        #[arg(long)]
        json: bool,
    },
    /// Open a staged folder in the desktop file manager.
    Open {
        #[arg(value_enum)]
        folder: FolderArg,
    },
    /// Sync the staged PC folder into Android, then open it in the guest.
    OpenAndroid {
        #[arg(value_enum)]
        folder: FolderArg,
        #[arg(long, short = 's', default_value = "emulator-5554")]
        serial: String,
        #[arg(long)]
        json: bool,
    },
    /// Sync the guest folder into this PC, then open it here.
    OpenPc {
        #[arg(value_enum)]
        folder: FolderArg,
        #[arg(long, short = 's', default_value = "emulator-5554")]
        serial: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum FolderArg {
    Downloads,
    Minecraft,
}

impl From<FolderArg> for GuestFolder {
    fn from(value: FolderArg) -> Self {
        match value {
            FolderArg::Downloads => Self::Downloads,
            FolderArg::Minecraft => Self::Minecraft,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum AvdCommand {
    /// Create a project-local AVD for an installed official image.
    Create {
        #[arg(long, default_value = "bd-api29")]
        name: String,
        #[arg(long, default_value = "29")]
        api: String,
        #[arg(long, value_enum, default_value_t = AndroidTagArg::GooglePlay)]
        tag: AndroidTagArg,
        #[arg(long, default_value = "x86_64")]
        abi: String,
        #[arg(long, default_value_t = emulator_android::DEFAULT_MEMORY_MIB)]
        memory_mib: u32,
        #[arg(long, default_value_t = emulator_android::DEFAULT_CPUS)]
        cpus: u8,
        #[arg(long, default_value_t = emulator_android::DEFAULT_WIDTH)]
        width: u32,
        #[arg(long, default_value_t = emulator_android::DEFAULT_HEIGHT)]
        height: u32,
        #[arg(long, default_value_t = emulator_android::DEFAULT_DENSITY)]
        density: u32,
        #[arg(long, default_value_t = emulator_android::DEFAULT_DISK_GIB)]
        disk_gib: u32,
        /// Initial screen orientation: portrait or landscape.
        #[arg(long, value_parser = ["portrait", "landscape"], default_value = "portrait")]
        orientation: String,
        /// Graphics renderer recorded in the AVD config.
        #[arg(long, value_enum, default_value_t = GpuArg::Auto)]
        gpu: GpuArg,
        /// Android package to start after boot (stored per AVD).
        #[arg(long, value_name = "PACKAGE")]
        auto_run: Option<String>,
        /// Replace an existing AVD with the same name.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Change an AVD's launch parameters without touching its hardware config.
    Update {
        #[arg(long, value_name = "NAME")]
        name: String,
        /// Set the auto-run package; use an empty string to clear it.
        #[arg(long, value_name = "PACKAGE")]
        auto_run: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List AVDs that live in the project AVD home.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum GpuArg {
    /// Auto-select the fastest working renderer; normally the host GPU.
    #[value(name = "auto")]
    Auto,
    /// Use the host GPU drivers for OpenGL and Vulkan.
    #[value(name = "host")]
    Host,
    /// ANGLE with the SwiftShader backend.
    #[value(name = "swangle")]
    Swangle,
    /// SwiftShader software rendering for GLES and Vulkan.
    #[value(name = "swiftshader")]
    SwiftShader,
    /// Lavapipe software Vulkan.
    #[value(name = "lavapipe")]
    Lavapipe,
    /// The emulator's default software renderer.
    #[value(name = "software")]
    Software,
}

impl From<GpuArg> for GpuMode {
    fn from(value: GpuArg) -> Self {
        match value {
            GpuArg::Auto => Self::Auto,
            GpuArg::Host => Self::Host,
            GpuArg::Swangle => Self::Swangle,
            GpuArg::SwiftShader => Self::SwiftShader,
            GpuArg::Lavapipe => Self::Lavapipe,
            GpuArg::Software => Self::Software,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ScrcpyQualityArg {
    Auto,
    Performance,
    Balanced,
    High,
    Ultra,
}

impl From<ScrcpyQualityArg> for ScrcpyQuality {
    fn from(value: ScrcpyQualityArg) -> Self {
        match value {
            ScrcpyQualityArg::Auto => Self::Auto,
            ScrcpyQualityArg::Performance => Self::Performance,
            ScrcpyQualityArg::Balanced => Self::Balanced,
            ScrcpyQualityArg::High => Self::High,
            ScrcpyQualityArg::Ultra => Self::Ultra,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum MemoryArg {
    /// Fit the host: 1.5 GiB on a 4 GiB PC, up to 4 GiB on a large one.
    Auto,
    /// Smallest playable guest: 1.5 GiB, 2 vCPU, aggressive guest memory tuning.
    Compact,
    /// 3 GiB and 4 vCPU for 6-8 GiB hosts.
    Balanced,
    /// Keep the AVD's configured RAM and vCPUs.
    Full,
}

impl From<MemoryArg> for GuestMemory {
    fn from(value: MemoryArg) -> Self {
        match value {
            MemoryArg::Auto => Self::Auto,
            MemoryArg::Compact => Self::Compact,
            MemoryArg::Balanced => Self::Balanced,
            MemoryArg::Full => Self::Full,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum QemuCommand {
    /// Locate QEMU and report its version, accelerators, and displays.
    Probe {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum VmCommand {
    /// Start QEMU with a local disk, query it through QMP, then stop it.
    ///
    /// This proves the process lifecycle only. A blank disk does not boot
    /// Android, and this build does not claim Android or Minecraft support.
    Smoke {
        /// Image name under the project images directory or an absolute path
        /// inside it. Create one with `bdctl image create`.
        #[arg(long, value_name = "FILE")]
        image: PathBuf,
        #[arg(long, value_enum, default_value_t = DiskFormatArg::Raw)]
        format: DiskFormatArg,
        #[arg(long, value_enum, default_value_t = AccelArg::Auto)]
        accel: AccelArg,
        #[arg(long, default_value_t = 2048)]
        memory_mib: u32,
        #[arg(long, default_value_t = 2)]
        cpus: u8,
        #[arg(long, value_enum, default_value_t = DisplayArg::None)]
        display: DisplayArg,
        #[arg(long, default_value_t = 2)]
        hold_secs: u64,
        /// Run-directory name under the project runs directory.
        #[arg(long, value_name = "NAME")]
        run_dir: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum AdbCommand {
    /// Report ADB version and attached devices.
    Probe {
        #[arg(long)]
        json: bool,
    },
    /// Read Android properties from one explicit serial.
    Info {
        #[arg(long)]
        serial: String,
        #[arg(long)]
        json: bool,
    },
    /// Wait for one explicit serial to finish booting.
    Wait {
        #[arg(long)]
        serial: String,
        #[arg(long, default_value_t = 180)]
        timeout_secs: u64,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum DiskFormatArg {
    Raw,
    Qcow2,
}

impl From<DiskFormatArg> for DiskFormat {
    fn from(value: DiskFormatArg) -> Self {
        match value {
            DiskFormatArg::Raw => Self::Raw,
            DiskFormatArg::Qcow2 => Self::Qcow2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AccelArg {
    Auto,
    Kvm,
    Whpx,
    Hvf,
    Tcg,
}

impl From<AccelArg> for Accel {
    fn from(value: AccelArg) -> Self {
        match value {
            AccelArg::Auto => Self::Auto,
            AccelArg::Kvm => Self::Kvm,
            AccelArg::Whpx => Self::Whpx,
            AccelArg::Hvf => Self::Hvf,
            AccelArg::Tcg => Self::Tcg,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum DisplayArg {
    None,
    Gtk,
    Sdl,
}

impl From<DisplayArg> for DisplayMode {
    fn from(value: DisplayArg) -> Self {
        match value {
            DisplayArg::None => Self::Headless,
            DisplayArg::Gtk => Self::Gtk,
            DisplayArg::Sdl => Self::Sdl,
        }
    }
}
