//! Host/guest file access for the two folders users normally need in Play:
//! Android's shared Downloads folder and Minecraft's data folder.
//!
//! The Android Emulator has no built-in shared-folder mount for this image, so
//! BedrockDroid keeps a project-local staging directory and copies with ADB.
//! Nothing outside `<home>/shared` is written on the host, and every guest
//! path is restricted to shared storage by `android-adb`.

use android_adb::Adb;
use bd_home::Home;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::EmulatorError;

/// A curated guest folder exposed to the host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestFolder {
    /// `/sdcard/Download`, where the Play Store and browser save files.
    #[default]
    Downloads,
    /// Minecraft's app-specific external files, including worlds, resource
    /// packs, behavior packs, and screenshots.
    Minecraft,
}

impl GuestFolder {
    pub const ALL: [Self; 2] = [Self::Downloads, Self::Minecraft];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloads => "Downloads",
            Self::Minecraft => "Minecraft",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Downloads => {
                "Shared Android Downloads: files saved by the Play Store, browser, and apps."
            }
            Self::Minecraft => {
                "Minecraft external data: worlds, resource packs, behavior packs, and screenshots."
            }
        }
    }

    /// Candidate guest paths, in the order they are probed.
    #[must_use]
    pub fn guest_paths(self) -> &'static [&'static str] {
        match self {
            Self::Downloads => &["/sdcard/Download", "/sdcard/downloads"],
            Self::Minecraft => &[
                "/sdcard/Android/data/com.mojang.minecraftpe/files",
                "/sdcard/Android/data/com.mojang.minecraftpe/files/games/com.mojang",
                "/sdcard/games/com.mojang",
            ],
        }
    }

    /// Project-local host directory mirrored with this guest folder.
    #[must_use]
    pub fn host_dir(self, home: &Home) -> PathBuf {
        match self {
            Self::Downloads => home.shared_dir().join("downloads"),
            Self::Minecraft => home.shared_dir().join("minecraft"),
        }
    }
}

/// Direction of one file transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    /// Guest -> host.
    Pull,
    /// Host -> guest.
    Push,
}

impl TransferDirection {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pull => "Copy from Android",
            Self::Push => "Copy to Android",
        }
    }
}

/// Result of one transfer, suitable for the activity log and `--json`.
#[derive(Debug, Clone, Serialize)]
pub struct FileTransferReport {
    pub folder: GuestFolder,
    pub direction: TransferDirection,
    pub serial: String,
    pub guest_path: String,
    pub host_path: String,
    /// Files present in the host directory after the transfer.
    pub files: usize,
    /// Bytes present in the host directory after the transfer.
    pub bytes: u64,
    /// ADB's own final progress line, if any.
    pub output: String,
    /// Set when the files synced but the guest had no file manager to open them.
    pub viewer_error: Option<String>,
}

impl FileTransferReport {
    #[must_use]
    pub fn summary(&self) -> String {
        let verb = match self.direction {
            TransferDirection::Pull => "Copied from Android",
            TransferDirection::Push => "Copied to Android",
        };
        format!(
            "{verb} {} ({} files, {} bytes): {} <-> {}",
            self.folder.label(),
            self.files,
            self.bytes,
            self.host_path,
            self.guest_path
        )
    }
}

/// Find the guest folder, creating the preferred path when it is absent.
///
/// Minecraft installs move their data between the legacy `/sdcard/games` path
/// and app-specific storage across Android versions, so all known paths are
/// probed before falling back to the preferred one.
pub async fn resolve_guest_path(
    adb: &Adb,
    serial: &str,
    folder: GuestFolder,
) -> Result<String, EmulatorError> {
    let candidates = folder.guest_paths();
    let preferred = candidates[0];
    for candidate in candidates {
        if adb.shell(serial, &["test", "-d", candidate]).await.is_ok() {
            return Ok((*candidate).to_owned());
        }
    }
    adb.make_shared_dir(serial, preferred).await?;
    Ok(preferred.to_owned())
}

