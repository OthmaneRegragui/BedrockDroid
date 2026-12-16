//! Launch, stop, and gaming-mode workflows.

use super::support::{device_summary, display_error, exit_summary, report_stage, tokio_runtime};
use crate::model::Event;
use bd_home::Home;
use eframe::egui;
use emulator_android::{
    GpuMode, GuestMemory, LaunchOptions, MachineProfile, PlayEvent, PlayMode, PlayOptions,
    ScrcpyQuality,
};
use std::sync::mpsc;
use std::time::Duration;

const BOOT_TIMEOUT: Duration = Duration::from_secs(300);

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub(super) fn launch_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    avd: &str,
    repaint: &egui::Context,
    headless: bool,
    gpu: GpuMode,
    orientation: &str,
    auto_run: Option<&str>,
    fullscreen: bool,
    integrated_input: bool,
    scrcpy_quality: ScrcpyQuality,
    guest_memory: GuestMemory,
    freeze_apps: bool,
) {
    let result = launch_emulator(
        home,
        tx,
        avd,
        repaint,
        headless,
        gpu,
        orientation,
        auto_run,
        fullscreen,
        integrated_input,
        scrcpy_quality,
        guest_memory,
        freeze_apps,
    );
    if let Err(message) = result {
        let _ = tx.send(Event::Failed(message));
    }
}

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn launch_emulator(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    avd: &str,
    repaint: &egui::Context,
    headless: bool,
    gpu: GpuMode,
    orientation: &str,
    auto_run: Option<&str>,
    fullscreen: bool,
    integrated_input: bool,
    scrcpy_quality: ScrcpyQuality,
    guest_memory: GuestMemory,
    freeze_apps: bool,
) -> Result<(), String> {
    let mut auto_gaming = false;
    if integrated_input && !headless {
        if let Some(installation) = ensure_input_bridge(home, tx) {
            let _ = tx.send(Event::Log(if installation.major >= 3 {
                format!(
                    "Automatic input integration: scrcpy {}.x will forward the host mouse, \
                     keyboard, and gamepad through UHID.",
                    installation.major
                )
            } else {
                format!(
                    "Automatic input integration: scrcpy {}.x will forward the host mouse and \
                     keyboard through UHID; gamepad forwarding needs scrcpy 3+.",
                    installation.major
                )
            }));
            return launch_integrated(
                home,
                tx,
                avd,
                repaint,
                gpu,
                orientation,
                auto_run,
                fullscreen,
                scrcpy_quality,
                guest_memory,
                freeze_apps,
            );
        }
        auto_gaming = true;
    }

    launch_windowed(
        home,
        tx,
        avd,
        repaint,
        headless,
        gpu,
        orientation,
        auto_run,
        fullscreen,
        auto_gaming,
        guest_memory,
    )
}

