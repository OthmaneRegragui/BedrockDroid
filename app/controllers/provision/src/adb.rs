use crate::archive;
use crate::download::{Artifact, Downloader};
use crate::xml;
use crate::{
    HostOs, ProvisionError, ensure_absent, now_unix_secs, remove_tree_checked, write_json_atomic,
};
use bd_home::Home;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const REPOSITORY_URL: &str = "https://dl.google.com/android/repository/repository2-3.xml";
const REPOSITORY_BASE: &str = "https://dl.google.com/android/repository/";

#[derive(Debug, Clone, Serialize)]
pub struct PlatformToolsPlan {
    pub host_os: String,
    pub revision: String,
    pub url: String,
    pub size: u64,
    pub sha1: String,
    pub license_id: String,
    pub license_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbRuntimeManifest {
    pub path: PathBuf,
    pub revision: String,
    pub source: String,
    pub sha1: String,
    pub installed_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdbProvisionReport {
    pub manifest: PathBuf,
    pub adb: PathBuf,
    pub revision: String,
    pub source: String,
    pub version_output: String,
}

/// Resolve the official platform-tools archive and its license without
/// downloading the archive itself.
pub fn platform_tools_plan(home: &Home) -> Result<PlatformToolsPlan, ProvisionError> {
    home.ensure_layout()?;
    let host_os = HostOs::current().ok_or_else(|| {
        ProvisionError::Unsupported(format!(
            "no official Android platform-tools download is mapped for `{}`",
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
    parse_platform_tools(&text, host_os)
}

pub fn provision_adb(
    home: &Home,
    plan: &PlatformToolsPlan,
    force: bool,
) -> Result<AdbProvisionReport, ProvisionError> {
    home.ensure_layout()?;
    let target = home.runtime_dir().join("platform-tools");
    ensure_absent(&target, force)?;
    if target.exists() {
        remove_tree_checked(home, &target)?;
    }

    let archive_name = plan.url.rsplit('/').next().ok_or_else(|| {
        ProvisionError::Metadata("platform-tools URL has no file name".to_owned())
    })?;
    let archive_path = home.downloads_dir().join(archive_name);
    let downloader = Downloader::new();
    downloader.download(
        &Artifact::new("Android SDK Platform-Tools", plan.url.clone())
            .with_size(plan.size)
            .with_sha1(plan.sha1.clone()),
        &archive_path,
    )?;

    let staging = home
        .downloads_dir()
        .join(format!("platform-tools-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    archive::extract_zip(&archive_path, &staging)?;
    let executable = if cfg!(windows) { "adb.exe" } else { "adb" };
    let staged_adb = staging.join(executable);
    if !staged_adb.is_file() {
        return Err(ProvisionError::Archive {
            path: archive_path,
            details: format!("platform-tools archive did not contain `{executable}`"),
        });
    }
    std::fs::rename(&staging, &target).map_err(|source| ProvisionError::io(&target, source))?;

    let adb = target.join(executable);
    let output = Command::new(&adb)
        .arg("version")
        .output()
        .map_err(|source| ProvisionError::io(&adb, source))?;
    if !output.status.success() {
        return Err(ProvisionError::Metadata(format!(
            "downloaded ADB failed its version check: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let version_output = String::from_utf8_lossy(&output.stdout).trim().to_owned();

    let manifest_path = home.runtime_dir().join("adb.json");
    let manifest = AdbRuntimeManifest {
        path: adb.clone(),
        revision: plan.revision.clone(),
        source: plan.url.clone(),
        sha1: plan.sha1.clone(),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&manifest_path, &manifest)?;

    Ok(AdbProvisionReport {
        manifest: manifest_path,
        adb,
        revision: plan.revision.clone(),
        source: plan.url.clone(),
        version_output,
    })
}

/// Import an existing local ADB binary into the project runtime.
pub fn import_adb(
    home: &Home,
    source: &Path,
    force: bool,
) -> Result<AdbProvisionReport, ProvisionError> {
    home.ensure_layout()?;
    let source = home.ensure_not_android_path(source)?;
    home.ensure_existing_file(&source)?;
    let executable = if cfg!(windows) { "adb.exe" } else { "adb" };
    let target = home.runtime_bin().join(executable);
    if target.exists() && !force {
        return Err(ProvisionError::Exists { path: target });
    }
    archive::copy_file_atomic(&source, &target)?;

    let output = Command::new(&target)
        .arg("version")
        .output()
        .map_err(|error| ProvisionError::io(&target, error))?;
    if !output.status.success() {
        return Err(ProvisionError::Metadata(format!(
            "imported ADB failed its version check: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let version_output = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let manifest_path = home.runtime_dir().join("adb.json");
    let manifest = AdbRuntimeManifest {
        path: target.clone(),
        revision: "imported".to_owned(),
        source: format!("imported from {}", source.display()),
        sha1: String::new(),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&manifest_path, &manifest)?;

    Ok(AdbProvisionReport {
        manifest: manifest_path,
        adb: target,
        revision: "imported".to_owned(),
        source: manifest.source,
        version_output,
    })
}

fn parse_platform_tools(
    xml_text: &str,
    host_os: HostOs,
) -> Result<PlatformToolsPlan, ProvisionError> {
    let package = xml::blocks(xml_text, "<remotePackage", "</remotePackage>")
        .into_iter()
        .find(|block| {
            xml::tag_attribute(block, "remotePackage", "path").as_deref() == Some("platform-tools")
        })
        .ok_or_else(|| {
            ProvisionError::Repository("repository did not contain platform-tools".to_owned())
        })?;

    let revision_block = xml::blocks(package, "<revision>", "</revision>")
        .into_iter()
        .next()
        .ok_or_else(|| ProvisionError::Repository("platform-tools has no revision".to_owned()))?;
    let revision = format!(
        "{}.{}.{}",
        xml::tag_text(revision_block, "major").unwrap_or_else(|| "0".to_owned()),
        xml::tag_text(revision_block, "minor").unwrap_or_else(|| "0".to_owned()),
        xml::tag_text(revision_block, "micro").unwrap_or_else(|| "0".to_owned())
    );

    let archive = xml::blocks(package, "<archive>", "</archive>")
        .into_iter()
        .find(|block| xml::tag_text(block, "host-os").as_deref() == Some(host_os.google_name()))
        .ok_or_else(|| {
            ProvisionError::Repository(format!(
                "platform-tools has no archive for host `{}`",
                host_os.google_name()
            ))
        })?;
    let complete = xml::blocks(archive, "<complete>", "</complete>")
        .into_iter()
        .next()
        .ok_or_else(|| {
            ProvisionError::Repository("platform-tools archive has no complete entry".to_owned())
        })?;
    let size = xml::tag_text(complete, "size")
        .ok_or_else(|| ProvisionError::Repository("platform-tools has no size".to_owned()))?
        .parse::<u64>()
        .map_err(|error| {
            ProvisionError::Repository(format!("invalid platform-tools size: {error}"))
        })?;
    let sha1 = xml::tag_text(complete, "checksum")
        .ok_or_else(|| ProvisionError::Repository("platform-tools has no checksum".to_owned()))?;
    let url = xml::tag_text(complete, "url")
        .ok_or_else(|| ProvisionError::Repository("platform-tools has no URL".to_owned()))?;
    let url = if url.starts_with("https://") {
        url
    } else {
        format!("{REPOSITORY_BASE}{url}")
    };

    let license_id = xml::tag_attribute(package, "uses-license", "ref").ok_or_else(|| {
        ProvisionError::Repository("platform-tools has no license reference".to_owned())
    })?;
    let license_text = xml::license_text(xml_text, &license_id).ok_or_else(|| {
        ProvisionError::Repository(format!(
            "repository did not contain license text for `{license_id}`"
        ))
    })?;

    Ok(PlatformToolsPlan {
        host_os: host_os.google_name().to_owned(),
        revision,
        url,
        size,
        sha1,
        license_id,
        license_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPOSITORY: &str = r#"<sdk-repository>
  <license id="android-sdk-preview-license" type="text">Preview license &amp; terms</license>
  <remotePackage path="platform-tools">
    <revision><major>37</major><minor>0</minor><micro>3</micro></revision>
    <uses-license ref="android-sdk-preview-license"/>
    <archives>
      <archive>
        <complete><size>9571024</size><checksum type="sha1">e1579b288a7ae4e9bc28dedec6a154d78b3c04ed</checksum><url>platform-tools_r37.0.3-linux.zip</url></complete>
        <host-os>linux</host-os>
      </archive>
      <archive>
        <complete><size>8188595</size><checksum type="sha1">b3fde5239ad89229d5a9178375b81c9887a24172</checksum><url>platform-tools_r37.0.3-win.zip</url></complete>
        <host-os>windows</host-os>
      </archive>
    </archives>
  </remotePackage>
</sdk-repository>"#;

    #[test]
    fn selects_the_host_archive() {
        let plan = parse_platform_tools(REPOSITORY, HostOs::Linux).expect("plan");
        assert_eq!(plan.revision, "37.0.3");
        assert_eq!(
            plan.url,
            "https://dl.google.com/android/repository/platform-tools_r37.0.3-linux.zip"
        );
        assert_eq!(plan.size, 9_571_024);
        assert_eq!(plan.sha1, "e1579b288a7ae4e9bc28dedec6a154d78b3c04ed");
        assert_eq!(plan.license_id, "android-sdk-preview-license");
        assert!(plan.license_text.contains("Preview license & terms"));
    }

    #[test]
    fn rejects_a_missing_host_archive() {
        let error = parse_platform_tools(REPOSITORY, HostOs::Macos).expect_err("must fail");
        assert!(matches!(error, ProvisionError::Repository(_)));
    }
}
