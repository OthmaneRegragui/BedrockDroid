use crate::QemuError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QemuVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub raw_line: String,
}

/// How a contained QEMU runtime is invoked.
///
/// A plain binary has `program == binary` and no prefix arguments. A bundled
/// musl runtime uses its loader as `program` and passes `--library-path ...`
/// plus the real QEMU binary as prefix arguments.
#[derive(Debug, Clone, Serialize)]
pub struct QemuInvocation {
    pub kind: String,
    pub program: PathBuf,
    pub binary: PathBuf,
    pub prefix_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub data_dir: Option<PathBuf>,
}

/// On-disk manifest written by the provisioning layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QemuRuntimeManifest {
    pub kind: String,
    pub program: PathBuf,
    pub binary: PathBuf,
    #[serde(default)]
    pub prefix_args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub installed_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QemuInstallation {
    pub path: PathBuf,
    pub invocation: QemuInvocation,
    pub version: QemuVersion,
    /// Guest architecture implied by the executable name, for example `x86_64`.
    pub target: String,
    pub accelerators: Vec<String>,
    pub display_backends: Vec<String>,
}

impl QemuInstallation {
    #[must_use]
    pub fn supports_accel(&self, accel: &str) -> bool {
        self.accelerators.iter().any(|item| item == accel)
    }

    #[must_use]
    pub fn supports_display(&self, display: &str) -> bool {
        self.display_backends.iter().any(|item| item == display)
    }
}

/// Locate QEMU only inside the project runtime directory.
///
/// PATH, `BEDROCKDROID_QEMU`, Android SDK locations, and system installations
/// are deliberately ignored. Use `bdctl runtime provision qemu` or
/// `bdctl runtime import` to place a runtime under the project home.
pub fn discover_in(runtime_dir: &Path) -> Result<QemuInstallation, QemuError> {
    let manifest_path = runtime_dir.join("qemu.json");
    if manifest_path.is_file() {
        return probe_manifest(&manifest_path, runtime_dir);
    }

    let executable = host_qemu_executable().ok_or_else(|| QemuError::NotFound {
        searched: format!(
            "no project QEMU mapping for host architecture `{}` in {}; run `bdctl runtime provision qemu`",
            std::env::consts::ARCH,
            runtime_dir.display()
        ),
    })?;
    let with_extension = if cfg!(windows) {
        format!("{executable}.exe")
    } else {
        executable.to_owned()
    };
    let path = runtime_dir.join("bin").join(&with_extension);
    if path.is_file() {
        return probe_path(&path);
    }

    Err(QemuError::NotFound {
        searched: format!(
            "{} and {}; run `bdctl runtime provision qemu`",
            manifest_path.display(),
            path.display()
        ),
    })
}

fn probe_manifest(manifest_path: &Path, runtime_dir: &Path) -> Result<QemuInstallation, QemuError> {
    let text = std::fs::read_to_string(manifest_path).map_err(|error| QemuError::Manifest {
        path: manifest_path.to_path_buf(),
        details: error.to_string(),
    })?;
    let manifest: QemuRuntimeManifest =
        serde_json::from_str(&text).map_err(|error| QemuError::Manifest {
            path: manifest_path.to_path_buf(),
            details: error.to_string(),
        })?;
    let home = runtime_dir.parent().ok_or_else(|| QemuError::Manifest {
        path: manifest_path.to_path_buf(),
        details: "runtime directory has no project home parent".to_owned(),
    })?;
    ensure_manifest_path(&manifest.program, home)?;
    ensure_manifest_path(&manifest.binary, home)?;
    if let Some(data_dir) = &manifest.data_dir {
        ensure_manifest_path(data_dir, home)?;
    }

    let invocation = QemuInvocation {
        kind: manifest.kind,
        program: manifest.program,
        binary: manifest.binary,
        prefix_args: manifest.prefix_args,
        env: manifest.env,
        data_dir: manifest.data_dir,
    };
    probe_invocation(invocation)
}

fn ensure_manifest_path(path: &Path, home: &Path) -> Result<(), QemuError> {
    if !path.is_absolute() {
        return Err(QemuError::UnsafeManifestPath {
            path: path.to_path_buf(),
            home: home.to_path_buf(),
        });
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| QemuError::Manifest {
        path: path.to_path_buf(),
        details: error.to_string(),
    })?;
    let canonical_home = std::fs::canonicalize(home).map_err(|error| QemuError::Manifest {
        path: home.to_path_buf(),
        details: error.to_string(),
    })?;
    if !canonical.starts_with(&canonical_home) {
        return Err(QemuError::UnsafeManifestPath {
            path: path.to_path_buf(),
            home: home.to_path_buf(),
        });
    }
    Ok(())
}

fn host_qemu_executable() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("qemu-system-x86_64"),
        "aarch64" => Some("qemu-system-aarch64"),
        "x86" => Some("qemu-system-i386"),
        "arm" => Some("qemu-system-arm"),
        _ => None,
    }
}

/// Probe a specific QEMU executable without running any guest.
pub fn probe_path(path: &Path) -> Result<QemuInstallation, QemuError> {
    if !path.is_file() {
        return Err(QemuError::Probe {
            path: path.to_path_buf(),
            details: "path does not exist or is not a regular file".to_owned(),
        });
    }

    let invocation = QemuInvocation {
        kind: "binary".to_owned(),
        program: path.to_path_buf(),
        binary: path.to_path_buf(),
        prefix_args: Vec::new(),
        env: BTreeMap::new(),
        data_dir: discover_data_dir(path),
    };
    probe_invocation(invocation)
}

