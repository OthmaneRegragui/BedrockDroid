//! Monitor-matched AVD panel resolution and density math.
//!
//! The Android Emulator derives its initial orientation from the panel axes, so
//! callers must pick dimensions that preserve the monitor aspect ratio and then
//! order them for the requested orientation.

use crate::EmulatorError;
use platform::{DisplayInfo, DisplaySource, detect_primary_display};
use serde::Serialize;

pub const DEFAULT_MAX_WIDTH: u32 = 1920;
pub const DEFAULT_MAX_HEIGHT: u32 = 1080;
pub const MIN_PANEL_DIMENSION: u32 = 320;
pub const MAX_PANEL_DIMENSION: u32 = 4096;

const DENSITY_BUCKETS: [u32; 7] = [120, 160, 213, 240, 320, 480, 640];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionChoice {
    Auto { max_width: u32, max_height: u32 },
    Fixed { width: u32, height: u32 },
}

impl ResolutionChoice {
    #[must_use]
    pub fn auto_default() -> Self {
        Self::Auto {
            max_width: DEFAULT_MAX_WIDTH,
            max_height: DEFAULT_MAX_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolutionPlan {
    pub width: u32,
    pub height: u32,
    pub density: u32,
    /// Monitor facts when the plan came from auto-detection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<DisplayInfo>,
    /// Whether the monitor was larger than the configured cap and was scaled.
    pub capped: bool,
}

impl ResolutionPlan {
    #[must_use]
    pub fn source(&self) -> Option<DisplaySource> {
        self.monitor.map(|monitor| monitor.source)
    }
}

/// Resolve an auto/fixed resolution request for one orientation.
pub fn resolve(
    choice: ResolutionChoice,
    orientation: &str,
) -> Result<ResolutionPlan, EmulatorError> {
    match choice {
        ResolutionChoice::Fixed { width, height } => {
            validate_dimensions(width, height)?;
            let (width, height) = orient_panel(width, height, orientation);
            Ok(ResolutionPlan {
                width,
                height,
                density: density_for(width, height),
                monitor: None,
                capped: false,
            })
        }
        ResolutionChoice::Auto {
            max_width,
            max_height,
        } => {
            validate_dimensions(max_width, max_height)?;
            let monitor = detect_primary_display()
                .map_err(|error| EmulatorError::Display(error.to_string()))?;
            let panel = panel_for_display(monitor, max_width, max_height, orientation);
            Ok(panel)
        }
    }
}

/// Compute a panel for a detected monitor without running detection again.
#[must_use]
pub fn panel_for_display(
    monitor: DisplayInfo,
    max_width: u32,
    max_height: u32,
    orientation: &str,
) -> ResolutionPlan {
    let (width, height, capped) =
        fit_preserving_aspect(monitor.width, monitor.height, max_width, max_height);
    let (width, height) = orient_panel(width, height, orientation);
    ResolutionPlan {
        width,
        height,
        density: density_for(width, height),
        monitor: Some(monitor),
        capped,
    }
}

/// Fit `width` x `height` inside a maximum box without changing aspect ratio.
/// Small monitors are never upscaled.
#[must_use]
pub fn fit_preserving_aspect(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32, bool) {
    if width <= max_width && height <= max_height {
        return (round_even(width), round_even(height), false);
    }
    let scale = (f64::from(max_width) / f64::from(width))
        .min(f64::from(max_height) / f64::from(height))
        .min(1.0);
    let scaled_width = clamp_dimension(round_even_f64(f64::from(width) * scale));
    let scaled_height = clamp_dimension(round_even_f64(f64::from(height) * scale));
    (scaled_width, scaled_height, true)
}

/// Order panel axes for the requested orientation.
#[must_use]
pub fn orient_panel(width: u32, height: u32, orientation: &str) -> (u32, u32) {
    let wide = width.max(height);
    let tall = width.min(height);
    if orientation == "landscape" {
        (wide, tall)
    } else {
        (tall, wide)
    }
}

/// Pick an Android density bucket that keeps the short edge near 720dp.
#[must_use]
pub fn density_for(width: u32, height: u32) -> u32 {
    let short_edge = width.min(height);
    let target = 160.0 * f64::from(short_edge) / 720.0;
    let mut best = DENSITY_BUCKETS[0];
    let mut best_distance = f64::MAX;
    for bucket in DENSITY_BUCKETS {
        let distance = (f64::from(bucket) - target).abs();
        if distance < best_distance {
            best = bucket;
            best_distance = distance;
        }
    }
    best
}

/// Parse `auto` or `WxH`.
pub fn parse_resolution_arg(value: &str) -> Result<ResolutionChoice, EmulatorError> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("auto") {
        return Ok(ResolutionChoice::auto_default());
    }
    let (width, height) = parse_dimensions(value)?;
    Ok(ResolutionChoice::Fixed { width, height })
}

/// Parse a `WxH` maximum box used by `--max-resolution`.
pub fn parse_max_resolution(value: &str) -> Result<(u32, u32), EmulatorError> {
    parse_dimensions(value.trim())
}

fn parse_dimensions(value: &str) -> Result<(u32, u32), EmulatorError> {
    let (width, height) = value.split_once(['x', 'X']).ok_or_else(|| {
        EmulatorError::Invalid(format!(
            "resolution `{value}` must be `auto` or WIDTHxHEIGHT, for example 1920x1080"
        ))
    })?;
    let width = width.trim().parse::<u32>().map_err(|_| {
        EmulatorError::Invalid(format!("resolution width in `{value}` is not a number"))
    })?;
    let height = height.trim().parse::<u32>().map_err(|_| {
        EmulatorError::Invalid(format!("resolution height in `{value}` is not a number"))
    })?;
    validate_dimensions(width, height)?;
    Ok((width, height))
}

pub fn validate_dimensions(width: u32, height: u32) -> Result<(), EmulatorError> {
    if !(MIN_PANEL_DIMENSION..=MAX_PANEL_DIMENSION).contains(&width)
        || !(MIN_PANEL_DIMENSION..=MAX_PANEL_DIMENSION).contains(&height)
    {
        return Err(EmulatorError::Invalid(format!(
            "display dimensions must be between {MIN_PANEL_DIMENSION} and {MAX_PANEL_DIMENSION} pixels"
        )));
    }
    Ok(())
}

fn clamp_dimension(value: u32) -> u32 {
    value.clamp(MIN_PANEL_DIMENSION, MAX_PANEL_DIMENSION)
}

fn round_even(value: u32) -> u32 {
    value & !1
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn round_even_f64(value: f64) -> u32 {
    let rounded = value.round().max(0.0) as u32;
    rounded & !1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(width: u32, height: u32) -> DisplayInfo {
        DisplayInfo {
            width,
            height,
            refresh_hz: 60.0,
            source: DisplaySource::Xrandr,
        }
    }

    #[test]
    fn caps_a_4k_monitor_to_1080p() {
        let plan = panel_for_display(monitor(3840, 2160), 1920, 1080, "landscape");
        assert_eq!((plan.width, plan.height), (1920, 1080));
        assert_eq!(plan.density, 240);
        assert!(plan.capped);
    }

    #[test]
    fn preserves_an_ultrawide_aspect_ratio() {
        let plan = panel_for_display(monitor(3440, 1440), 1920, 1080, "landscape");
        assert_eq!((plan.width, plan.height), (1920, 804));
        assert_eq!(plan.density, 160);
        assert!(plan.capped);
    }

    #[test]
    fn does_not_upscale_a_small_monitor() {
        let plan = panel_for_display(monitor(1366, 768), 1920, 1080, "landscape");
        assert_eq!((plan.width, plan.height), (1366, 768));
        assert!(!plan.capped);
    }

    #[test]
    fn orders_panel_axes_for_orientation() {
        assert_eq!(orient_panel(1080, 1920, "landscape"), (1920, 1080));
        assert_eq!(orient_panel(1920, 1080, "portrait"), (1080, 1920));
        assert_eq!(orient_panel(1080, 1920, "portrait"), (1080, 1920));
    }

    #[test]
    fn density_uses_android_buckets() {
        assert_eq!(density_for(1920, 1080), 240);
        assert_eq!(density_for(1080, 1920), 240);
        assert_eq!(density_for(1280, 720), 160);
        assert_eq!(density_for(2560, 1440), 320);
        assert_eq!(density_for(3840, 2160), 480);
        assert_eq!(density_for(320, 320), 120);
    }

    #[test]
    fn parses_auto_and_custom_resolution() {
        assert_eq!(
            parse_resolution_arg("auto").expect("auto"),
            ResolutionChoice::auto_default()
        );
        assert_eq!(
            parse_resolution_arg("1920X1080").expect("custom"),
            ResolutionChoice::Fixed {
                width: 1920,
                height: 1080
            }
        );
        assert!(parse_resolution_arg("wide").is_err());
        assert!(parse_resolution_arg("100x100").is_err());
    }

    #[test]
    fn fixed_resolution_respects_orientation() {
        let plan = resolve(
            ResolutionChoice::Fixed {
                width: 1920,
                height: 1080,
            },
            "portrait",
        )
        .expect("fixed plan");
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(plan.density, 240);
    }
}