fn ensure_input_bridge(
    home: &Home,
    tx: &mpsc::Sender<Event>,
) -> Option<emulator_android::ScrcpyInstallation> {
    let existing = emulator_android::find_scrcpy_in(home).ok();
    if existing
        .as_ref()
        .is_some_and(|found| found.major == emulator_android::SCRCPY_PINNED_MAJOR)
    {
        return existing;
    }

    let _ = tx.send(Event::Log(format!(
        "Automatic input integration: downloading scrcpy {} into the project runtime...",
        emulator_android::SCRCPY_PINNED_RELEASE
    )));
    match provision::scrcpy::ensure(home) {
        Ok(ensured) => {
            if let Some(warning) = ensured.warning {
                let _ = tx.send(Event::Log(format!("Input integration warning: {warning}.")));
            }
            let _ = tx.send(Event::Status(crate::model::StatusSnapshot::load(home)));
            Some(ensured.installation)
        }
        Err(error) => {
            let _ = tx.send(Event::InputUnavailable {
                reason: format!(
                    "{error}; install scrcpy 3 or newer with `sudo dnf install scrcpy`"
                ),
            });
            None
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn launch_windowed(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    avd: &str,
    repaint: &egui::Context,
    headless: bool,
    gpu: GpuMode,
    orientation: &str,
    auto_run: Option<&str>,
    fullscreen: bool,
    auto_gaming: bool,
    guest_memory: GuestMemory,
) -> Result<(), String> {
    report_stage(tx, format!("Starting Android Emulator with AVD `{avd}`"))?;
    let memory = emulator_android::list_avds(home)
        .ok()
        .and_then(|avds| avds.into_iter().find(|candidate| candidate.name == avd))
        .map_or_else(Default::default, |summary| {
            guest_memory.resolve(MachineProfile::detect(&summary))
        });
    let options = LaunchOptions {
        avd: avd.to_owned(),
        headless,
        gpu,
        memory_mib: memory.memory_mib,
        cpus: memory.cpus,
        port: 0,
        boot_timeout: BOOT_TIMEOUT,
        fullscreen,
        vsync_hz: None,
    };
    let runtime = tokio_runtime()?;
    runtime.block_on(async {
        // Tokio's process reactor must be entered before spawning the child,
        // so the entire emulator lifecycle runs inside this async block.
        let mut running = emulator_android::start(home, &options).map_err(display_error)?;
        let serial = running.serial().to_owned();
        let pid = running.pid();
        let log_dir = running.paths().run_dir.clone();
        let _ = tx.send(Event::Started {
            serial: serial.clone(),
            log_dir,
            pid,
        });

        let adb = emulator_android::isolated_adb(home).map_err(display_error)?;
        let info = match running.wait_for_boot(&adb, BOOT_TIMEOUT).await {
            Ok(info) => info,
            Err(error) => {
                let _ = running.shutdown(&adb).await;
                let _ = tx.send(Event::Failed(format!(
                    "Android did not finish booting: {error}"
                )));
                return Ok(());
            }
        };
        let _ = tx.send(Event::Booted {
            details: device_summary(&info),
        });

        let mut hotkeys_ready = false;
        if !headless {
            let hotkey_tx = tx.clone();
            let hotkey_repaint = repaint.clone();
            match emulator_android::HotkeyWatcher::start(pid, move |hotkey| {
                let _ = hotkey_tx.send(Event::GamingHotkey(hotkey));
                hotkey_repaint.request_repaint();
            }) {
                Ok(watcher) => {
                    hotkeys_ready = true;
                    let _ = tx.send(Event::HotkeysReady(watcher));
                }
                Err(error) => {
                    let _ = tx.send(Event::Log(format!(
                        "Could not install gaming hotkeys: {error}"
                    )));
                }
            }
        }

        if let Err(error) = adb.tune_interactive(&serial).await {
            let _ = tx.send(Event::Log(format!(
                "Could not apply the emulator performance profile: {error}"
            )));
        }
        if memory.low_memory
            && let Err(error) = adb.tune_low_memory(&serial).await
        {
            let _ = tx.send(Event::Log(format!(
                "Could not apply the low-memory guest profile: {error}"
            )));
        }
        let launch_packages = emulator_android::ensure_launch_packages(&adb, &serial).await;
        if launch_packages.enabled > 0 {
            let _ = tx.send(Event::Log(format!(
                "Re-enabled {} package(s) needed for the emulator home screen.",
                launch_packages.enabled
            )));
        }
        for error in launch_packages.errors {
            let _ = tx.send(Event::Log(format!(
                "Could not re-enable a launch package: {error}"
            )));
        }
        if let Err(error) = adb
            .apply_orientation(&serial, orientation == "landscape")
            .await
        {
            let _ = tx.send(Event::Log(format!(
                "Could not lock the Android orientation: {error}"
            )));
        } else {
            let _ = tx.send(Event::Log(format!(
                "Android orientation set to {orientation}."
            )));
        }
        if !headless && let Some(package) = auto_run {
            match adb
                .set_immersive_mode_for_package(&serial, Some(package), true)
                .await
            {
                Ok(()) => {
                    let _ = tx.send(Event::Log(format!(
                        "Android system bars hidden while `{package}` is in front \
                         (policy_control verified)."
                    )));
                }
                Err(error) => {
                    let _ = tx.send(Event::Log(format!(
                        "Could not hide the Android system bars for `{package}`: {error}"
                    )));
                }
            }
        } else if !headless && let Err(error) = adb.set_immersive_mode(&serial, false).await {
            let _ = tx.send(Event::Log(format!(
                "Could not restore the Android system bars: {error}"
            )));
        }
        if let Some(package) = auto_run {
            match adb.launch_package(&serial, package).await {
                Ok(details) => {
                    let _ = tx.send(Event::Log(format!("Auto-run: {details}.")));
                    if !headless {
                        match adb.lock_task_for_package(&serial, package).await {
                            Ok(task_id) => {
                                let _ = tx.send(Event::Log(format!(
                                    "Kiosk mode: task {task_id} is pinned; Home, Recents, Back, \
                                     the notification shade, and heads-up alerts are blocked."
                                )));
                            }
                            Err(error) => {
                                let _ = tx.send(Event::Log(format!(
                                    "Could not pin `{package}` to the screen: {error}"
                                )));
                            }
                        }
                    }
                }
                Err(error) => {
                    let _ = tx.send(Event::Log(format!(
                        "Could not auto-run `{package}`: {error}"
                    )));
                }
            }
        }

        if fullscreen {
            match running.enter_fullscreen() {
                Ok(true) => {
                    let _ = tx.send(Event::Log("Emulator window is fullscreen.".to_owned()));
                }
                Ok(false) => {
                    let _ = tx.send(Event::Log(
                        "Fullscreen is not available on this platform.".to_owned(),
                    ));
                }
                Err(error) => {
                    let _ = tx.send(Event::Log(format!(
                        "Could not make the emulator fullscreen: {error}"
                    )));
                }
            }
        }

        if auto_gaming {
            if hotkeys_ready {
                let result = emulator_android::set_gaming_mode(home, pid, &serial, true)
                    .await
                    .map_err(display_error);
                let _ = tx.send(Event::GamingMode {
                    enabled: true,
                    result,
                });
            } else {
                let _ = tx.send(Event::Log(
                    "Not capturing the pointer automatically because the gaming hotkeys could \
                     not be installed; keyboard and mouse still work in the emulator window."
                        .to_owned(),
                ));
            }
        }

        match running.wait_for_exit().await {
            Ok(exit) => {
                let _ = tx.send(Event::Stopped {
                    success: exit.exit_success,
                    details: exit_summary(&exit),
                });
            }
            Err(error) => {
                let _ = tx.send(Event::Stopped {
                    success: false,
                    details: format!("The emulator process could not be reaped: {error}"),
                });
            }
        }
        Ok(())
    })
}

/// Boot headless and let scrcpy own the window, keyboard, mouse, and gamepad.
/// The UHID backend makes Android see real input devices instead of the
/// emulator's window-level keyboard and touch translation.
#[allow(clippy::too_many_arguments)]
fn launch_integrated(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    avd: &str,
    repaint: &egui::Context,
    gpu: GpuMode,
    orientation: &str,
    auto_run: Option<&str>,
    fullscreen: bool,
    scrcpy_quality: ScrcpyQuality,
    guest_memory: GuestMemory,
    freeze_apps: bool,
) -> Result<(), String> {
    report_stage(tx, format!("Starting Android Emulator with AVD `{avd}`"))?;
    let options = PlayOptions {
        avd: avd.to_owned(),
        orientation: orientation.to_owned(),
        auto_run_package: auto_run.map(str::to_owned),
        resolution: scrcpy_quality.auto_resolution(),
        // Fullscreen means the host window fills the monitor. Rewrite the AVD
        // panel to the same aspect ratio so the guest does not letterbox.
        update_resolution: fullscreen,
        boot_timeout: BOOT_TIMEOUT,
        gpu,
        fullscreen,
        scrcpy_quality,
        guest_memory,
        mode: PlayMode::Scrcpy,
        freeze_apps,
        handle_ctrl_c: false,
    };
    let runtime = tokio_runtime()?;
    runtime.block_on(async {
        let events = tx.clone();
        let play_repaint = repaint.clone();
        let result = emulator_android::play(home, &options, move |event| {
            let event = match event {
                PlayEvent::Stage(message) => Event::Log(format!("Input integration: {message}")),
                PlayEvent::Warning(message) => {
                    Event::Log(format!("Input integration warning: {message}"))
                }
                PlayEvent::Resolution {
                    width,
                    height,
                    density,
                    updated,
                    ..
                } => Event::Log(format!(
                    "Input integration: panel is {width}x{height} at {density} dpi{}.",
                    if updated { " (updated)" } else { "" }
                )),
                PlayEvent::Started {
                    serial,
                    pid,
                    log_dir,
                } => Event::Started {
                    serial,
                    log_dir,
                    pid,
                },
                PlayEvent::Booted(info) => Event::Booted {
                    details: device_summary(&info),
                },
                PlayEvent::ScrcpyStarted { version, gamepad } => Event::InputReady {
                    details: if gamepad {
                        format!("scrcpy {version} UHID (mouse, keyboard, and gamepad)")
                    } else {
                        format!("scrcpy {version} (mouse and keyboard; gamepad needs scrcpy 3+)")
                    },
                },
                PlayEvent::Note(message) => Event::Log(message),
            };
            let _ = events.send(event);
            play_repaint.request_repaint();
        })
        .await;

        match result {
            Ok(report) => {
                let success = report.scrcpy_exit_code.is_none_or(|code| code == 0)
                    && report.emulator.exit_success;
                let frontend = match report.mode {
                    PlayMode::Windowed => "Direct play session ended".to_owned(),
                    PlayMode::Scrcpy => format!(
                        "Integrated play session ended (scrcpy {})",
                        report.scrcpy_exit_code.map_or_else(
                            || "no exit code".to_owned(),
                            |code| format!("code {code}")
                        )
                    ),
                };
                let _ = tx.send(Event::Stopped {
                    success,
                    details: format!("{frontend}. {}", exit_summary(&report.emulator)),
                });
            }
            Err(error) => {
                let _ = tx.send(Event::Stopped {
                    success: false,
                    details: format!("Integrated play session failed: {error}"),
                });
            }
        }
        Ok(())
    })
}

pub(super) fn stop_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    serial: &str,
    pid: Option<u32>,
) -> Result<(), String> {
    report_stage(tx, format!("Stopping Android Emulator {serial}"))?;
    let runtime = tokio_runtime()?;
    let adb = emulator_android::isolated_adb(home).map_err(display_error)?;
    match runtime.block_on(adb.kill_emulator(serial)) {
        Ok(()) => Ok(()),
        Err(error) => {
            // `adb emu kill` is not implemented by every emulator build. Fall
            // back to the launcher's process handle so Stop remains prompt.
            if let Some(pid) = pid {
                emulator_android::terminate_process(pid).map_err(display_error)?;
                Ok(())
            } else {
                Err(display_error(error))
            }
        }
    }
}

pub(super) fn gaming_mode_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    pid: u32,
    serial: &str,
    enabled: bool,
) {
    let result = tokio_runtime().map_err(display_error).and_then(|runtime| {
        runtime.block_on(async {
            emulator_android::set_gaming_mode(home, pid, serial, enabled)
                .await
                .map_err(display_error)
        })
    });
    let _ = tx.send(Event::GamingMode { enabled, result });
}