/// Probe an already-resolved invocation, used by the provisioning layer.
pub fn probe_invocation(invocation: QemuInvocation) -> Result<QemuInstallation, QemuError> {
    let path = invocation.binary.clone();
    let version_output = run_probe(&invocation, &["--version"])?;
    let version = parse_qemu_version(&version_output).map_err(|details| QemuError::Probe {
        path: path.clone(),
        details,
    })?;

    let accel_output = run_probe(&invocation, &["-accel", "help"])?;
    let accelerators = parse_backend_list(&accel_output, "accelerator");

    let display_output = run_probe(&invocation, &["-display", "help"])?;
    let display_backends = parse_backend_list(&display_output, "display backend");

    let target = target_from_path(&invocation.binary);

    Ok(QemuInstallation {
        path,
        invocation,
        version,
        target,
        accelerators,
        display_backends,
    })
}

fn discover_data_dir(binary: &Path) -> Option<PathBuf> {
    let parent = binary.parent()?;
    let candidates = [
        parent.join("share").join("qemu"),
        parent.join("..").join("share").join("qemu"),
    ];
    candidates.into_iter().find(|candidate| candidate.is_dir())
}

fn run_probe(invocation: &QemuInvocation, args: &[&str]) -> Result<String, QemuError> {
    let output = Command::new(&invocation.program)
        .args(&invocation.prefix_args)
        .args(args)
        .envs(&invocation.env)
        .output()
        .map_err(|err| QemuError::Probe {
            path: invocation.binary.clone(),
            details: format!("could not run {}: {err}", args.join(" ")),
        })?;

    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    combined.push_str(&String::from_utf8_lossy(&output.stderr));

    if !output.status.success() {
        return Err(QemuError::Probe {
            path: invocation.binary.clone(),
            details: format!(
                "`{}` exited with {}: {}",
                args.join(" "),
                output.status,
                combined.trim()
            ),
        });
    }
    Ok(combined)
}

fn target_from_path(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(OsString::from)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    stem.strip_prefix("qemu-system-")
        .unwrap_or(&stem)
        .to_owned()
}

/// Parses the first `QEMU emulator version X.Y.Z` line.
pub fn parse_qemu_version(output: &str) -> Result<QemuVersion, String> {
    let raw_line = output
        .lines()
        .find(|line| line.contains("version "))
        .ok_or_else(|| format!("no QEMU version line in output: {}", output.trim()))?
        .trim()
        .to_owned();
    let after_marker = raw_line
        .split_once("version ")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("malformed QEMU version line: {raw_line}"))?;
    let token = after_marker
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("missing QEMU version token: {raw_line}"))?;
    let core = token.split('-').next().unwrap_or(token);

    let mut parts = core.split('.');
    let major = parse_number(parts.next(), &raw_line)?;
    let minor = parse_number(parts.next(), &raw_line)?;
    let patch = parts
        .next()
        .map_or(Ok(0), |value| parse_number(Some(value), &raw_line))?;

    Ok(QemuVersion {
        major,
        minor,
        patch,
        raw_line,
    })
}

fn parse_number(value: Option<&str>, raw_line: &str) -> Result<u32, String> {
    value
        .and_then(|number| number.parse::<u32>().ok())
        .ok_or_else(|| format!("could not parse version number in: {raw_line}"))
}

/// Parses QEMU's `-accel help` and `-display help` list output.
fn parse_backend_list(output: &str, header_needle: &str) -> Vec<String> {
    let mut in_list = false;
    let mut items = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if !in_list {
            if trimmed.to_ascii_lowercase().contains(header_needle) && trimmed.ends_with(':') {
                in_list = true;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.contains(' ') {
            break;
        }
        items.push(trimmed.to_owned());
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fedora_version_line() {
        let version = parse_qemu_version(
            "QEMU emulator version 10.2.2 (qemu-10.2.2-1.fc44)\nCopyright (c) 2003-2025",
        )
        .expect("version");
        assert_eq!(version.major, 10);
        assert_eq!(version.minor, 2);
        assert_eq!(version.patch, 2);
    }

    #[test]
    fn parses_short_and_rc_versions() {
        let short = parse_qemu_version("QEMU emulator version 8.2").expect("short");
        assert_eq!((short.major, short.minor, short.patch), (8, 2, 0));

        let rc = parse_qemu_version("QEMU emulator version 9.0.0-rc1").expect("rc");
        assert_eq!((rc.major, rc.minor, rc.patch), (9, 0, 0));
    }

    #[test]
    fn rejects_garbage_version_output() {
        assert!(parse_qemu_version("not qemu").is_err());
        assert!(parse_qemu_version("QEMU emulator version x.y.z").is_err());
    }

    #[test]
    fn parses_accelerator_help() {
        let output = "Accelerators supported in QEMU binary:\ntcg\nxen\nkvm\n";
        assert_eq!(
            parse_backend_list(output, "accelerator"),
            ["tcg", "xen", "kvm"]
        );
    }

    #[test]
    fn parses_display_help() {
        let output = "Available display backend types:\nnone\ngtk\nsdl\n\nSome display backends support suboptions";
        assert_eq!(
            parse_backend_list(output, "display backend"),
            ["none", "gtk", "sdl"]
        );
    }

    #[test]
    fn derives_target_from_executable_name() {
        assert_eq!(
            target_from_path(Path::new("/usr/bin/qemu-system-x86_64")),
            "x86_64"
        );
        assert_eq!(
            target_from_path(Path::new("C:/qemu/qemu-system-aarch64.exe")),
            "aarch64"
        );
    }
}
