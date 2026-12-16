//! Shared job helpers: messaging, timeouts, and formatting.

use crate::model::{Event, LicenseDialog};
use bd_home::Home;
use emulator_android::{GuestFolder, TransferDirection};
use std::fmt::Display;
use std::sync::mpsc;
use std::time::Duration;

const LICENSE_TIMEOUT: Duration = Duration::from_secs(600);

pub(super) fn ask_license(tx: &mpsc::Sender<Event>, title: &str, text: &str) -> Result<(), String> {
    let (reply, answer) = mpsc::channel();
    tx.send(Event::License(LicenseDialog {
        title: title.to_owned(),
        text: text.to_owned(),
        reply,
    }))
    .map_err(|_| "The UI closed before the license could be shown.".to_owned())?;
    match answer.recv_timeout(LICENSE_TIMEOUT) {
        Ok(true) => Ok(()),
        Ok(false) => Err("The license was declined; nothing was installed.".to_owned()),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            Err("Timed out waiting for license acceptance; nothing was installed.".to_owned())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err("The UI closed while the license was displayed; nothing was installed.".to_owned())
        }
    }
}

pub(super) fn report_stage(
    tx: &mpsc::Sender<Event>,
    message: impl Into<String>,
) -> Result<(), String> {
    let message = message.into();
    tx.send(Event::Log(message.clone()))
        .map_err(|_| "The UI closed before the operation finished.".to_owned())?;
    tx.send(Event::Stage(message))
        .map_err(|_| "The UI closed before the operation finished.".to_owned())?;
    Ok(())
}

pub(super) fn tokio_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start the async runtime: {error}"))
}

pub(super) fn device_summary(info: &android_adb::AndroidDeviceInfo) -> String {
    format!(
        "Android {} (SDK {}) on {} · {} · boot animation {}",
        info.release.as_deref().unwrap_or("unknown"),
        info.sdk.as_deref().unwrap_or("?"),
        info.model.as_deref().unwrap_or("unknown model"),
        info.abi.as_deref().unwrap_or("unknown ABI"),
        info.bootanim.as_deref().unwrap_or("n/a")
    )
}

pub(super) fn exit_summary(exit: &emulator_android::EmulatorExit) -> String {
    let code = exit
        .exit_code
        .map_or_else(|| "no exit code".to_owned(), |code| format!("code {code}"));
    format!(
        "Android Emulator exited ({code}). Logs: {}",
        exit.logs.run_dir.display()
    )
}

pub(super) fn display_error(error: impl Display) -> String {
    error.to_string()
}

/// Copy a curated guest folder between the running Android guest and this PC.
pub(super) fn files_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    folder: GuestFolder,
    serial: &str,
    direction: TransferDirection,
) -> Result<(), String> {
    let label = format!("{} {}", direction.label(), folder.label());
    report_stage(tx, format!("{label}..."))?;
    let runtime = tokio_runtime()?;
    let adb = emulator_android::isolated_adb(home).map_err(display_error)?;
    let report = runtime
        .block_on(emulator_android::transfer_files(
            home, &adb, serial, folder, direction,
        ))
        .map_err(display_error)?;
    let _ = tx.send(Event::Log(report.summary()));
    Ok(())
}

/// Open a staged guest folder in the desktop file manager.
pub(super) fn open_folder_job(home: &Home, folder: GuestFolder) -> Result<(), String> {
    emulator_android::open_host_dir(home, folder).map_err(display_error)
}
