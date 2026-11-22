use crate::ProvisionError;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_TEXT_BYTES: u64 = 16 * 1024 * 1024;
/// Repository XML/JSON catalogs have no published checksum. Reuse a local copy
/// for this long so repeated plan/catalog calls do not refetch the same file.
const METADATA_CACHE_TTL: Duration = Duration::from_hours(1);

#[derive(Debug, Clone)]
pub struct Artifact {
    pub label: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hexadecimal SHA-1. Empty means the source publishes no hash;
    /// official sources used here always provide one.
    pub sha1: String,
    /// Lowercase hexadecimal SHA-256. Empty means the source publishes no
    /// SHA-256; GitHub release assets provide one.
    pub sha256: String,
}

impl Artifact {
    #[must_use]
    pub fn new(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: url.into(),
            size: 0,
            sha1: String::new(),
            sha256: String::new(),
        }
    }

    #[must_use]
    pub fn with_size(mut self, size: u64) -> Self {
        self.size = size;
        self
    }

    #[must_use]
    pub fn with_sha1(mut self, sha1: impl Into<String>) -> Self {
        self.sha1 = sha1.into().to_ascii_lowercase();
        self
    }

    #[must_use]
    pub fn with_sha256(mut self, sha256: impl Into<String>) -> Self {
        self.sha256 = sha256.into().to_ascii_lowercase();
        self
    }
}

pub struct Downloader {
    agent: ureq::Agent,
}

impl Downloader {
    #[must_use]
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .user_agent(concat!("BedrockDroid/", env!("CARGO_PKG_VERSION")))
            .build();
        Self { agent }
    }

    pub fn get_text(&self, url: &str) -> Result<String, ProvisionError> {
        let response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| transport_error(url, &error))?;
        let mut reader = response.into_reader().take(MAX_TEXT_BYTES + 1);
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|error| ProvisionError::Download {
                url: url.to_owned(),
                details: error.to_string(),
            })?;
        if bytes.len() as u64 > MAX_TEXT_BYTES {
            return Err(ProvisionError::Download {
                url: url.to_owned(),
                details: format!("response exceeded the {MAX_TEXT_BYTES}-byte text limit"),
            });
        }
        String::from_utf8(bytes).map_err(|error| ProvisionError::Download {
            url: url.to_owned(),
            details: format!("response was not UTF-8: {error}"),
        })
    }

    pub fn download(&self, artifact: &Artifact, destination: &Path) -> Result<(), ProvisionError> {
        const ATTEMPTS: u32 = 3;
        let mut last_error = None;
        for attempt in 1..=ATTEMPTS {
            match self.download_once(artifact, destination) {
                Ok(()) => return Ok(()),
                Err(error) if attempt < ATTEMPTS && is_retryable(&error) => {
                    tracing::warn!(
                        label = %artifact.label,
                        attempt,
                        error = %error,
                        "download attempt failed; retrying"
                    );
                    std::thread::sleep(Duration::from_secs(u64::from(attempt)));
                    last_error = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| ProvisionError::Download {
            url: artifact.url.clone(),
            details: "download failed without a reported error".to_owned(),
        }))
    }

    #[allow(clippy::too_many_lines)]
    fn download_once(&self, artifact: &Artifact, destination: &Path) -> Result<(), ProvisionError> {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
        }
        let want_sha1 = !artifact.sha1.is_empty();
        let want_sha256 = !artifact.sha256.is_empty();
        if reuse_existing(artifact, destination, want_sha1, want_sha256)? {
            tracing::debug!(
                label = %artifact.label,
                path = %destination.display(),
                "reusing local artifact"
            );
            return Ok(());
        }

        let temporary = destination.with_extension("part");

        let mut hasher = Sha1::new();
        let mut sha256_hasher = Sha256::new();
        let mut total = 0u64;
        if temporary.is_file() {
            total = hash_existing(
                &temporary,
                &mut hasher,
                &mut sha256_hasher,
                want_sha1,
                want_sha256,
            )?;
            if artifact.size > 0 && total > artifact.size {
                let _ = std::fs::remove_file(&temporary);
                total = 0;
                hasher = Sha1::new();
                sha256_hasher = Sha256::new();
            }
        }

        if artifact.size > 0 && total == artifact.size {
            return verify_and_commit(
                artifact,
                &temporary,
                destination,
                hasher,
                sha256_hasher,
                total,
            );
        }

        tracing::info!(
            label = %artifact.label,
            url = %artifact.url,
            resume_from = total,
            "downloading verified artifact"
        );

        let mut request = self.agent.get(&artifact.url);
        if total > 0 {
            request = request.set("Range", &format!("bytes={total}-"));
        }
        let response = request
            .call()
            .map_err(|error| transport_error(&artifact.url, &error))?;
        let partial = total > 0 && response.status() == 206;
        if total > 0 && !partial {
            tracing::warn!(
                label = %artifact.label,
                "server did not honor the range request; restarting the download"
            );
            total = 0;
            hasher = Sha1::new();
            sha256_hasher = Sha256::new();
        }
        let mut reader = response.into_reader();
        let mut file = if total > 0 {
            std::fs::OpenOptions::new().append(true).open(&temporary)
        } else {
            std::fs::File::create(&temporary)
        }
        .map_err(|source| ProvisionError::io(&temporary, source))?;

        let mut last_report = Instant::now();
        let mut buffer = vec![0u8; 128 * 1024];

        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| ProvisionError::Download {
                    url: artifact.url.clone(),
                    details: error.to_string(),
                })?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|source| ProvisionError::io(&temporary, source))?;
            // Only compute the digests the source actually publishes. Android
            // artifacts have SHA-1, GitHub assets have SHA-256; hashing both
            // wastes seconds of CPU on multi-GB images.
            if want_sha1 {
                hasher.update(&buffer[..read]);
            }
            if want_sha256 {
                sha256_hasher.update(&buffer[..read]);
            }
            total += read as u64;
            if artifact.size > 0 && last_report.elapsed() >= Duration::from_secs(2) {
                let percent = total.saturating_mul(100) / artifact.size;
                tracing::info!(
                    label = %artifact.label,
                    bytes = total,
                    total = artifact.size,
                    percent,
                    "download progress"
                );
                last_report = Instant::now();
            }
        }

        file.sync_all()
            .map_err(|source| ProvisionError::io(&temporary, source))?;
        drop(file);

        verify_and_commit(
            artifact,
            &temporary,
            destination,
            hasher,
            sha256_hasher,
            total,
        )
    }
}

