use crate::archive;
use crate::download::{Artifact, Downloader};
use crate::xml;
use crate::{
    ProvisionError, ensure_absent, host_android_abi, now_unix_secs, remove_if_present,
    write_json_atomic,
};
use bd_home::Home;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

const IMAGE_REPOSITORY_BASE: &str = "https://dl.google.com/android/repository/sys-img";
const GOOGLE_APIS_XML: &str =
    "https://dl.google.com/android/repository/sys-img/google_apis/sys-img2-3.xml";
const GOOGLE_PLAY_XML: &str =
    "https://dl.google.com/android/repository/sys-img/google_apis_playstore/sys-img2-3.xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidTag {
    GoogleApis,
    GooglePlay,
}

impl AndroidTag {
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::GoogleApis => "google_apis",
            Self::GooglePlay => "google_apis_playstore",
        }
    }

    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::GoogleApis => "Google APIs",
            Self::GooglePlay => "Google Play",
        }
    }

    #[must_use]
    pub fn play_store(self) -> bool {
        matches!(self, Self::GooglePlay)
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::GoogleApis => "Official Google APIs image (Google services, no Play Store)",
            Self::GooglePlay => "Official Google Play image (includes Play Store; emulator-only)",
        }
    }

    fn repository_url(self) -> &'static str {
        match self {
            Self::GoogleApis => GOOGLE_APIS_XML,
            Self::GooglePlay => GOOGLE_PLAY_XML,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AndroidImage {
    /// API label as published, for example `36` or `36.1`.
    pub api: String,
    pub tag: AndroidTag,
    pub tag_display: String,
    pub abi: String,
    pub revision: String,
    pub display_name: String,
    pub url: String,
    pub size: u64,
    pub sha1: String,
    pub license_id: String,
    pub license_text: String,
    /// Official Google system images target the Android Emulator's virtual
    /// hardware. Stock QEMU is not a supported backend for them.
    pub backend: String,
    pub play_store: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidImageManifest {
    pub api: String,
    pub tag: String,
    pub abi: String,
    pub revision: String,
    pub source_url: String,
    pub sha1: String,
    pub license_id: String,
    pub backend: String,
    pub installed_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledAndroidImage {
    pub path: PathBuf,
    pub api: String,
    pub tag: AndroidTag,
    pub abi: String,
    pub backend: String,
}

/// Download the official repository documents and return the stable images
/// matching the requested tag and ABI.
pub fn catalog(
    home: &Home,
    tag: Option<AndroidTag>,
    abi: Option<&str>,
) -> Result<Vec<AndroidImage>, ProvisionError> {
    home.ensure_layout()?;
    let abi = abi
        .map(str::to_owned)
        .or_else(|| host_android_abi().map(str::to_owned))
        .ok_or_else(|| {
            ProvisionError::Unsupported(format!(
                "no official Android image ABI is mapped for host architecture `{}`",
                std::env::consts::ARCH
            ))
        })?;
    let tags: Vec<AndroidTag> = match tag {
        Some(tag) => vec![tag],
        None => vec![AndroidTag::GoogleApis, AndroidTag::GooglePlay],
    };
    let downloader = Downloader::new();
    let mut images = Vec::new();
    for tag in tags {
        let path = home
            .downloads_dir()
            .join(format!("sys-img-{}.xml", tag.id()));
        downloader.download(
            &Artifact::new(
                format!("{} system-image catalog", tag.display()),
                tag.repository_url(),
            ),
            &path,
        )?;
        let text =
            std::fs::read_to_string(&path).map_err(|source| ProvisionError::io(&path, source))?;
        images.extend(parse_catalog(&text, tag, &abi));
    }
    images.sort_by(|left, right| {
        right
            .api_sort_key()
            .partial_cmp(&left.api_sort_key())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.tag.id().cmp(right.tag.id()))
    });
    Ok(images)
}

impl AndroidImage {
    fn api_sort_key(&self) -> f64 {
        self.api.parse::<f64>().unwrap_or(0.0)
    }

    #[must_use]
    pub fn license_summary(&self) -> String {
        format!(
            "{} (license `{}`) from {}",
            self.display_name, self.license_id, self.url
        )
    }
}

/// Install one catalog image into `sdk/system-images/...` after verifying the
/// official archive checksum.
pub fn install_image(
    home: &Home,
    image: &AndroidImage,
    force: bool,
    keep_archive: bool,
) -> Result<InstalledAndroidImage, ProvisionError> {
    home.ensure_layout()?;
    let target = home
        .sdk_dir()
        .join("system-images")
        .join(format!("android-{}", image.api))
        .join(image.tag.id())
        .join(&image.abi);
    ensure_absent(&target, force)?;

    let archive_name = image
        .url
        .rsplit('/')
        .next()
        .ok_or_else(|| ProvisionError::Metadata("image URL has no file name".to_owned()))?;
    let archive_path = home.downloads_dir().join(archive_name);
    let downloader = Downloader::new();
    downloader.download(
        &Artifact::new(
            format!("{} {} {}", image.tag.display(), image.api, image.abi),
            image.url.clone(),
        )
        .with_size(image.size)
        .with_sha1(image.sha1.clone()),
        &archive_path,
    )?;

    let staging = home.downloads_dir().join(format!(
        "android-image-extract-{}-{}",
        std::process::id(),
        image.api.replace('.', "_")
    ));
    let _ = std::fs::remove_dir_all(&staging);
    archive::extract_zip(&archive_path, &staging)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
    }
    if target.exists() {
        crate::remove_tree_checked(home, &target)?;
    }
    std::fs::rename(&staging, &target).map_err(|source| ProvisionError::io(&target, source))?;

    let manifest = AndroidImageManifest {
        api: image.api.clone(),
        tag: image.tag.id().to_owned(),
        abi: image.abi.clone(),
        revision: image.revision.clone(),
        source_url: image.url.clone(),
        sha1: image.sha1.clone(),
        license_id: image.license_id.clone(),
        backend: image.backend.clone(),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&target.join("provision.json"), &manifest)?;

    if !keep_archive {
        remove_if_present(&archive_path)?;
    }

    Ok(InstalledAndroidImage {
        path: target,
        api: image.api.clone(),
        tag: image.tag,
        abi: image.abi.clone(),
        backend: image.backend.clone(),
    })
}

fn parse_catalog(text: &str, tag: AndroidTag, abi: &str) -> Vec<AndroidImage> {
    let licenses = parse_licenses(text);
    let mut by_key: BTreeMap<(String, String), AndroidImage> = BTreeMap::new();

    for block in xml::blocks(text, "<remotePackage", "</remotePackage>") {
        let Some(path) = xml::tag_attribute(block, "remotePackage", "path") else {
            continue;
        };
        let parts: Vec<&str> = path.split(';').collect();
        if parts.len() != 4
            || parts[0] != "system-images"
            || parts[2] != tag.id()
            || parts[3] != abi
        {
            continue;
        }
        let Some(api) = parts[1].strip_prefix("android-") else {
            continue;
        };
        if !is_stable_api(api) {
            continue;
        }
        if xml::tag_text(block, "obsolete").as_deref() == Some("true") {
            continue;
        }
        if let Some(channel) = xml::tag_attribute(block, "channelRef", "ref")
            && channel != "channel-0"
        {
            continue;
        }
        let Some(display_name) = xml::tag_text(block, "display-name") else {
            continue;
        };
        let Some(license_id) = xml::tag_attribute(block, "uses-license", "ref") else {
            continue;
        };
        let Some(license_text) = licenses.get(&license_id) else {
            continue;
        };
        let revision = xml::blocks(block, "<revision>", "</revision>")
            .into_iter()
            .next()
            .map_or_else(
                || "0.0.0".to_owned(),
                |revision| {
                    format!(
                        "{}.{}.{}",
                        xml::tag_text(revision, "major").unwrap_or_else(|| "0".to_owned()),
                        xml::tag_text(revision, "minor").unwrap_or_else(|| "0".to_owned()),
                        xml::tag_text(revision, "micro").unwrap_or_else(|| "0".to_owned())
                    )
                },
            );
        let Some(complete) = xml::blocks(block, "<complete>", "</complete>")
            .into_iter()
            .next()
        else {
            continue;
        };
        let Some(size) = xml::tag_text(complete, "size").and_then(|size| size.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(sha1) = xml::tag_text(complete, "checksum") else {
            continue;
        };
        let Some(url) = xml::tag_text(complete, "url") else {
            continue;
        };
        let url = if url.starts_with("https://") {
            url
        } else {
            format!("{IMAGE_REPOSITORY_BASE}/{}/{url}", tag.id())
        };

        let candidate = AndroidImage {
            api: api.to_owned(),
            tag,
            tag_display: tag.display().to_owned(),
            abi: abi.to_owned(),
            revision,
            display_name,
            url,
            size,
            sha1: sha1.to_ascii_lowercase(),
            license_id,
            license_text: license_text.clone(),
            backend: "android-emulator".to_owned(),
            play_store: tag.play_store(),
        };
        let key = (candidate.api.clone(), candidate.abi.clone());
        let replace = by_key.get(&key).is_none_or(|existing| {
            revision_key(&existing.revision) < revision_key(&candidate.revision)
        });
        if replace {
            by_key.insert(key, candidate);
        }
    }

    by_key.into_values().collect()
}

fn revision_key(revision: &str) -> (u64, u64, u64) {
    let mut parts = revision
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn is_stable_api(api: &str) -> bool {
    !api.is_empty()
        && api
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
        && api.split('.').all(|part| !part.is_empty())
}

fn parse_licenses(text: &str) -> BTreeMap<String, String> {
    let mut licenses = BTreeMap::new();
    for block in xml::blocks(text, "<license id=\"", "</license>") {
        let Some(id) = xml::tag_attribute(block, "license", "id") else {
            continue;
        };
        let Some(start) = block.find('>') else {
            continue;
        };
        let Some(end) = block.find("</license>") else {
            continue;
        };
        licenses.insert(id, xml::unescape(block[start + 1..end].trim()));
    }
    licenses
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledAndroidImageEntry {
    pub path: PathBuf,
    pub api: String,
    pub tag: AndroidTag,
    pub abi: String,
    pub revision: String,
    pub backend: String,
}

/// List images that carry a provisioning manifest under the project SDK.
pub fn list_installed(home: &Home) -> Result<Vec<InstalledAndroidImageEntry>, ProvisionError> {
    let root = home.sdk_dir().join("system-images");
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for api_dir in subdirectories(&root)? {
        let Some(_api) = api_dir
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("android-"))
            .map(str::to_owned)
        else {
            continue;
        };
        for tag_dir in subdirectories(&api_dir)? {
            let Some(tag) = tag_dir
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(tag_from_id)
            else {
                continue;
            };
            for abi_dir in subdirectories(&tag_dir)? {
                let manifest_path = abi_dir.join("provision.json");
                if !manifest_path.is_file() {
                    continue;
                }
                let text = std::fs::read_to_string(&manifest_path)
                    .map_err(|source| ProvisionError::io(&manifest_path, source))?;
                let manifest: AndroidImageManifest =
                    serde_json::from_str(&text).map_err(|error| {
                        ProvisionError::Metadata(format!(
                            "invalid image manifest {}: {error}",
                            manifest_path.display()
                        ))
                    })?;
                let Some(abi) = abi_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                else {
                    continue;
                };
                entries.push(InstalledAndroidImageEntry {
                    path: abi_dir,
                    api: manifest.api,
                    tag,
                    abi,
                    revision: manifest.revision,
                    backend: manifest.backend,
                });
            }
        }
    }
    entries.sort_by(|left, right| {
        api_sort_value(&right.api)
            .partial_cmp(&api_sort_value(&left.api))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.tag.id().cmp(right.tag.id()))
    });
    Ok(entries)
}

fn tag_from_id(id: &str) -> Option<AndroidTag> {
    match id {
        "google_apis" => Some(AndroidTag::GoogleApis),
        "google_apis_playstore" => Some(AndroidTag::GooglePlay),
        _ => None,
    }
}

fn api_sort_value(api: &str) -> f64 {
    api.parse::<f64>().unwrap_or(0.0)
}

fn subdirectories(path: &std::path::Path) -> Result<Vec<PathBuf>, ProvisionError> {
    let mut directories = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|source| ProvisionError::io(path, source))? {
        let entry = entry.map_err(|source| ProvisionError::io(path, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| ProvisionError::io(&entry.path(), source))?;
        if file_type.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    Ok(directories)
}

/// Find an installed Android image manifest under the project SDK.
#[must_use]
pub fn installed_image_path(home: &Home, api: &str, tag: AndroidTag, abi: &str) -> PathBuf {
    home.sdk_dir()
        .join("system-images")
        .join(format!("android-{api}"))
        .join(tag.id())
        .join(abi)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &str = r#"<sdk-sys-img>
  <license id="android-sdk-license" type="text">SDK terms &amp; conditions</license>
  <remotePackage path="system-images;android-36;google_apis;x86_64">
    <type-details><api-level>36</api-level><tag><id>google_apis</id><display>Google APIs</display></tag><abi>x86_64</abi></type-details>
    <revision><major>7</major></revision>
    <display-name>Google APIs Intel x86_64 Atom System Image</display-name>
    <uses-license ref="android-sdk-license"/>
    <channelRef ref="channel-0"/>
    <archives><archive><complete><size>1895447397</size><checksum type="sha1">C6BF44BDCD885BB902B4BA752D111A073AD7A817</checksum><url>x86_64-36_r07.zip</url></complete></archive></archives>
  </remotePackage>
  <remotePackage path="system-images;android-canary-20261104;google_apis;x86_64">
    <display-name>Canary</display-name><uses-license ref="android-sdk-license"/><channelRef ref="channel-0"/>
    <archives><archive><complete><size>1</size><checksum type="sha1">00</checksum><url>canary.zip</url></complete></archive></archives>
  </remotePackage>
</sdk-sys-img>"#;

    #[test]
    fn parses_stable_catalog_entries() {
        let images = parse_catalog(CATALOG, AndroidTag::GoogleApis, "x86_64");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].api, "36");
        assert_eq!(images[0].size, 1_895_447_397);
        assert_eq!(
            images[0].url,
            "https://dl.google.com/android/repository/sys-img/google_apis/x86_64-36_r07.zip"
        );
        assert_eq!(images[0].sha1, "c6bf44bdcd885bb902b4ba752d111a073ad7a817");
        assert_eq!(images[0].license_text, "SDK terms & conditions");
        assert!(!images[0].play_store);
    }

    #[test]
    fn filters_by_abi_and_tag() {
        assert!(parse_catalog(CATALOG, AndroidTag::GooglePlay, "x86_64").is_empty());
        assert!(parse_catalog(CATALOG, AndroidTag::GoogleApis, "arm64-v8a").is_empty());
    }

    #[test]
    fn accepts_dotted_api_levels() {
        assert!(is_stable_api("36"));
        assert!(is_stable_api("36.1"));
        assert!(!is_stable_api("36-ext19"));
        assert!(!is_stable_api("CANARY"));
        assert!(!is_stable_api("36."));
    }
}
