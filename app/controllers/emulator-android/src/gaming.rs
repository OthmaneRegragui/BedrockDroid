//! Gaming mode: pointer capture, fullscreen control, and hotkey watchers.

use crate::error::EmulatorError;
use crate::launch::isolated_adb;
use bd_home::Home;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
use crate::x11;

/// Keyboard shortcuts that control gaming mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamingHotkey {
    /// F11 toggles gaming mode on and off.
    Toggle,
    /// Escape leaves gaming mode.
    Exit,
}

/// The result of a gaming-mode transition.
#[derive(Debug, Clone)]
pub struct GamingModeState {
    /// Whether the pointer is confined to the emulator window.
    pub pointer_captured: bool,
    /// Whether the guest bar override was applied successfully.
    pub guest_applied: bool,
    /// Non-fatal problems encountered while applying the mode.
    pub warnings: Vec<String>,
}

/// Watches the emulator window for gaming-mode hotkeys.
///
/// The grabs are installed on the QEMU window itself rather than the root
/// window, so they only fire while the emulator has focus and never steal keys
/// from the rest of the desktop. Escape is grabbed only while gaming mode is
/// active, leaving it available as Android's Back key otherwise.
pub struct HotkeyWatcher {
    stop: Arc<AtomicBool>,
    escape: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HotkeyWatcher {
    /// Start watching `pid`'s emulator window.
    pub fn start<F>(pid: u32, on_hotkey: F) -> Result<Self, EmulatorError>
    where
        F: Fn(GamingHotkey) + Send + 'static,
    {
        #[cfg(target_os = "linux")]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let escape = Arc::new(AtomicBool::new(false));
            let thread =
                x11::spawn_hotkey_watcher(pid, on_hotkey, Arc::clone(&stop), Arc::clone(&escape))?;
            Ok(Self {
                stop,
                escape,
                thread: Some(thread),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pid, on_hotkey);
            Err(EmulatorError::Window(
                "gaming hotkeys are only implemented for Linux/X11".to_owned(),
            ))
        }
    }

    /// Grab Escape only while gaming mode is active.
    pub fn set_escape_enabled(&self, enabled: bool) {
        self.escape.store(enabled, Ordering::SeqCst);
    }
}

impl Drop for HotkeyWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        #[cfg(target_os = "linux")]
        {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Keeps the emulator window fullscreen while it settles after boot.
///
/// The Qt window drops `_NET_WM_STATE_FULLSCREEN` when it resizes itself back to
/// the guest aspect ratio, so a one-shot request is not enough. The keeper
/// re-asserts the state for 20 seconds and then stops, leaving the host window
/// manager in control for the rest of the session.
pub struct FullscreenWatcher {
    stop: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FullscreenWatcher {
    /// Start re-asserting fullscreen for `pid`'s emulator window.
    pub fn start(pid: u32) -> Result<Self, EmulatorError> {
        #[cfg(target_os = "linux")]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let thread = x11::spawn_fullscreen_keeper(pid, Arc::clone(&stop))?;
            Ok(Self {
                stop,
                thread: Some(thread),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            Err(EmulatorError::Window(
                "fullscreen is only implemented for Linux/X11".to_owned(),
            ))
        }
    }
}

impl Drop for FullscreenWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        #[cfg(target_os = "linux")]
        {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Confine the pointer to `pid`'s emulator window for gameplay.
#[cfg(target_os = "linux")]
pub fn capture_pointer(pid: u32, capture: bool) -> Result<bool, EmulatorError> {
    x11::capture_pointer(pid, capture)
}

/// Confine the pointer to `pid`'s emulator window for gameplay.
#[cfg(not(target_os = "linux"))]
pub fn capture_pointer(_pid: u32, _capture: bool) -> Result<bool, EmulatorError> {
    Err(EmulatorError::Window(
        "pointer capture is only implemented for Linux/X11".to_owned(),
    ))
}

/// Release any pointer capture held by this process.
#[cfg(target_os = "linux")]
pub fn release_pointer_capture() {
    let _ = x11::capture_pointer(0, false);
}

/// Release any pointer capture held by this process.
#[cfg(not(target_os = "linux"))]
pub fn release_pointer_capture() {}

/// Put the emulator's host window in fullscreen, or restore it.
///
/// This controls the existing X11 window; it never restarts the emulator. It
/// returns `false` on platforms without an X11 window. The Android Emulator has
/// no working `-fullscreen` command-line flag, so the window manager state is
/// the supported path.
#[cfg(target_os = "linux")]
pub fn set_fullscreen(pid: u32, fullscreen: bool) -> Result<bool, EmulatorError> {
    x11::set_fullscreen(pid, fullscreen)
}

/// Fullscreen is only implemented for the X11 window used on Linux.
#[cfg(not(target_os = "linux"))]
pub fn set_fullscreen(_pid: u32, _fullscreen: bool) -> Result<bool, EmulatorError> {
    Ok(false)
}

/// Enter or leave gaming mode on a running emulator.
///
/// This never restarts QEMU or opens a second window. It combines host-side
/// pointer capture with the guest-side immersive bar override; failures in any
/// step are logged and reported in `warnings` instead of aborting the remaining
/// steps, so the caller can show exactly which part of the transition failed.
pub async fn set_gaming_mode(
    home: &Home,
    pid: u32,
    serial: &str,
    enabled: bool,
) -> Result<GamingModeState, EmulatorError> {
    tracing::info!(pid, serial, enabled, "changing gaming mode");
    if enabled {
        Ok(enable_gaming_mode(home, pid, serial).await)
    } else {
        Ok(disable_gaming_mode(home, pid, serial).await)
    }
}

async fn enable_gaming_mode(home: &Home, pid: u32, serial: &str) -> GamingModeState {
    let mut warnings = Vec::new();
    let pointer_captured = match capture_pointer(pid, true) {
        Ok(captured) => captured,
        Err(error) => {
            tracing::error!(
                pid,
                serial,
                %error,
                "gaming mode: could not capture the pointer"
            );
            warnings.push(format!("pointer: could not capture the pointer: {error}"));
            false
        }
    };

    let guest_applied = match isolated_adb(home) {
        Ok(adb) => match adb.set_immersive_mode(serial, true).await {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(
                    pid,
                    serial,
                    %error,
                    "gaming mode: could not hide the Android system bars"
                );
                warnings.push(format!(
                    "guest bars: could not hide the Android system bars: {error}"
                ));
                false
            }
        },
        Err(error) => {
            tracing::error!(
                pid,
                serial,
                %error,
                "gaming mode: could not prepare ADB for the guest bar override"
            );
            warnings.push(format!("guest bars: could not prepare ADB: {error}"));
            false
        }
    };

    let state = GamingModeState {
        pointer_captured,
        guest_applied,
        warnings,
    };
    tracing::info!(
        pid,
        serial,
        pointer_captured = state.pointer_captured,
        guest_applied = state.guest_applied,
        warnings = state.warnings.len(),
        "gaming mode enabled"
    );
    state
}

async fn disable_gaming_mode(home: &Home, pid: u32, serial: &str) -> GamingModeState {
    let mut warnings = Vec::new();
    let guest_applied = match isolated_adb(home) {
        Ok(adb) => match adb.set_immersive_mode(serial, false).await {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(
                    pid,
                    serial,
                    %error,
                    "gaming mode: could not restore the Android system bars"
                );
                warnings.push(format!(
                    "guest bars: could not restore the Android system bars: {error}"
                ));
                false
            }
        },
        Err(error) => {
            tracing::error!(
                pid,
                serial,
                %error,
                "gaming mode: could not prepare ADB to restore the guest bars"
            );
            warnings.push(format!("guest bars: could not prepare ADB: {error}"));
            false
        }
    };

    let pointer_captured = match capture_pointer(pid, false) {
        Ok(captured) => captured,
        Err(error) => {
            tracing::error!(
                pid,
                serial,
                %error,
                "gaming mode: could not release the pointer"
            );
            warnings.push(format!("pointer: could not release the pointer: {error}"));
            // The grab may still be held; report the conservative state.
            true
        }
    };

    let state = GamingModeState {
        pointer_captured,
        guest_applied,
        warnings,
    };
    tracing::info!(
        pid,
        serial,
        pointer_captured = state.pointer_captured,
        guest_applied = state.guest_applied,
        warnings = state.warnings.len(),
        "gaming mode disabled"
    );
    state
}