fn hash_existing(
    path: &Path,
    sha1: &mut Sha1,
    sha256: &mut Sha256,
    want_sha1: bool,
    want_sha256: bool,
) -> Result<u64, ProvisionError> {
    let mut file = std::fs::File::open(path).map_err(|source| ProvisionError::io(path, source))?;
    let mut buffer = vec![0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|source| ProvisionError::io(path, source))?;
        if read == 0 {
            break;
        }
        if want_sha1 {
            sha1.update(&buffer[..read]);
        }
        if want_sha256 {
            sha256.update(&buffer[..read]);
        }
        total += read as u64;
    }
    Ok(total)
}

/// Decide whether an already-committed copy can be reused.
///
/// Hashless metadata (repository/catalog XML) is refetched on every plan or
/// catalog call otherwise. A short TTL keeps it reasonably fresh. Artifacts
/// with published checksums are reused only when size and digest both match.
fn reuse_existing(
    artifact: &Artifact,
    destination: &Path,
    want_sha1: bool,
    want_sha256: bool,
) -> Result<bool, ProvisionError> {
    let Ok(metadata) = std::fs::metadata(destination) else {
        return Ok(false);
    };
    if !metadata.is_file() || metadata.len() == 0 {
        return Ok(false);
    }
    if !want_sha1 && !want_sha256 {
        return Ok(metadata
            .modified()
            .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age < METADATA_CACHE_TTL)));
    }
    if artifact.size > 0 && metadata.len() != artifact.size {
        return Ok(false);
    }
    let mut sha1_hasher = Sha1::new();
    let mut sha256_hasher = Sha256::new();
    let _ = hash_existing(
        destination,
        &mut sha1_hasher,
        &mut sha256_hasher,
        want_sha1,
        want_sha256,
    )?;
    Ok(
        (!want_sha1 || to_hex(&sha1_hasher.finalize()) == artifact.sha1)
            && (!want_sha256 || to_hex(&sha256_hasher.finalize()) == artifact.sha256),
    )
}

