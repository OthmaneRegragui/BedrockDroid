//! Primary-display detection for desktop hosts.
//!
//! Detection is argv-only and read-only. It tries the compositor's display
//! configuration first, then generic Wayland/X11 tools, and finally DRM sysfs.
//! Parsers are pure so captured outputs can be tested without a desktop.

use serde::Serialize;
use std::fmt;
#[cfg(any(unix, test))]
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

pub const UNKNOWN_REFRESH_HZ: f32 = 0.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplaySource {
    Mutter,
    WlrRandr,
    Xrandr,
    Sysfs,
    Windows,
}

impl DisplaySource {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Mutter => "Mutter DisplayConfig",
            Self::WlrRandr => "wlr-randr",
            Self::Xrandr => "xrandr",
            Self::Sysfs => "DRM sysfs",
            Self::Windows => "Windows display WMI",
        }
    }

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Mutter => "mutter",
            Self::WlrRandr => "wlr-randr",
            Self::Xrandr => "xrandr",
            Self::Sysfs => "sysfs",
            Self::Windows => "windows",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    /// Monitor refresh rate in Hz, or `0.0` when the source did not report it.
    pub refresh_hz: f32,
    pub source: DisplaySource,
}

impl DisplayInfo {
    #[must_use]
    pub fn is_landscape(self) -> bool {
        self.width >= self.height
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayError {
    NotFound { attempts: Vec<String> },
}

impl fmt::Display for DisplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { attempts } => {
                write!(formatter, "could not detect the primary display")?;
                if !attempts.is_empty() {
                    write!(formatter, ": {}", attempts.join("; "))?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for DisplayError {}

/// Detect the primary monitor's pixel size and refresh rate.
///
/// Detection spawns helper processes, so the first result is cached for the
/// lifetime of the process; Play asks for it both when planning the AVD panel
/// and when computing the guest vsync rate.
pub fn detect_primary_display() -> Result<DisplayInfo, DisplayError> {
    static CACHE: OnceLock<Result<DisplayInfo, DisplayError>> = OnceLock::new();
    CACHE.get_or_init(detect_primary_display_uncached).clone()
}

fn detect_primary_display_uncached() -> Result<DisplayInfo, DisplayError> {
    #[cfg(target_os = "windows")]
    {
        detect_windows_display().map_err(|attempt| DisplayError::NotFound {
            attempts: vec![attempt],
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut attempts = Vec::new();

        if let Ok(text) = run_command(
            "gdbus",
            &[
                "call",
                "--session",
                "--dest",
                "org.gnome.Mutter.DisplayConfig",
                "--object-path",
                "/org/gnome/Mutter/DisplayConfig",
                "--method",
                "org.gnome.Mutter.DisplayConfig.GetCurrentState",
            ],
        ) {
            if let Some(info) = parse_mutter_state(&text) {
                return Ok(info);
            }
            attempts.push("Mutter GetCurrentState returned no usable mode".to_owned());
        } else {
            attempts.push("Mutter DisplayConfig is unavailable".to_owned());
        }

        if let Ok(text) = run_command("wlr-randr", &[]) {
            if let Some(info) = parse_wlr_randr(&text) {
                return Ok(info);
            }
            attempts.push("wlr-randr reported no enabled output".to_owned());
        } else {
            attempts.push("wlr-randr is unavailable".to_owned());
        }

        if let Ok(text) = run_command("xrandr", &["--current"]) {
            if let Some(info) = parse_xrandr(&text) {
                return Ok(info);
            }
            attempts.push("xrandr reported no connected output".to_owned());
        } else {
            attempts.push("xrandr is unavailable".to_owned());
        }

        match discover_sysfs() {
            Ok(Some(info)) => Ok(info),
            Ok(None) => {
                attempts.push("DRM sysfs has no connected output modes".to_owned());
                Err(DisplayError::NotFound { attempts })
            }
            Err(error) => {
                attempts.push(format!("DRM sysfs could not be read: {error}"));
                Err(DisplayError::NotFound { attempts })
            }
        }
    }
}

/// Query the active display mode through WMI. Windows graphics drivers expose
/// the current adapter mode as `WxH@Hz` lines; the largest live adapter wins
/// on multi-monitor hosts.
#[cfg(target_os = "windows")]
fn detect_windows_display() -> Result<DisplayInfo, String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_VideoController | Where-Object { $_.CurrentHorizontalResolution -gt 0 } | ForEach-Object { \"$($_.CurrentHorizontalResolution)x$($_.CurrentVerticalResolution)@$($_.CurrentRefreshRate)\" }",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("could not run PowerShell: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "PowerShell exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_windows_modes(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "Windows display WMI reported no active mode".to_owned())
}

/// Parse `WxH@Hz` mode lines printed by the Windows display probe.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn parse_windows_modes(text: &str) -> Option<DisplayInfo> {
    let mut best: Option<(u32, u32, f32)> = None;
    for line in text.lines() {
        let line = line.trim();
        let Some((size, refresh)) = line.split_once('@') else {
            continue;
        };
        let Some((width, height)) = size.split_once('x') else {
            continue;
        };
        let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
            continue;
        };
        if !(320..=16_384).contains(&width) || !(200..=16_384).contains(&height) {
            continue;
        }
        let refresh = refresh.trim().parse::<f32>().unwrap_or(UNKNOWN_REFRESH_HZ);
        let refresh = if (1.0..=500.0).contains(&refresh) {
            refresh
        } else {
            UNKNOWN_REFRESH_HZ
        };
        let replace = best.is_none_or(|(best_w, best_h, best_hz)| {
            let area = u64::from(width) * u64::from(height);
            let best_area = u64::from(best_w) * u64::from(best_h);
            area > best_area || (area == best_area && refresh > best_hz)
        });
        if replace {
            best = Some((width, height, refresh));
        }
    }
    best.map(|(width, height, refresh_hz)| DisplayInfo {
        width,
        height,
        refresh_hz,
        source: DisplaySource::Windows,
    })
}

#[cfg(not(target_os = "windows"))]
fn run_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{} exited with {}: {}",
            program,
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parse a Mutter `GetCurrentState` GVariant dump.
///
/// The tuple carries mode lists per monitor; the current primary selection is
/// encoded indirectly. This parser chooses the largest plausible mode tuple by
/// area, which is the current mode on single-output and common mirror setups.
/// Multi-monitor hosts should treat the result as a best-effort primary guess.
#[must_use]
pub fn parse_mutter_state(text: &str) -> Option<DisplayInfo> {
    let mut best: Option<(u32, u32, f32)> = None;
    let mut offset = 0;
    while let Some(index) = text[offset..].find('(') {
        let start = offset + index + 1;
        let Some(mode) = parse_mode_tuple(&text[start..]) else {
            offset = start;
            continue;
        };
        let (width, height, refresh) = mode;
        let replace = best.is_none_or(|(best_w, best_h, best_hz)| {
            let area = u64::from(width) * u64::from(height);
            let best_area = u64::from(best_w) * u64::from(best_h);
            area > best_area || (area == best_area && refresh > best_hz)
        });
        if replace {
            best = Some(mode);
        }
        offset = start;
    }
    best.map(|(width, height, refresh_hz)| DisplayInfo {
        width,
        height,
        refresh_hz,
        source: DisplaySource::Mutter,
    })
}

fn parse_mode_tuple(text: &str) -> Option<(u32, u32, f32)> {
    let mut parts = text.splitn(4, ',');
    let width = parts.next()?.trim().parse::<u32>().ok()?;
    let height = parts.next()?.trim().parse::<u32>().ok()?;
    let refresh = parts
        .next()?
        .split_whitespace()
        .next()?
        .parse::<f32>()
        .ok()?;
    if !(320..=16_384).contains(&width)
        || !(200..=16_384).contains(&height)
        || !(20.0..=500.0).contains(&refresh)
    {
        return None;
    }
    Some((width, height, refresh))
}

/// Parse plain `wlr-randr` output into the current or preferred mode of the
/// first enabled output.
#[must_use]
pub fn parse_wlr_randr(text: &str) -> Option<DisplayInfo> {
    for block in output_blocks(text) {
        if !block.iter().any(|line| line.trim() == "Enabled: yes") {
            continue;
        }
        let mut current = None;
        let mut preferred = None;
        let mut first = None;
        for line in &block {
            let trimmed = line.trim();
            let Some((width, height, refresh)) = parse_wlr_mode_line(trimmed) else {
                continue;
            };
            let candidate = (width, height, refresh);
            first.get_or_insert(candidate);
            if trimmed.contains("current") {
                current = Some(candidate);
            }
            if trimmed.contains("preferred") {
                preferred = Some(candidate);
            }
        }
        if let Some((width, height, refresh_hz)) = current.or(preferred).or(first) {
            return Some(DisplayInfo {
                width,
                height,
                refresh_hz,
                source: DisplaySource::WlrRandr,
            });
        }
    }
    None
}

fn output_blocks(text: &str) -> Vec<Vec<&str>> {
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines() {
        if !line.trim().is_empty()
            && !line.starts_with(' ')
            && !line.starts_with('\t')
            && !current.is_empty()
        {
            blocks.push(std::mem::take(&mut current));
        }
        current.push(line);
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

fn parse_wlr_mode_line(line: &str) -> Option<(u32, u32, f32)> {
    let (size, rest) = line.split_once(" px, ")?;
    let (width, height) = size.trim().split_once('x')?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    let refresh = rest.split_whitespace().next()?.parse::<f32>().ok()?;
    if !(320..=16_384).contains(&width)
        || !(200..=16_384).contains(&height)
        || !(10.0..=500.0).contains(&refresh)
    {
        return None;
    }
    Some((width, height, refresh))
}

/// Parse `xrandr --current` output, preferring a connected primary output.
#[must_use]
pub fn parse_xrandr(text: &str) -> Option<DisplayInfo> {
    let mut fallback = None;
    let mut current: Option<(u32, u32, Option<f32>)> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((width, height)) = parse_xrandr_geometry(trimmed) {
            let primary = trimmed.contains(" connected primary ");
            if primary {
                current = Some((width, height, None));
            } else if fallback.is_none() && trimmed.contains(" connected ") {
                fallback = Some((width, height));
            }
            continue;
        }
        if let Some((width, height, refresh)) = parse_xrandr_mode(trimmed)
            && let Some((current_w, current_h, current_refresh)) = current.as_mut()
            && *current_w == width
            && *current_h == height
        {
            *current_refresh = Some(refresh);
        }
    }
    if let Some((width, height, refresh_hz)) = current {
        return Some(DisplayInfo {
            width,
            height,
            refresh_hz: refresh_hz.unwrap_or(UNKNOWN_REFRESH_HZ),
            source: DisplaySource::Xrandr,
        });
    }
    fallback.map(|(width, height)| DisplayInfo {
        width,
        height,
        refresh_hz: UNKNOWN_REFRESH_HZ,
        source: DisplaySource::Xrandr,
    })
}

fn parse_xrandr_geometry(line: &str) -> Option<(u32, u32)> {
    if !line.contains(" connected ") {
        return None;
    }
    let start = line.find(' ')? + 1;
    let rest = &line[start..];
    let space = rest.find(' ').unwrap_or(rest.len());
    let after_name = rest[space..].trim_start();
    let geometry = after_name
        .split_whitespace()
        .find(|token| token.contains('x'))?;
    let (size, _) = geometry.split_once('+')?;
    let (width, height) = size.split_once('x')?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    if !(320..=16_384).contains(&width) || !(200..=16_384).contains(&height) {
        return None;
    }
    Some((width, height))
}

fn parse_xrandr_mode(line: &str) -> Option<(u32, u32, f32)> {
    let mut words = line.split_whitespace();
    let size = words.next()?;
    let (width, height) = size.split_once('x')?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    let refresh_token = words.find(|word| word.contains('*'))?;
    let refresh = refresh_token
        .trim_end_matches(['*', '+'])
        .parse::<f32>()
        .ok()?;
    Some((width, height, refresh))
}

#[cfg(not(target_os = "windows"))]
fn discover_sysfs() -> Result<Option<DisplayInfo>, std::io::Error> {
    const DRM_ROOT: &str = "/sys/class/drm";
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(DRM_ROOT)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.contains('-') {
            continue;
        }
        let path = entry.path();
        let status = std::fs::read_to_string(path.join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let modes = std::fs::read_to_string(path.join("modes")).unwrap_or_default();
        if let Some(info) = parse_sysfs_modes(&modes, &path) {
            candidates.push(info);
        }
    }
    candidates.sort_by_key(|info| {
        std::cmp::Reverse((info.width, info.height, info.source == DisplaySource::Sysfs))
    });
    Ok(candidates.into_iter().next())
}

#[cfg(any(unix, test))]
fn parse_sysfs_modes(text: &str, _path: &Path) -> Option<DisplayInfo> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let (width, height) = line.split_once('x')?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    if !(320..=16_384).contains(&width) || !(200..=16_384).contains(&height) {
        return None;
    }
    Some(DisplayInfo {
        width,
        height,
        refresh_hz: UNKNOWN_REFRESH_HZ,
        source: DisplaySource::Sysfs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUTTER_SAMPLE: &str = r"((uint32 2, [('eDP-1', 'AU Optronics', '0x1234', '0x00000000', [(1920, 1080, 60.0, 1.0, [1.0], {'is-current': <true>}), (1280, 720, 59.94, 1.0, [1.0], {})], [1.0], 1, 0, false, true, {}), ('HDMI-1', 'Dell', '0x5678', '0x00000000', [(2560, 1440, 74.97, 1.0, [1.0], {}), (1920, 1080, 60.0, 1.0, [1.0], {})], [1.0], 1, 0, false, true, {})], [(0, 0, 1.0, 0, true, [('eDP-1', 'AU Optronics', '0x1234', '0x00000000')], {})], {}))";

    const WLR_SAMPLE: &str = r#"eDP-1 "Sharp Corporation LQ140M1JW46 (eDP-1)"
  Make: Sharp Corporation
  Model: LQ140M1JW46
  Serial: 0x00000000
  Physical size: 344x194 mm
  Enabled: yes
  Modes:
    1920x1080 px, 60.000000 Hz (preferred, current)
    1280x720 px, 59.940000 Hz
  Position: 0,0
  Transform: normal
  Scale: 1.000000

HDMI-A-1 "Dell Inc. DELL U2415 (HDMI-A-1)"
  Enabled: no
  Modes:
    2560x1440 px, 74.970000 Hz (preferred)
"#;

    const XRANDR_SAMPLE: &str = r"Screen 0: minimum 8 x 8, current 1920 x 1080, maximum 32767 x 32767
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 194mm
   1920x1080     60.00*+  59.97
   1680x1050     59.95
HDMI-1 disconnected (normal left inverted right x axis y axis)
   2560x1440     74.97 +
";

    const SYSFS_MODES: &str = "1920x1080\n1280x720\n640x480\n";

    #[test]
    fn parses_mutter_modes() {
        let info = parse_mutter_state(MUTTER_SAMPLE).expect("mutter mode");
        assert_eq!(info.width, 2560);
        assert_eq!(info.height, 1440);
        assert!((info.refresh_hz - 74.97).abs() < 0.01);
        assert_eq!(info.source, DisplaySource::Mutter);
    }

    #[test]
    fn parses_wlr_randr_current_mode() {
        let info = parse_wlr_randr(WLR_SAMPLE).expect("wlr mode");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!((info.refresh_hz - 60.0).abs() < 0.01);
        assert_eq!(info.source, DisplaySource::WlrRandr);
    }

    #[test]
    fn parses_xrandr_primary_mode() {
        let info = parse_xrandr(XRANDR_SAMPLE).expect("xrandr mode");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!((info.refresh_hz - 60.0).abs() < 0.01);
        assert_eq!(info.source, DisplaySource::Xrandr);
    }

    #[test]
    fn parses_sysfs_mode() {
        let info = parse_sysfs_modes(SYSFS_MODES, Path::new("/sys/class/drm/card0-eDP-1"))
            .expect("sysfs mode");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!((info.refresh_hz - UNKNOWN_REFRESH_HZ).abs() < f32::EPSILON);
        assert_eq!(info.source, DisplaySource::Sysfs);
    }

    #[test]
    fn parses_windows_modes() {
        let text = "1024x768@60\r\n1920x1080@144\r\n1920x1080@60\r\n";
        let info = parse_windows_modes(text).expect("windows mode");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!((info.refresh_hz - 144.0).abs() < 0.01);
        assert_eq!(info.source, DisplaySource::Windows);
        assert!(parse_windows_modes("").is_none());
        assert!(parse_windows_modes("0x0@0\r\n").is_none());
    }

    #[test]
    fn rejects_empty_and_invalid_input() {
        assert!(parse_mutter_state("").is_none());
        assert!(parse_wlr_randr("").is_none());
        assert!(parse_xrandr("").is_none());
        assert!(parse_sysfs_modes("", Path::new("/tmp")).is_none());
        assert!(
            parse_wlr_randr("eDP-1\n  Enabled: no\n  Modes:\n    1920x1080 px, 60.0 Hz\n")
                .is_none()
        );
    }
}
