//! GitHub release update checks for the launcher.

use serde::Deserialize;
use std::cmp::Ordering;
use std::fmt;

pub(crate) const RELEASES_PAGE: &str = "https://github.com/OthmaneRegragui/BedrockDroid/releases";
pub(crate) const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/OthmaneRegragui/BedrockDroid/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    core: [u64; 3],
    prerelease: Option<String>,
}

impl Version {
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let trimmed = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let trimmed = trimmed.split('+').next()?;
        let (core, prerelease) = match trimmed.split_once('-') {
            Some((core, suffix)) if !suffix.is_empty() => (core, Some(suffix.to_owned())),
            Some(_) => return None,
            None => (trimmed, None),
        };
        let mut segments = core.split('.');
        let major = parse_number(segments.next()?)?;
        let minor = parse_number(segments.next()?)?;
        let patch = parse_number(segments.next()?)?;
        if segments.next().is_some() {
            return None;
        }
        Some(Self {
            core: [major, minor, patch],
            prerelease,
        })
    }

    pub(crate) fn is_newer_than(&self, current: &Self) -> bool {
        self > current
    }
}

fn parse_number(segment: &str) -> Option<u64> {
    if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => left.cmp(right),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        if let Some(prerelease) = &self.prerelease {
            write!(f, "-{prerelease}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseInfo {
    pub(crate) tag: String,
    pub(crate) version: Version,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) notes: String,
    pub(crate) published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

pub(crate) fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("workspace version is a semantic version")
}

pub(crate) fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let body = provision::download::Downloader::new()
        .get_text(LATEST_RELEASE_API)
        .map_err(|error| error.to_string())?;
    parse_latest_release(&body)
}

pub(crate) fn parse_latest_release(body: &str) -> Result<ReleaseInfo, String> {
    let release: GitHubRelease = serde_json::from_str(body)
        .map_err(|error| format!("GitHub returned an unreadable release: {error}"))?;
    if release.draft || release.prerelease {
        return Err("the latest GitHub release is a draft or pre-release".to_owned());
    }
    let version = Version::parse(&release.tag_name).ok_or_else(|| {
        format!(
            "GitHub release tag `{}` is not a semantic version",
            release.tag_name
        )
    })?;
    let tag = release.tag_name.trim().to_owned();
    let title = release
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tag.clone());
    let url = if release.html_url.trim().is_empty() {
        RELEASES_PAGE.to_owned()
    } else {
        release.html_url.trim().to_owned()
    };
    let notes = release.body.unwrap_or_default().trim().to_owned();
    let published_at = release
        .published_at
        .map(|stamp| stamp.trim().to_owned())
        .filter(|stamp| !stamp.is_empty());
    Ok(ReleaseInfo {
        tag,
        version,
        title,
        url,
        notes,
        published_at,
    })
}

pub(crate) fn is_newer(release: &ReleaseInfo) -> bool {
    release.version.is_newer_than(&current_version())
}

pub(crate) fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing to open non-HTTPS URL `{url}`"));
    }
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not open {url}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semantic_versions() {
        let current = Version::parse("0.1.0").expect("current version");
        assert!(
            Version::parse("v0.2.0")
                .expect("newer version")
                .is_newer_than(&current)
        );
        assert!(
            Version::parse("v0.1.10")
                .expect("newer patch")
                .is_newer_than(&Version::parse("0.1.9").expect("older patch"))
        );
        assert!(
            !Version::parse("v0.1.0")
                .expect("same version")
                .is_newer_than(&current)
        );
        assert!(
            Version::parse("1.0.0").expect("release") > Version::parse("1.0.0-rc.1").expect("rc")
        );
        assert_eq!(
            Version::parse("v0.1.0+build").expect("metadata ignored"),
            current
        );
        assert!(Version::parse("not-a-version").is_none());
        assert!(Version::parse("1.2").is_none());
    }

    #[test]
    fn parses_a_github_release() {
        let body = r#"{
            "tag_name": "v0.2.0",
            "name": "BedrockDroid 0.2.0",
            "html_url": "https://github.com/OthmaneRegragui/BedrockDroid/releases/tag/v0.2.0",
            "body": "Windows fixes and updates\n",
            "published_at": "2026-12-19T00:00:00Z",
            "draft": false,
            "prerelease": false
        }"#;
        let release = parse_latest_release(body).expect("release");
        assert_eq!(release.tag, "v0.2.0");
        assert_eq!(release.version.to_string(), "0.2.0");
        assert_eq!(release.title, "BedrockDroid 0.2.0");
        assert_eq!(release.notes, "Windows fixes and updates");
        assert_eq!(
            release.published_at.as_deref(),
            Some("2026-12-19T00:00:00Z")
        );
    }

    #[test]
    fn rejects_prerelease_and_malformed_tags() {
        let prerelease = r#"{"tag_name":"v0.2.0","draft":false,"prerelease":true}"#;
        assert!(parse_latest_release(prerelease).is_err());
        let bad_tag = r#"{"tag_name":"nightly","draft":false,"prerelease":false}"#;
        assert!(parse_latest_release(bad_tag).is_err());
    }

    #[test]
    fn defaults_missing_release_fields() {
        let release =
            parse_latest_release(r#"{"tag_name":"v0.2.0"}"#).expect("minimal release object");
        assert_eq!(release.title, "v0.2.0");
        assert_eq!(release.url, RELEASES_PAGE);
        assert!(release.notes.is_empty());
        assert_eq!(release.published_at, None);
    }
}
