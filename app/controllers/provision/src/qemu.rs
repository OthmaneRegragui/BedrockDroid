use crate::apkindex;
use crate::archive;
use crate::download::{Artifact, Downloader};
use crate::{ProvisionError, now_unix_secs, remove_tree_checked, write_json_atomic};
use bd_home::Home;
use emulator_qemu::{QemuInvocation, QemuRuntimeManifest};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ALPINE_BASE: &str = "https://dl-cdn.alpinelinux.org/alpine/latest-stable";
const ALPINE_KEYS: &str = "https://alpinelinux.org/keys";
const QEMU_PACKAGE: &str = "qemu-system-x86_64";
const QEMU_ARCH: &str = "x86_64";
const BOOTSTRAP_PACKAGE: &str = "apk-tools-static";

#[derive(Debug, Clone, Serialize)]
pub struct QemuProvisionReport {
    pub manifest: PathBuf,
    pub kind: String,
    pub program: PathBuf,
    pub binary: PathBuf,
    pub data_dir: Option<PathBuf>,
    pub version: String,
    pub source: String,
}

/// Install a contained x86_64 QEMU runtime from Alpine's signed packages.
///
/// The runtime is a musl root under `runtime/qemu-root`. It is invoked through
/// its bundled loader, so it does not use or replace the host QEMU.
pub fn provision_qemu(home: &Home, force: bool) -> Result<QemuProvisionReport, ProvisionError> {
    if !cfg!(target_os = "linux") || std::env::consts::ARCH != "x86_64" {
        return Err(ProvisionError::Unsupported(format!(
            "automatic contained QEMU provisioning is currently implemented for Linux x86_64 only (host: {} {}); use `bdctl runtime import` with a portable QEMU build",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
    }

    home.ensure_layout()?;
    let root = home.runtime_dir().join("qemu-root");
    let manifest_path = home.runtime_dir().join("qemu.json");
    if root.exists() {
        if !force {
            return Err(ProvisionError::Exists { path: root });
        }
        remove_tree_checked(home, &root)?;
    }
    let _ = std::fs::remove_file(&manifest_path);

    let result = install_alpine_qemu(home, &root, &manifest_path);
    if result.is_err() {
        let _ = remove_tree_checked(home, &root);
        let _ = std::fs::remove_file(&manifest_path);
    }
    result
}

#[allow(clippy::too_many_lines)]
fn install_alpine_qemu(
    home: &Home,
    root: &Path,
    manifest_path: &Path,
) -> Result<QemuProvisionReport, ProvisionError> {
    let downloader = Downloader::new();
    let index_url = format!("{ALPINE_BASE}/main/{QEMU_ARCH}/APKINDEX.tar.gz");
    let index_path = home.downloads_dir().join("alpine-main-APKINDEX.tar.gz");
    let index_artifact = Artifact::new("Alpine main APKINDEX", index_url.clone());
    downloader.download(&index_artifact, &index_path)?;

    let index_bytes =
        std::fs::read(&index_path).map_err(|source| ProvisionError::io(&index_path, source))?;
    let index = apkindex::parse_tar_gz(&index_bytes)?;
    let bootstrap = index.package(BOOTSTRAP_PACKAGE).ok_or_else(|| {
        ProvisionError::Metadata(format!(
            "Alpine APKINDEX did not contain `{BOOTSTRAP_PACKAGE}`"
        ))
    })?;
    if index.signature_keys.is_empty() {
        return Err(ProvisionError::Metadata(
            "Alpine APKINDEX did not carry a signing-key name".to_owned(),
        ));
    }

    let keys_dir = home.runtime_dir().join("alpine-keys");
    std::fs::create_dir_all(&keys_dir).map_err(|source| ProvisionError::io(&keys_dir, source))?;
    for key in &index.signature_keys {
        let key_url = format!("{ALPINE_KEYS}/{key}");
        let key_path = keys_dir.join(key);
        downloader.download(&Artifact::new("Alpine signing key", key_url), &key_path)?;
    }

    let bootstrap_url = format!("{ALPINE_BASE}/main/{QEMU_ARCH}/{}", bootstrap.filename());
    let bootstrap_apk = home
        .runtime_dir()
        .join("bootstrap")
        .join(bootstrap.filename());
    downloader.download(
        &Artifact::new("Alpine apk-tools-static", bootstrap_url).with_size(bootstrap.size),
        &bootstrap_apk,
    )?;
    let apk_static = home.runtime_dir().join("bootstrap").join("apk.static");
    archive::extract_tar_gz_entry(&bootstrap_apk, "sbin/apk.static", &apk_static)?;

    std::fs::create_dir_all(root).map_err(|source| ProvisionError::io(root, source))?;
    let status = Command::new(&apk_static)
        .arg("--root")
        .arg(root)
        .arg("--initdb")
        .arg("--usermode")
        .arg("--arch")
        .arg(QEMU_ARCH)
        .arg("--keys-dir")
        .arg(&keys_dir)
        .arg("--repository")
        .arg(format!("{ALPINE_BASE}/main"))
        .arg("--repository")
        .arg(format!("{ALPINE_BASE}/community"))
        .arg("--no-cache")
        .arg("--no-scripts")
        .arg("--no-interactive")
        .arg("add")
        .arg(QEMU_PACKAGE)
        .status()
        .map_err(|source| ProvisionError::io(&apk_static, source))?;
    if !status.success() {
        return Err(ProvisionError::Metadata(format!(
            "Alpine package installation failed with {status}"
        )));
    }

    let loader = root.join("lib").join("ld-musl-x86_64.so.1");
    let binary = root.join("usr").join("bin").join("qemu-system-x86_64");
    let module_dir = root.join("usr").join("lib").join("qemu");
    let data_dir = root.join("usr").join("share").join("qemu");
    for path in [&loader, &binary] {
        if !path.is_file() {
            return Err(ProvisionError::Metadata(format!(
                "Alpine QEMU installation did not create {}",
                path.display()
            )));
        }
    }
    for path in [&module_dir, &data_dir] {
        if !path.is_dir() {
            return Err(ProvisionError::Metadata(format!(
                "Alpine QEMU installation did not create {}",
                path.display()
            )));
        }
    }

    let library_path = format!(
        "{}:{}",
        root.join("lib").display(),
        root.join("usr").join("lib").display()
    );
    let prefix_args = vec![
        "--library-path".to_owned(),
        library_path,
        binary.to_string_lossy().into_owned(),
    ];
    let env = BTreeMap::from([(
        "QEMU_MODULE_DIR".to_owned(),
        module_dir.to_string_lossy().into_owned(),
    )]);
    let invocation = QemuInvocation {
        kind: "alpine-musl".to_owned(),
        program: loader.clone(),
        binary: binary.clone(),
        prefix_args: prefix_args.clone(),
        env: env.clone(),
        data_dir: Some(data_dir.clone()),
    };
    let installation = emulator_qemu::probe_invocation(invocation)?;
    let version = format!(
        "{}.{}.{}",
        installation.version.major, installation.version.minor, installation.version.patch
    );
    let source = format!(
        "Alpine latest-stable {QEMU_ARCH} {QEMU_PACKAGE} ({}), integrity verified by apk",
        bootstrap.version
    );
    let manifest = QemuRuntimeManifest {
        kind: "alpine-musl".to_owned(),
        program: loader,
        binary,
        prefix_args,
        env,
        data_dir: Some(data_dir.clone()),
        version: Some(version.clone()),
        source: Some(source.clone()),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(manifest_path, &manifest)?;

    Ok(QemuProvisionReport {
        manifest: manifest_path.to_path_buf(),
        kind: manifest.kind,
        program: manifest.program,
        binary: manifest.binary,
        data_dir: manifest.data_dir,
        version,
        source,
    })
}

/// Import an existing local QEMU binary into the project runtime.
pub fn import_qemu(
    home: &Home,
    binary: &Path,
    data_dir: Option<&Path>,
    force: bool,
) -> Result<QemuProvisionReport, ProvisionError> {
    home.ensure_layout()?;
    let source_binary = home.ensure_not_android_path(binary)?;
    home.ensure_existing_file(&source_binary)?;

    let file_name = source_binary
        .file_name()
        .ok_or_else(|| ProvisionError::Metadata("QEMU path has no file name".to_owned()))?;
    let destination = home.runtime_bin().join(file_name);
    if destination.exists() && !force {
        return Err(ProvisionError::Exists { path: destination });
    }
    archive::copy_file_atomic(&source_binary, &destination)?;

    let source_data = match data_dir {
        Some(path) => {
            let checked = home.ensure_not_android_path(path)?;
            if !checked.is_dir() {
                return Err(ProvisionError::Metadata(format!(
                    "QEMU data path is not a directory: {}",
                    checked.display()
                )));
            }
            Some(checked)
        }
        None => discover_adjacent_data_dir(&source_binary),
    };

    let destination_data = home.runtime_share().join("qemu");
    if let Some(source_data) = &source_data {
        if destination_data.exists() {
            if !force {
                return Err(ProvisionError::Exists {
                    path: destination_data,
                });
            }
            remove_tree_checked(home, &destination_data)?;
        }
        archive::copy_dir_recursive(source_data, &destination_data)?;
    }

    let invocation = QemuInvocation {
        kind: "imported-binary".to_owned(),
        program: destination.clone(),
        binary: destination.clone(),
        prefix_args: Vec::new(),
        env: BTreeMap::new(),
        data_dir: source_data.as_ref().map(|_| destination_data.clone()),
    };
    let installation = emulator_qemu::probe_invocation(invocation)?;
    let version = format!(
        "{}.{}.{}",
        installation.version.major, installation.version.minor, installation.version.patch
    );
    let manifest_path = home.runtime_dir().join("qemu.json");
    let manifest = QemuRuntimeManifest {
        kind: "imported-binary".to_owned(),
        program: destination.clone(),
        binary: destination.clone(),
        prefix_args: Vec::new(),
        env: BTreeMap::new(),
        data_dir: source_data.as_ref().map(|_| destination_data.clone()),
        version: Some(version.clone()),
        source: Some(format!("imported from {}", source_binary.display())),
        installed_at_unix_secs: now_unix_secs(),
    };
    write_json_atomic(&manifest_path, &manifest)?;

    Ok(QemuProvisionReport {
        manifest: manifest_path,
        kind: manifest.kind,
        program: manifest.program,
        binary: manifest.binary,
        data_dir: manifest.data_dir,
        version,
        source: manifest.source.unwrap_or_default(),
    })
}

fn discover_adjacent_data_dir(binary: &Path) -> Option<PathBuf> {
    let parent = binary.parent()?;
    [
        parent.join("share").join("qemu"),
        parent.join("..").join("share").join("qemu"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use bd_home::AndroidEnvironment;

    fn temp_tree(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "bd-qemu-provision-{name}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp tree");
        path
    }

    #[cfg(unix)]
    #[test]
    fn imports_and_probes_a_local_binary() {
        use std::os::unix::fs::PermissionsExt;

        let tree = temp_tree("import");
        let home = Home::resolve(
            Some(&tree.join("project")),
            &tree,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        let script = tree.join("qemu-system-x86_64");
        std::fs::write(
            &script,
            "#!/bin/sh\ncase \"$1\" in\n  --version) echo 'QEMU emulator version 10.2.2' ;;\n  -accel) printf 'Accelerators supported in QEMU binary:\\ntcg\\nkvm\\n' ;;\n  -display) printf 'Available display backend types:\\nnone\\ngtk\\n' ;;\n  *) exit 1 ;;\nesac\n",
        )
        .expect("script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&script, permissions).expect("chmod");

        let report = import_qemu(&home, &script, None, false).expect("import");
        assert_eq!(report.version, "10.2.2");
        let installation = emulator_qemu::discover_in(&home.runtime_dir()).expect("discover");
        assert_eq!(installation.target, "x86_64");
        let _ = std::fs::remove_dir_all(tree);
    }
}
