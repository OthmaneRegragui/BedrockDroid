//! Contained scrcpy provisioning for the automatic UHID input bridge.
//!
//! The official Linux, macOS, and Windows release archives are downloaded from
//! GitHub into `runtime/scrcpy/<version>`, verified against the SHA-256 digest
//! published by the release API, and extracted inside the project home. The
//! client is pinned to the last SDL2 release: the emulator's H.264 encoder
//! writes BT.601 limited-range YUV without color metadata, which SDL2 renders
//! correctly, while SDL3 (scrcpy 4+) assumes BT.709 and shifts hues. A
//! color-compatible 3.x system scrcpy on `PATH` is preferred; nothing is
//! installed system-wide.

use crate::archive;
use crate::download::{Artifact, Downloader};
use crate::{ProvisionError, now_unix_secs, remove_tree_checked, write_json_atomic};
use bd_home::Home;
use emulator_android::{
    SCRCPY_PINNED_MAJOR, SCRCPY_PINNED_RELEASE, ScrcpyInstallation, find_scrcpy_in,
    parse_scrcpy_version,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const RELEASE_BASE: &str = "https://api.github.com/repos/Genymobile/scrcpy/releases/tags";

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrcpyRuntimeManifest {
    pub version: String,
    pub path: PathBuf,
    pub source: String,
    pub sha256: String,
    pub installed_at_unix_secs: u64,
}

/// The scrcpy installation selected for this launch, plus an optional warning
/// when an older scrcpy is used because the download failed.
#[derive(Debug, Clone)]
pub struct ScrcpyEnsure {
    pub installation: ScrcpyInstallation,
    pub warning: Option<String>,
}

/// Return a color-compatible scrcpy installation with UHID gamepad support,
/// downloading the pinned official release into the project runtime when
/// necessary.
///
/// A working SDL2-based 3.x scrcpy is used as-is. If a 2.x or a newer SDL3
/// release is the only installation available and the download fails, it is
/// returned with a warning so the input bridge still works.
pub fn ensure(home: &Home) -> Result<ScrcpyEnsure, ProvisionError> {
    let existing = find_scrcpy_in(home).ok();
    if let Some(found) = existing
        .as_ref()
        .filter(|found| found.major == SCRCPY_PINNED_MAJOR)
    {
        return Ok(ScrcpyEnsure {
            installation: found.clone(),
            warning: None,
        });
    }

    match install_pinned(home) {
        Ok(installation) => Ok(ScrcpyEnsure {
            installation,
            warning: None,
        }),
        Err(error) => match existing {
            Some(installation) => Ok(ScrcpyEnsure {
                warning: Some(format!(
                    "could not download scrcpy {SCRCPY_PINNED_RELEASE} ({error}); using scrcpy \
                     {}.x, which may not forward the gamepad or match the guest's colors",
                    installation.major
                )),
                installation,
            }),
            None => Err(error),
        },
    }
}

/// Download and install the pinned official scrcpy release inside the project
/// runtime. Reuses an already installed copy of the same version.
pub fn install_pinned(home: &Home) -> Result<ScrcpyInstallation, ProvisionError> {
    home.ensure_layout()?;
    let downloader = Downloader::new();
    let release_url = format!("{RELEASE_BASE}/{SCRCPY_PINNED_RELEASE}");
    let release_text = downloader.get_text(&release_url)?;
    let release: Release = serde_json::from_str(&release_text)?;
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if version.is_empty() {
        return Err(ProvisionError::Metadata(
            "the scrcpy release tag was empty".to_owned(),
        ));
    }

    let expected_name = asset_name(&release.tag_name)?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == expected_name)
        .ok_or_else(|| {
            ProvisionError::Metadata(format!(
                "scrcpy release {} has no `{expected_name}` asset",
                release.tag_name
            ))
        })?;
    let sha256 = parse_sha256(asset.digest.as_deref())?;

    let runtime_root = home.runtime_dir().join("scrcpy");
    let target = runtime_root.join(&version);
    let executable = target.join(executable_name());
    if executable.is_file() {
        if let Ok(found) = probe_installed(&executable) {
            return Ok(found);
        }
        remove_tree_checked(home, &target)?;
    }

    let archive_path = home.downloads_dir().join(&asset.name);
    downloader.download(
        &Artifact::new(
            format!("scrcpy {version}"),
            asset.browser_download_url.clone(),
        )
        .with_size(asset.size)
        .with_sha256(sha256.clone()),
        &archive_path,
    )?;

    let staging = home
        .downloads_dir()
        .join(format!("scrcpy-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let is_zip = Path::new(&asset.name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    if is_zip {
        archive::extract_zip(&archive_path, &staging)?;
    } else {
        archive::extract_tar_gz(&archive_path, &staging)?;
    }
    let staged_executable = staging.join(executable_name());
    if !staged_executable.is_file() {
        return Err(ProvisionError::Archive {
            path: archive_path,
            details: format!("scrcpy archive did not contain `{}`", executable_name()),
        });
    }

    std::fs::create_dir_all(&runtime_root)
        .map_err(|source| ProvisionError::io(&runtime_root, source))?;
    if target.exists() {
        remove_tree_checked(home, &target)?;
    }
    std::fs::rename(&staging, &target).map_err(|source| ProvisionError::io(&target, source))?;

    let executable = target.join(executable_name());
    let installation = probe_installed(&executable)?;
    let manifest = ScrcpyRuntimeManifest {
        version: version.clone(),
        path: executable,
        source: asset.browser_download_url.clone(),
        sha256,
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&target.join("manifest.json"), &manifest)?;
    Ok(installation)
}

fn asset_name(tag: &str) -> Result<String, ProvisionError> {
    let name = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => format!("scrcpy-linux-x86_64-{tag}.tar.gz"),
        ("macos", "aarch64") => format!("scrcpy-macos-aarch64-{tag}.tar.gz"),
        ("macos", "x86_64") => format!("scrcpy-macos-x86_64-{tag}.tar.gz"),
        ("windows", "x86_64") => format!("scrcpy-win64-{tag}.zip"),
        ("windows", "aarch64") => format!("scrcpy-winarm64-{tag}.zip"),
        (os, arch) => {
            return Err(ProvisionError::Unsupported(format!(
                "no official scrcpy build is mapped for {os}/{arch}"
            )));
        }
    };
    Ok(name)
}

