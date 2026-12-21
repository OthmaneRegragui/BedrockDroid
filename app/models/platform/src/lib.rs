//! Host platform and virtualization detection.
//!
//! This crate reports facts about the *host* only. It never assumes that a
//! reported facility is usable by a particular emulator backend.

mod display;
pub mod process;

#[cfg(any(target_os = "windows", test))]
pub use display::parse_windows_modes;
pub use display::{
    DisplayError, DisplayInfo, DisplaySource, UNKNOWN_REFRESH_HZ, detect_primary_display,
    parse_mutter_state, parse_wlr_randr, parse_xrandr,
};
pub use process::{
    CLOCK_TICKS_PER_SECOND, ProcessInfo, process_tree, sample_processes, sample_processes_where,
};

use serde::Serialize;
use std::path::Path;

/// Host resources that decide how much work the desktop can hand to an
/// emulator without starving itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HostCapacity {
    /// Logical host CPUs, always at least 1.
    pub logical_cpus: u32,
    /// Total host RAM in MiB, or `0` when this platform cannot report it.
    pub memory_mib: u32,
}

/// Read host CPU and memory capacity without changing host state.
///
/// CPU detection is portable through [`std::thread::available_parallelism`].
/// Memory comes from `/proc/meminfo` on Linux and from the Windows WMI
/// operating-system record on Windows; other platforms report `0` so callers
/// can treat the value as unknown instead of guessing.
#[must_use]
pub fn detect_host_capacity() -> HostCapacity {
    HostCapacity {
        logical_cpus: std::thread::available_parallelism()
            .map_or(1, |value| u32::try_from(value.get()).unwrap_or(u32::MAX)),
        memory_mib: detected_memory_mib(),
    }
}

#[cfg(target_os = "linux")]
fn detected_memory_mib() -> u32 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .as_deref()
        .and_then(parse_meminfo_total_mib)
        .unwrap_or(0)
}

#[cfg(target_os = "windows")]
fn detected_memory_mib() -> u32 {
    windows_memory::total_visible_memory_mib().unwrap_or(0)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn detected_memory_mib() -> u32 {
    0
}

/// Parse a Windows memory query that reports total KiB (PowerShell emits a
/// bare number, `wmic` emits `Key=Value` lines) into MiB.
#[must_use]
pub fn parse_windows_total_memory_mib(text: &str) -> Option<u32> {
    let kib = text
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .find(|value| *value > 0)?;
    u32::try_from(kib / 1024).ok()
}

/// Query total physical memory from Windows without Win32 FFI.
///
/// The workspace forbids `unsafe`, so the query goes through PowerShell's
/// CIM cmdlet with `wmic` as the fallback for older images. A hidden console
/// flag keeps the GUI from flashing a console window on startup.
#[cfg(target_os = "windows")]
mod windows_memory {
    use super::parse_windows_total_memory_mib;
    use std::os::windows::process::CommandExt as _;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub(super) fn total_visible_memory_mib() -> Option<u32> {
        command_memory_mib(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize",
            ],
        )
        .or_else(|| command_memory_mib("wmic", &["OS", "Get", "TotalVisibleMemorySize", "/Value"]))
    }

    fn command_memory_mib(program: &str, args: &[&str]) -> Option<u32> {
        let output = Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        parse_windows_total_memory_mib(&String::from_utf8_lossy(&output.stdout))
    }
}