fn verify_and_commit(
    artifact: &Artifact,
    temporary: &Path,
    destination: &Path,
    hasher: Sha1,
    sha256_hasher: Sha256,
    total: u64,
) -> Result<(), ProvisionError> {
    let want_sha1 = !artifact.sha1.is_empty();
    let want_sha256 = !artifact.sha256.is_empty();
    if artifact.size > 0 && total != artifact.size {
        return Err(ProvisionError::SizeMismatch {
            url: artifact.url.clone(),
            expected: artifact.size,
            actual: total,
        });
    }

    let actual = if want_sha1 {
        to_hex(&hasher.finalize())
    } else {
        String::new()
    };
    if want_sha1 && actual != artifact.sha1 {
        let _ = std::fs::remove_file(temporary);
        return Err(ProvisionError::HashMismatch {
            url: artifact.url.clone(),
            expected: artifact.sha1.clone(),
            actual,
        });
    }

    let actual_sha256 = if want_sha256 {
        to_hex(&sha256_hasher.finalize())
    } else {
        String::new()
    };
    if want_sha256 && actual_sha256 != artifact.sha256 {
        let _ = std::fs::remove_file(temporary);
        return Err(ProvisionError::Sha256Mismatch {
            url: artifact.url.clone(),
            expected: artifact.sha256.clone(),
            actual: actual_sha256,
        });
    }

    std::fs::rename(temporary, destination)
        .map_err(|source| ProvisionError::io(destination, source))?;
    tracing::info!(
        label = %artifact.label,
        bytes = total,
        sha1 = %if want_sha1 { actual.as_str() } else { "-" },
        sha256 = %if want_sha256 { actual_sha256.as_str() } else { "-" },
        path = %destination.display(),
        "artifact verified"
    );
    Ok(())
}

impl Default for Downloader {
    fn default() -> Self {
        Self::new()
    }
}

fn transport_error(url: &str, error: &ureq::Error) -> ProvisionError {
    ProvisionError::Download {
        url: url.to_owned(),
        details: error.to_string(),
    }
}

/// Retry transport and truncated-transfer failures, but not an HTTP rejection
/// such as a 404.
fn is_retryable(error: &ProvisionError) -> bool {
    match error {
        ProvisionError::Download { details, .. } => !details.contains("status code 4"),
        ProvisionError::SizeMismatch { .. } => true,
        _ => false,
    }
}

#[must_use]
pub fn to_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_known_sha1_vector() {
        let mut hasher = Sha1::new();
        hasher.update(b"abc");
        assert_eq!(
            to_hex(&hasher.finalize()),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn hashes_known_sha256_vector() {
        let mut hasher = Sha256::new();
        hasher.update(b"abc");
        assert_eq!(
            to_hex(&hasher.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn retries_transport_failures_but_not_http_rejections() {
        assert!(is_retryable(&ProvisionError::Download {
            url: "https://example.invalid".to_owned(),
            details: "Connect error: Network is unreachable".to_owned(),
        }));
        assert!(!is_retryable(&ProvisionError::Download {
            url: "https://example.invalid".to_owned(),
            details: "https://example.invalid: status code 404".to_owned(),
        }));
    }

    #[test]
    fn artifact_lowercases_checksums() {
        let artifact = Artifact::new("test", "https://example.invalid")
            .with_size(12)
            .with_sha1("A9993E364706816ABA3E25717850C26C9CD0D89D")
            .with_sha256("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
        assert_eq!(artifact.sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            artifact.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