/// Copy one curated folder between the host staging directory and the guest.
pub async fn transfer_files(
    home: &Home,
    adb: &Adb,
    serial: &str,
    folder: GuestFolder,
    direction: TransferDirection,
) -> Result<FileTransferReport, EmulatorError> {
    let host_dir = folder.host_dir(home);
    fs::create_dir_all(&host_dir).map_err(|source| EmulatorError::io(&host_dir, source))?;
    let guest_path = resolve_guest_path(adb, serial, folder).await?;
    let host_text = host_dir.to_string_lossy().into_owned();
    let output = match direction {
        TransferDirection::Pull => {
            adb.pull(
                serial,
                &format!("{guest_path}/."),
                &format!("{host_text}/."),
            )
            .await?
        }
        TransferDirection::Push => {
            adb.make_shared_dir(serial, &guest_path).await?;
            adb.push(serial, &format!("{host_text}/."), &guest_path)
                .await?
        }
    };
    let (files, bytes) = count_files(&host_dir);
    Ok(FileTransferReport {
        folder,
        direction,
        serial: serial.to_owned(),
        guest_path,
        host_path: host_text,
        files,
        bytes,
        output: output.trim().lines().last().unwrap_or_default().to_owned(),
        viewer_error: None,
    })
}

/// Sync the staged PC folder into the guest, then open it in Android's file
/// manager. The "shared" folder therefore shows the same files on both sides.
pub async fn sync_and_open_in_android(
    home: &Home,
    adb: &Adb,
    serial: &str,
    folder: GuestFolder,
) -> Result<FileTransferReport, EmulatorError> {
    let mut report = transfer_files(home, adb, serial, folder, TransferDirection::Push).await?;
    if let Err(error) = adb.open_shared_folder(serial, &report.guest_path).await {
        // The files are already synced; a missing guest viewer should not make
        // the whole operation look like a failed transfer.
        report.viewer_error = Some(error.to_string());
        tracing::warn!(%error, "guest folder opened after sync failed");
    }
    Ok(report)
}

/// Sync the guest folder into the staged PC folder, then open it in the host
/// file manager.
pub async fn sync_and_open_on_pc(
    home: &Home,
    adb: &Adb,
    serial: &str,
    folder: GuestFolder,
) -> Result<FileTransferReport, EmulatorError> {
    let report = transfer_files(home, adb, serial, folder, TransferDirection::Pull).await?;
    open_host_dir(home, folder)?;
    Ok(report)
}

/// Open a staged folder in the desktop file manager.
pub fn open_host_dir(home: &Home, folder: GuestFolder) -> Result<(), EmulatorError> {
    let path = folder.host_dir(home);
    fs::create_dir_all(&path).map_err(|source| EmulatorError::io(&path, source))?;
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(&path)
        .spawn()
        .map_err(|source| EmulatorError::io(&path, source))?;
    Ok(())
}

/// Count regular files and their bytes, skipping symlinks to avoid cycles.
fn count_files(root: &Path) -> (usize, u64) {
    fn visit(path: &Path, files: &mut usize, bytes: &mut u64) {
        let Ok(entries) = fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                visit(&entry.path(), files, bytes);
            } else if metadata.is_file() {
                *files += 1;
                *bytes += metadata.len();
            }
        }
    }
    let mut files = 0;
    let mut bytes = 0;
    visit(root, &mut files, &mut bytes);
    (files, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_folders_have_distinct_shared_paths() {
        let home = Home::from_env(Some(Path::new("/tmp/bd-home-test"))).expect("home");
        assert_eq!(
            GuestFolder::Downloads.host_dir(&home),
            home.shared_dir().join("downloads")
        );
        assert_eq!(
            GuestFolder::Minecraft.host_dir(&home),
            home.shared_dir().join("minecraft")
        );
        assert!(
            GuestFolder::Minecraft
                .guest_paths()
                .iter()
                .any(|path| path.contains("com.mojang.minecraftpe"))
        );
    }

    #[test]
    fn counts_files_recursively() {
        let root =
            std::env::temp_dir().join(format!("bedrockdroid-file-count-{}", std::process::id()));
        let nested = root.join("nested");
        fs::create_dir_all(&nested).expect("nested dir");
        fs::write(root.join("a.txt"), b"abc").expect("file");
        fs::write(nested.join("b.txt"), b"12345").expect("nested file");
        let (files, bytes) = count_files(&root);
        assert_eq!(files, 2);
        assert_eq!(bytes, 8);
        fs::remove_dir_all(root).expect("cleanup");
    }
}
