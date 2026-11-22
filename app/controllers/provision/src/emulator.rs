//! Official Android Emulator SDK package planning and installation.
//!
//! The emulator is downloaded from Google's SDK repository after an explicit
//! license acceptance, verified by size and SHA-1, and unpacked under
//! `sdk/emulator`. It is not system QEMU and it is never installed globally.

use crate::archive;
use crate::download::{Artifact, Downloader};
use crate::xml;
use crate::{
    HostOs, ProvisionError, ensure_absent, now_unix_secs, remove_if_present, remove_tree_checked,
    write_json_atomic,
};
use bd_home::Home;
use emulator_android::{EXECUTABLE_NAME, EmulatorManifest};
use serde::Serialize;
use std::path::PathBuf;

const REPOSITORY_URL: &str = "https://dl.google.com/android/repository/repository2-3.xml";
const REPOSITORY_BASE: &str = "https://dl.google.com/android/repository/";
const STABLE_CHANNEL: &str = "channel-0";

#[derive(Debug, Clone, Serialize)]
pub struct EmulatorPlan {
    pub host_os: String,
    pub host_arch: String,
    pub channel: String,
    pub revision: String,
    pub url: String,
    pub size: u64,
    pub sha1: String,
    pub license_id: String,
    pub license_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmulatorProvisionReport {
    pub manifest: PathBuf,
    pub executable: PathBuf,
    pub revision: String,
    pub version: String,
    pub source: String,
}

/// Resolve the official stable emulator package and its license without
/// downloading the emulator archive.
pub fn emulator_plan(home: &Home) -> Result<EmulatorPlan, ProvisionError> {
    home.ensure_layout()?;
    let host_os = HostOs::current().ok_or_else(|| {
        ProvisionError::Unsupported(format!(
            "no official Android Emulator download is mapped for `{}`",
            std::env::consts::OS
        ))
    })?;
    let downloader = Downloader::new();
    let repository_path = home.downloads_dir().join("repository2-3.xml");
    downloader.download(
        &Artifact::new("Android repository metadata", REPOSITORY_URL),
        &repository_path,
    )?;
    let text = std::fs::read_to_string(&repository_path)
        .map_err(|source| ProvisionError::io(&repository_path, source))?;
    parse_emulator(&text, host_os, host_arch_name())
}

/// Install the stable official emulator into `sdk/emulator`.
pub fn install_emulator(
    home: &Home,
    plan: &EmulatorPlan,
    force: bool,
    keep_archive: bool,
) -> Result<EmulatorProvisionReport, ProvisionError> {
    home.ensure_layout()?;
    let target = home.sdk_dir().join("emulator");
    ensure_absent(&target, force)?;
    if target.exists() {
        remove_tree_checked(home, &target)?;
    }
    let result = install_emulator_archive(home, plan, &target, keep_archive);
    if result.is_err() {
        let _ = remove_tree_checked(home, &target);
    }
    result
}

fn install_emulator_archive(
    home: &Home,
    plan: &EmulatorPlan,
    target: &std::path::Path,
    keep_archive: bool,
) -> Result<EmulatorProvisionReport, ProvisionError> {
    let archive_name = plan
        .url
        .rsplit('/')
        .next()
        .ok_or_else(|| ProvisionError::Metadata("emulator URL has no file name".to_owned()))?;
    let archive_path = home.downloads_dir().join(archive_name);
    let downloader = Downloader::new();
    downloader.download(
        &Artifact::new("Android Emulator", plan.url.clone())
            .with_size(plan.size)
            .with_sha1(plan.sha1.clone()),
        &archive_path,
    )?;

    let staging = home
        .downloads_dir()
        .join(format!("emulator-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    archive::extract_zip(&archive_path, &staging)?;
    let executable = staging.join(EXECUTABLE_NAME);
    if !executable.is_file() || !staging.join("source.properties").is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(ProvisionError::Archive {
            path: archive_path,
            details: format!(
                "emulator archive did not contain `{EXECUTABLE_NAME}` and source.properties"
            ),
        });
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
    }
    std::fs::rename(&staging, target).map_err(|source| ProvisionError::io(target, source))?;

    let executable = target.join(EXECUTABLE_NAME);
    let version = emulator_android::probe_version(home, &executable)?;
    let manifest_path = target.join("provision.json");
    let manifest = EmulatorManifest {
        path: executable.clone(),
        revision: plan.revision.clone(),
        source_url: plan.url.clone(),
        sha1: plan.sha1.clone(),
        license_id: plan.license_id.clone(),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&manifest_path, &manifest)?;

    if !keep_archive {
        remove_if_present(&archive_path)?;
    }

    Ok(EmulatorProvisionReport {
        manifest: manifest_path,
        executable,
        revision: plan.revision.clone(),
        version,
        source: format!("{} ({})", plan.url, plan.channel),
    })
}

fn package_revision_key(block: &str) -> (u64, u64, u64) {
    let Some(revision) = xml::blocks(block, "<revision>", "</revision>")
        .into_iter()
        .next()
    else {
        return (0, 0, 0);
    };
    (
        xml::tag_text(revision, "major")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        xml::tag_text(revision, "minor")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        xml::tag_text(revision, "micro")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
    )
}

fn parse_emulator(
    text: &str,
    host_os: HostOs,
    host_arch: &str,
) -> Result<EmulatorPlan, ProvisionError> {
    let mut candidates = xml::blocks(text, "<remotePackage", "</remotePackage>")
        .into_iter()
        .filter(|block| {
            xml::tag_attribute(block, "remotePackage", "path").as_deref() == Some("emulator")
        })
        .filter(|block| {
            xml::tag_attribute(block, "channelRef", "ref").as_deref() == Some(STABLE_CHANNEL)
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|block| package_revision_key(block));
    let package = candidates.pop().ok_or_else(|| {
        ProvisionError::Repository(
            "repository did not contain a stable `emulator` package".to_owned(),
        )
    })?;

    let revision_block = xml::blocks(package, "<revision>", "</revision>")
        .into_iter()
        .next()
        .ok_or_else(|| ProvisionError::Repository("emulator has no revision".to_owned()))?;
    let revision = format!(
        "{}.{}.{}",
        xml::tag_text(revision_block, "major").unwrap_or_else(|| "0".to_owned()),
        xml::tag_text(revision_block, "minor").unwrap_or_else(|| "0".to_owned()),
        xml::tag_text(revision_block, "micro").unwrap_or_else(|| "0".to_owned())
    );

    let archives = xml::blocks(package, "<archive>", "</archive>");
    let archive = archives
        .iter()
        .find(|block| {
            xml::tag_text(block, "host-os").as_deref() == Some(host_os.google_name())
                && xml::tag_text(block, "host-arch").as_deref() == Some(host_arch)
        })
        .or_else(|| {
            archives.iter().find(|block| {
                xml::tag_text(block, "host-os").as_deref() == Some(host_os.google_name())
            })
        })
        .ok_or_else(|| {
            ProvisionError::Repository(format!(
                "emulator has no archive for host `{}`/`{host_arch}`",
                host_os.google_name()
            ))
        })?;
    let complete = xml::blocks(archive, "<complete>", "</complete>")
        .into_iter()
        .next()
        .ok_or_else(|| {
            ProvisionError::Repository("emulator archive has no complete entry".to_owned())
        })?;
    let size = xml::tag_text(complete, "size")
        .ok_or_else(|| ProvisionError::Repository("emulator has no size".to_owned()))?
        .parse::<u64>()
        .map_err(|error| {
            ProvisionError::Repository(format!("invalid emulator archive size: {error}"))
        })?;
    let sha1 = xml::tag_text(complete, "checksum")
        .ok_or_else(|| ProvisionError::Repository("emulator has no checksum".to_owned()))?;
    let url = xml::tag_text(complete, "url")
        .ok_or_else(|| ProvisionError::Repository("emulator has no URL".to_owned()))?;
    let url = if url.starts_with("https://") {
        url
    } else {
        format!("{REPOSITORY_BASE}{url}")
    };

    let license_id = xml::tag_attribute(package, "uses-license", "ref").ok_or_else(|| {
        ProvisionError::Repository("emulator has no license reference".to_owned())
    })?;
    let license_text = xml::license_text(text, &license_id).ok_or_else(|| {
        ProvisionError::Repository(format!(
            "repository did not contain license text for `{license_id}`"
        ))
    })?;

    Ok(EmulatorPlan {
        host_os: host_os.google_name().to_owned(),
        host_arch: host_arch.to_owned(),
        channel: "stable".to_owned(),
        revision,
        url,
        size,
        sha1: sha1.to_ascii_lowercase(),
        license_id,
        license_text,
    })
}

fn host_arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        "x86" => "x86",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPOSITORY: &str = r#"<sdk-repository>
  <license id="android-sdk-license" type="text">SDK terms &amp; conditions</license>
  <remotePackage path="emulator">
    <revision><major>37</major><minor>3</minor><micro>9</micro></revision>
    <uses-license ref="android-sdk-license"/>
    <channelRef ref="channel-1"/>
    <archives>
      <archive>
        <complete><size>350070672</size><checksum type="sha1">5c3eeebb678f7f94a45a0b963409d8e875d1962d</checksum><url>emulator-linux_x64-16863232.zip</url></complete>
        <host-os>linux</host-os><host-arch>x64</host-arch>
      </archive>
    </archives>
  </remotePackage>
  <remotePackage path="emulator">
    <revision><major>37</major><minor>2</minor><micro>13</micro></revision>
    <uses-license ref="android-sdk-license"/>
    <channelRef ref="channel-0"/>
    <archives>
      <archive>
        <complete><size>349658551</size><checksum type="sha1">F41F9E31EB5CA64926603C03265C50BBC0FF4172</checksum><url>emulator-linux_x64-16740729.zip</url></complete>
        <host-os>linux</host-os><host-arch>x64</host-arch>
      </archive>
      <archive>
        <complete><size>416113219</size><checksum type="sha1">6C5E61B873E11C7D1D08683BEA089F762BAEE070</checksum><url>emulator-darwin_aarch64-16740729.zip</url></complete>
        <host-os>macosx</host-os><host-arch>aarch64</host-arch>
      </archive>
    </archives>
  </remotePackage>
</sdk-repository>"#;

    #[test]
    fn selects_the_stable_linux_package() {
        let plan = parse_emulator(REPOSITORY, HostOs::Linux, "x64").expect("plan");
        assert_eq!(plan.revision, "37.2.13");
        assert_eq!(plan.channel, "stable");
        assert_eq!(
            plan.url,
            "https://dl.google.com/android/repository/emulator-linux_x64-16740729.zip"
        );
        assert_eq!(plan.size, 349_658_551);
        assert_eq!(plan.sha1, "f41f9e31eb5ca64926603c03265c50bbc0ff4172");
        assert_eq!(plan.license_id, "android-sdk-license");
        assert!(plan.license_text.contains("SDK terms & conditions"));
    }

    #[test]
    fn selects_the_host_architecture() {
        let plan = parse_emulator(REPOSITORY, HostOs::Macos, "aarch64").expect("plan");
        assert_eq!(
            plan.url,
            "https://dl.google.com/android/repository/emulator-darwin_aarch64-16740729.zip"
        );
        assert_eq!(plan.host_arch, "aarch64");
    }

    #[test]
    fn rejects_a_repository_without_a_stable_package() {
        let beta_only = REPOSITORY.replace("channel-0", "channel-1");
        let error = parse_emulator(&beta_only, HostOs::Linux, "x64").expect_err("must fail");
        assert!(matches!(error, ProvisionError::Repository(_)));
    }

    #[test]
    fn rejects_a_missing_host_archive() {
        let error = parse_emulator(REPOSITORY, HostOs::Windows, "x64").expect_err("must fail");
        assert!(matches!(error, ProvisionError::Repository(_)));
    }
}