/// Parse the `MemTotal` line of `/proc/meminfo` into MiB.
#[must_use]
pub fn parse_meminfo_total_mib(text: &str) -> Option<u32> {
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("MemTotal:"))?;
    let kib = line.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    Some(u32::try_from(kib / 1024).unwrap_or(u32::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OsFamily {
    Linux,
    Windows,
    Macos,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuArch {
    X86_64,
    Aarch64,
    X86,
    Arm,
    Other,
}

impl CpuArch {
    #[must_use]
    pub fn from_raw(raw: &str) -> Self {
        match raw {
            "x86_64" | "amd64" => Self::X86_64,
            "aarch64" | "arm64" => Self::Aarch64,
            "x86" | "i686" | "i386" => Self::X86,
            "arm" | "armv7" => Self::Arm,
            _ => Self::Other,
        }
    }

    /// Name of the matching `qemu-system-*` executable, if QEMU uses one.
    #[must_use]
    pub fn qemu_system_executable(self) -> Option<&'static str> {
        match self {
            Self::X86_64 => Some("qemu-system-x86_64"),
            Self::Aarch64 => Some("qemu-system-aarch64"),
            Self::X86 => Some("qemu-system-i386"),
            Self::Arm => Some("qemu-system-arm"),
            Self::Other => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualizationStatus {
    /// The host facility exists and passed the checks available to this build.
    Available,
    /// A concrete blocker was observed.
    Unavailable,
    /// This build cannot determine the answer. Never treat this as support.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct VirtualizationProbe {
    /// Expected QEMU accelerator name, for example `kvm`, `whpx`, or `hvf`.
    pub expected_accel: Option<&'static str>,
    pub status: VirtualizationStatus,
    pub evidence: Vec<String>,
    pub blockers: Vec<String>,
}

impl VirtualizationProbe {
    // Used by the macOS/Windows probes; Linux reports concrete evidence instead.
    #[allow(dead_code)]
    fn unknown(accel: Option<&'static str>, reason: impl Into<String>) -> Self {
        Self {
            expected_accel: accel,
            status: VirtualizationStatus::Unknown,
            evidence: Vec::new(),
            blockers: vec![reason.into()],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HostInfo {
    pub os: OsFamily,
    pub os_name: String,
    pub arch: CpuArch,
    pub arch_raw: String,
    pub virtualization: VirtualizationProbe,
}

/// Probe the host without changing its state.
#[must_use]
pub fn probe_host() -> HostInfo {
    let arch_raw = std::env::consts::ARCH.to_owned();
    HostInfo {
        os: current_os(),
        os_name: os_name(),
        arch: CpuArch::from_raw(&arch_raw),
        arch_raw,
        virtualization: probe_virtualization(),
    }
}

fn current_os() -> OsFamily {
    match std::env::consts::OS {
        "linux" => OsFamily::Linux,
        "windows" => OsFamily::Windows,
        "macos" => OsFamily::Macos,
        _ => OsFamily::Other,
    }
}

#[cfg(target_os = "linux")]
fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("PRETTY_NAME=")
                    .map(|value| value.trim_matches('"').to_owned())
            })
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Linux".to_owned())
}

#[cfg(target_os = "windows")]
fn os_name() -> String {
    "Windows".to_owned()
}

#[cfg(target_os = "macos")]
fn os_name() -> String {
    "macOS".to_owned()
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn os_name() -> String {
    std::env::consts::OS.to_owned()
}

#[cfg(target_os = "linux")]
fn probe_virtualization() -> VirtualizationProbe {
    use std::os::unix::fs::FileTypeExt;

    const KVM: &str = "/dev/kvm";
    let mut evidence = Vec::new();
    let mut blockers = Vec::new();

    let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    match linux_cpu_vendor_extension(&cpu) {
        Some(extension) => {
            evidence.push(format!("CPU exposes hardware virtualization ({extension})"));
        }
        None => blockers.push(
            "CPU virtualization extension (vmx/svm) was not reported in /proc/cpuinfo".to_owned(),
        ),
    }

    match std::fs::metadata(KVM) {
        Ok(metadata) if metadata.file_type().is_char_device() => {
            evidence.push(format!("{KVM} exists and is a character device"));
            match std::fs::OpenOptions::new().read(true).write(true).open(KVM) {
                Ok(_) => evidence.push(format!("{KVM} can be opened read/write")),
                Err(err) => blockers.push(format!("{KVM} exists but cannot be opened: {err}")),
            }
        }
        Ok(_) => blockers.push(format!("{KVM} exists but is not a character device")),
        Err(err) => blockers.push(format!("{KVM} is not available: {err}")),
    }

    VirtualizationProbe {
        expected_accel: Some("kvm"),
        status: if blockers.is_empty() {
            VirtualizationStatus::Available
        } else {
            VirtualizationStatus::Unavailable
        },
        evidence,
        blockers,
    }
}

/// Finds AMD-V (`svm`) or Intel VT-x (`vmx`) in `/proc/cpuinfo`.
#[cfg(target_os = "linux")]
fn linux_cpu_vendor_extension(cpuinfo: &str) -> Option<&'static str> {
    for line in cpuinfo.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim() != "flags" {
            continue;
        }
        let flags: Vec<&str> = value.split_whitespace().collect();
        if flags.contains(&"svm") {
            return Some("AMD-V/svm");
        }
        if flags.contains(&"vmx") {
            return Some("Intel VT-x/vmx");
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn probe_virtualization() -> VirtualizationProbe {
    let output = std::process::Command::new("sysctl")
        .args(["-n", "kern.hv_support"])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if value == "1" {
                VirtualizationProbe {
                    expected_accel: Some("hvf"),
                    status: VirtualizationStatus::Available,
                    evidence: vec!["sysctl kern.hv_support = 1".to_owned()],
                    blockers: Vec::new(),
                }
            } else {
                VirtualizationProbe {
                    expected_accel: Some("hvf"),
                    status: VirtualizationStatus::Unavailable,
                    evidence: vec![format!("sysctl kern.hv_support = {value}")],
                    blockers: vec!["Hypervisor.framework is not reported as supported".to_owned()],
                }
            }
        }
        Ok(output) => VirtualizationProbe::unknown(
            Some("hvf"),
            format!(
                "could not read kern.hv_support: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ),
        Err(err) => {
            VirtualizationProbe::unknown(Some("hvf"), format!("could not run sysctl: {err}"))
        }
    }
}

#[cfg(target_os = "windows")]
fn probe_virtualization() -> VirtualizationProbe {
    VirtualizationProbe::unknown(
        Some("whpx"),
        "WHPX detection is not implemented in this build; enable Windows Hypervisor Platform manually and treat this host as untested",
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn probe_virtualization() -> VirtualizationProbe {
    VirtualizationProbe::unknown(
        None,
        "virtualization detection is not implemented for this OS",
    )
}

/// Returns whether a path is an existing regular file, without following
/// unusual file types.
#[must_use]
pub fn is_regular_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_known_architectures() {
        assert_eq!(CpuArch::from_raw("x86_64"), CpuArch::X86_64);
        assert_eq!(CpuArch::from_raw("arm64"), CpuArch::Aarch64);
        assert_eq!(CpuArch::from_raw("riscv64"), CpuArch::Other);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detects_amd_and_intel_extensions() {
        let amd = "processor\t: 0\nflags\t\t: fpu svm sse2\n";
        let intel = "processor\t: 0\nflags\t\t: fpu vmx sse2\n";
        let none = "processor\t: 0\nflags\t\t: fpu sse2\n";
        assert_eq!(linux_cpu_vendor_extension(amd), Some("AMD-V/svm"));
        assert_eq!(linux_cpu_vendor_extension(intel), Some("Intel VT-x/vmx"));
        assert_eq!(linux_cpu_vendor_extension(none), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ignores_non_flag_lines() {
        let cpuinfo = "model name: svm\nflags\t\t: fpu sse2\n";
        assert_eq!(linux_cpu_vendor_extension(cpuinfo), None);
    }

    #[test]
    fn parses_memtotal_from_proc_meminfo() {
        let sample = "MemTotal:       14038584 kB\nMemFree:         1234567 kB\n";
        assert_eq!(parse_meminfo_total_mib(sample), Some(13_709));
        assert_eq!(parse_meminfo_total_mib("MemFree: 1 kB\n"), None);
        assert_eq!(parse_meminfo_total_mib("MemTotal: not-a-number kB\n"), None);
    }

    #[test]
    fn parses_windows_memory_queries() {
        assert_eq!(parse_windows_total_memory_mib("4194304\r\n"), Some(4096));
        assert_eq!(
            parse_windows_total_memory_mib("TotalVisibleMemorySize=3932160\r\n"),
            Some(3840)
        );
        assert_eq!(parse_windows_total_memory_mib(""), None);
    }

    #[test]
    fn host_capacity_reports_a_usable_cpu_count() {
        let capacity = detect_host_capacity();
        assert!(capacity.logical_cpus >= 1);
        // Memory is either read from the platform or explicitly unknown.
        assert!(capacity.memory_mib == 0 || capacity.memory_mib >= 512);
    }
}