fn parse_sha256(digest: Option<&str>) -> Result<String, ProvisionError> {
    let digest = digest.ok_or_else(|| {
        ProvisionError::Metadata("the scrcpy release asset has no SHA-256 digest".to_owned())
    })?;
    let (algorithm, value) = digest.split_once(':').ok_or_else(|| {
        ProvisionError::Metadata(format!("invalid scrcpy asset digest `{digest}`"))
    })?;
    if algorithm != "sha256"
        || value.len() != 64
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ProvisionError::Metadata(format!(
            "invalid scrcpy SHA-256 digest `{digest}`"
        )));
    }
    Ok(value.to_ascii_lowercase())
}

fn probe_installed(path: &Path) -> Result<ScrcpyInstallation, ProvisionError> {
    let output = Command::new(path)
        .arg("--version")
        .output()
        .map_err(|source| ProvisionError::io(path, source))?;
    if !output.status.success() {
        return Err(ProvisionError::Metadata(format!(
            "downloaded scrcpy at {} failed its version check: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let major = parse_scrcpy_version(&combined).0.ok_or_else(|| {
        ProvisionError::Metadata(format!(
            "downloaded scrcpy at {} did not report a version",
            path.display()
        ))
    })?;
    Ok(ScrcpyInstallation {
        path: path.to_path_buf(),
        major,
    })
}

fn executable_name() -> &'static str {
    if cfg!(windows) {
        "scrcpy.exe"
    } else {
        "scrcpy"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use bd_home::{AndroidEnvironment, Home};
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    fn temp_home(name: &str) -> (PathBuf, Home) {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root =
            std::env::temp_dir().join(format!("bd-scrcpy-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp root");
        let home = Home::resolve(
            Some(&root.join("project")),
            &root,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        home.ensure_layout().expect("layout");
        (root, home)
    }

    #[test]
    fn parses_a_sha256_digest() {
        let digest = "sha256:9f969d30cc574816077edecda65719c1c70b0aee1df1ba5fa00779ac07b8fd6e";
        assert_eq!(
            parse_sha256(Some(digest)).expect("digest"),
            "9f969d30cc574816077edecda65719c1c70b0aee1df1ba5fa00779ac07b8fd6e"
        );
    }

    #[test]
    fn rejects_a_missing_or_wrong_digest() {
        assert!(parse_sha256(None).is_err());
        assert!(parse_sha256(Some("sha256:abc")).is_err());
        assert!(
            parse_sha256(Some(
                "sha1:9f969d30cc574816077edecda65719c1c70b0aee1df1ba5fa00779ac07b8fd6e"
            ))
            .is_err()
        );
    }

    #[test]
    fn selects_the_pinned_host_release_asset() {
        let name = asset_name(SCRCPY_PINNED_RELEASE).expect("asset");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(name, "scrcpy-linux-x86_64-v3.3.4.tar.gz");
        }
    }

    #[cfg(unix)]
    #[test]
    fn ensure_uses_a_project_local_scrcpy_without_downloading() {
        use std::os::unix::fs::PermissionsExt;

        let (root, home) = temp_home("ensure");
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

        let ensured = ensure(&home).expect("ensure");
        assert_eq!(ensured.installation.major, SCRCPY_PINNED_MAJOR);
        assert!(ensured.warning.is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
