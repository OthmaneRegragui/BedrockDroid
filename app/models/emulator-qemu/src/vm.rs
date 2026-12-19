use crate::qmp::{QmpClient, QmpEndpoint};
use crate::{QemuError, QemuInstallation};
use emulator_api::{Accel, DisplayMode, SpecError, VmSpec, VmState};
use serde::Serialize;
use serde_json::json;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::time::timeout;

const QMP_START_TIMEOUT: Duration = Duration::from_secs(15);
const QMP_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const QUIT_GRACE_TIMEOUT: Duration = Duration::from_secs(10);
static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize)]
pub struct RunPaths {
    pub run_dir: PathBuf,
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
    pub qmp_endpoint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub vm: String,
    pub qemu_pid: u32,
    pub status: VmState,
    pub graceful: bool,
    pub exit_code: Option<i32>,
    pub exit_success: bool,
    pub uptime_ms: u64,
    pub command: Vec<String>,
    pub logs: RunPaths,
}

pub struct QemuVm {
    child: Option<Child>,
    qmp: Option<QmpClient>,
    spec: VmSpec,
    endpoint: QmpEndpoint,
    paths: RunPaths,
    command: Vec<OsString>,
    qemu_pid: u32,
    started: Instant,
    last_status: VmState,
}

impl QemuVm {
    /// Start QEMU, wait for QMP, and verify that the VM is running.
    ///
    /// This does not prove the guest booted. Callers must use ADB and guest
    /// state checks before claiming Android is usable.
    pub async fn start(
        qemu: &QemuInstallation,
        spec: VmSpec,
        run_root: &Path,
    ) -> Result<Self, QemuError> {
        spec.validate()?;
        let run_dir = run_directory(run_root, &spec)?;
        make_private_dir(&run_dir)?;
        let endpoint_arg = make_endpoint(&run_dir)?;
        let paths = RunPaths {
            stdout_log: run_dir.join("qemu.stdout.log"),
            stderr_log: run_dir.join("qemu.stderr.log"),
            qmp_endpoint: endpoint_arg.describe(),
            run_dir,
        };
        let args = build_qemu_args(qemu, &spec, &endpoint_arg)?;
        let stdout = create_private_file(&paths.stdout_log)?;
        let stderr = create_private_file(&paths.stderr_log)?;

        let mut command = Command::new(&qemu.invocation.program);
        command
            .args(&qemu.invocation.prefix_args)
            .args(&args)
            .envs(&qemu.invocation.env)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true);
        scrub_android_environment(&mut command);

        tracing::info!(
            qemu = %qemu.path.display(),
            runtime = %qemu.invocation.kind,
            vm = %spec.name,
            accelerators = ?qemu.accelerators,
            logs = %paths.run_dir.display(),
            "starting QEMU smoke VM"
        );

        let mut child = command.spawn().map_err(|err| QemuError::Probe {
            path: qemu.path.clone(),
            details: format!("could not start QEMU: {err}"),
        })?;
        let qemu_pid = child.id().unwrap_or_default();

        let qmp = match wait_for_qmp(&mut child, &endpoint_arg, &paths.stderr_log).await {
            Ok(client) => client,
            Err(err) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                endpoint_arg.cleanup();
                return Err(err);
            }
        };

        let mut vm = Self {
            child: Some(child),
            qmp: Some(qmp),
            spec,
            endpoint: endpoint_arg,
            paths,
            command: args,
            qemu_pid,
            started: Instant::now(),
            last_status: VmState::Running,
        };
        let status = vm.status().await?;
        if status != VmState::Running {
            return Err(QemuError::UnexpectedState {
                status: format!("{status:?}"),
            });
        }
        Ok(vm)
    }

    pub async fn status(&mut self) -> Result<VmState, QemuError> {
        let client = self.qmp.as_mut().ok_or_else(|| QemuError::Probe {
            path: self.spec.disk_image.clone(),
            details: "QMP is no longer connected".to_owned(),
        })?;
        let raw = client.query_status(QMP_COMMAND_TIMEOUT).await?;
        let status = VmState::from_qmp(&raw);
        self.last_status = status;
        Ok(status)
    }

    #[must_use]
    pub fn paths(&self) -> &RunPaths {
        &self.paths
    }

    #[must_use]
    pub fn spec(&self) -> &VmSpec {
        &self.spec
    }

    /// Request a graceful QMP quit, then wait for QEMU to exit.
    pub async fn stop(mut self) -> Result<RunSummary, QemuError> {
        let mut graceful = false;
        if let Some(client) = self.qmp.as_mut() {
            graceful = client.quit(Duration::from_secs(2)).await.is_ok();
        }

        let mut exit_code = None;
        let mut exit_success = false;
        if let Some(mut child) = self.child.take() {
            match timeout(QUIT_GRACE_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) => {
                    exit_code = status.code();
                    exit_success = status.success();
                }
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "failed waiting for QEMU to exit");
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                }
                Err(_) => {
                    graceful = false;
                    tracing::warn!("QEMU did not exit after QMP quit; killing it");
                    let _ = child.start_kill();
                    if let Ok(Ok(status)) = timeout(Duration::from_secs(5), child.wait()).await {
                        exit_code = status.code();
                        exit_success = status.success();
                    }
                }
            }
        }
        self.endpoint.cleanup();

        Ok(RunSummary {
            vm: self.spec.name.clone(),
            qemu_pid: self.qemu_pid,
            status: self.last_status,
            graceful,
            exit_code,
            exit_success,
            uptime_ms: duration_millis(self.started.elapsed()),
            command: self
                .command
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
            logs: self.paths.clone(),
        })
    }
}

impl Drop for QemuVm {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
        self.endpoint.cleanup();
    }
}

// Windows allocates a loopback TCP port, which can fail; Unix socket creation
// cannot fail until QEMU starts, so the Result stays for a shared signature.
#[allow(clippy::unnecessary_wraps)]
fn make_endpoint(run_dir: &Path) -> Result<QmpEndpoint, QemuError> {
    #[cfg(unix)]
    {
        Ok(QmpEndpoint::Unix(run_dir.join("qmp.sock")))
    }
    #[cfg(not(unix))]
    {
        let _ = run_dir;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        drop(listener);
        Ok(QmpEndpoint::Tcp(address))
    }
}

fn run_directory(run_root: &Path, spec: &VmSpec) -> Result<PathBuf, QemuError> {
    std::fs::create_dir_all(run_root)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let counter = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = run_root.join(format!(
        "{}-{stamp}-{}-{counter}",
        spec.name,
        std::process::id()
    ));
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// QEMU does not consume Android SDK variables, but clearing them makes the
/// isolation boundary explicit and prevents future wrappers from inheriting
/// an Android Studio environment.
fn scrub_android_environment(command: &mut Command) {
    for name in [
        "ANDROID_HOME",
        "ANDROID_SDK_ROOT",
        "ANDROID_USER_HOME",
        "ANDROID_PREFS_ROOT",
        "ANDROID_AVD_HOME",
        "ANDROID_EMULATOR_HOME",
        "ANDROID_SDK_HOME",
    ] {
        command.env_remove(name);
    }
}

#[cfg(unix)]
fn make_private_dir(path: &Path) -> Result<(), QemuError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn make_private_dir(_path: &Path) -> Result<(), QemuError> {
    Ok(())
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> Result<std::fs::File, QemuError> {
    use std::os::unix::fs::PermissionsExt;
    let file = std::fs::File::create(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> Result<std::fs::File, QemuError> {
    Ok(std::fs::File::create(path)?)
}

pub fn build_qemu_args(
    qemu: &QemuInstallation,
    spec: &VmSpec,
    endpoint: &QmpEndpoint,
) -> Result<Vec<OsString>, QemuError> {
    let accel = spec
        .accel
        .qemu_name()
        .ok_or(QemuError::Spec(SpecError::UnresolvedAccel))?;
    if !qemu.supports_accel(accel) {
        return Err(QemuError::UnsupportedAccel {
            requested: accel.to_owned(),
            available: qemu.accelerators.clone(),
        });
    }
    let display = spec.display.qemu_arg();
    if spec.display != DisplayMode::Headless && !qemu.supports_display(display) {
        return Err(QemuError::UnsupportedDisplay {
            requested: display.to_owned(),
            available: qemu.display_backends.clone(),
        });
    }

    let machine = machine_for_target(&qemu.target)?;
    let disk = spec
        .disk_image
        .to_str()
        .ok_or_else(|| QemuError::NonUtf8Path(spec.disk_image.clone()))?;

    let file_node = json!({
        "driver": "file",
        "filename": disk,
        "node-name": "bd-file",
    });
    let format_node = json!({
        "driver": spec.disk_format.qemu_driver(),
        "file": "bd-file",
        "node-name": "bd-disk",
    });

    let mut args: Vec<OsString> = Vec::with_capacity(32);
    if let Some(data_dir) = &qemu.invocation.data_dir {
        args.push("-L".into());
        args.push(data_dir.clone().into_os_string());
    }
    args.push("-no-user-config".into());
    args.push("-name".into());
    args.push(spec.name.clone().into());
    args.push("-machine".into());
    args.push(machine.into());
    args.push("-accel".into());
    args.push(accel.into());
    args.push("-cpu".into());
    args.push(if spec.accel == Accel::Kvm {
        "host".into()
    } else {
        "max".into()
    });
    args.push("-smp".into());
    args.push(spec.vcpus.to_string().into());
    args.push("-m".into());
    args.push(spec.memory_mib.to_string().into());
    args.push("-blockdev".into());
    args.push(serde_json::to_string(&file_node)?.into());
    args.push("-blockdev".into());
    args.push(serde_json::to_string(&format_node)?.into());
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=bd-disk".into());
    args.push("-display".into());
    args.push(display.into());
    args.push("-monitor".into());
    args.push("none".into());
    args.push("-qmp".into());
    args.push(endpoint.qemu_spec()?.into());
    Ok(args)
}

fn machine_for_target(target: &str) -> Result<&'static str, QemuError> {
    if target.contains("x86_64") || target.contains("i386") || target.contains("i686") {
        Ok("q35")
    } else if target.contains("aarch64") || target == "arm" {
        Ok("virt")
    } else {
        Err(QemuError::UnsupportedTarget {
            target: target.to_owned(),
        })
    }
}

async fn wait_for_qmp(
    child: &mut Child,
    endpoint: &QmpEndpoint,
    stderr_log: &Path,
) -> Result<QmpClient, QemuError> {
    let deadline = Instant::now() + QMP_START_TIMEOUT;

    loop {
        if let Some(status) = child.try_wait()? {
            return Err(QemuError::EarlyExit {
                status: status.to_string(),
                stderr_log: stderr_log.to_path_buf(),
                details: prefixed_log_tail(stderr_log),
            });
        }

        let last_error = match QmpClient::connect(endpoint, Duration::from_millis(250)).await {
            Ok(client) => return Ok(client),
            Err(err) => err.to_string(),
        };

        if Instant::now() >= deadline {
            return Err(QemuError::QmpUnavailable {
                endpoint: endpoint.describe(),
                timeout_secs: QMP_START_TIMEOUT.as_secs(),
                last_error,
                stderr_log: stderr_log.to_path_buf(),
            });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn prefixed_log_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map_or(0, |metadata| metadata.len());
    if length > 0 {
        let _ = file.seek(SeekFrom::Start(length.saturating_sub(4096)));
    }
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("; stderr tail: {trimmed}")
    }
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QemuVersion;
    use emulator_api::DiskFormat;

    fn installation() -> QemuInstallation {
        let binary = PathBuf::from("/usr/bin/qemu-system-x86_64");
        QemuInstallation {
            path: binary.clone(),
            invocation: crate::QemuInvocation {
                kind: "binary".to_owned(),
                program: binary.clone(),
                binary,
                prefix_args: Vec::new(),
                env: std::collections::BTreeMap::new(),
                data_dir: Some(PathBuf::from("/usr/share/qemu")),
            },
            version: QemuVersion {
                major: 10,
                minor: 2,
                patch: 2,
                raw_line: "QEMU emulator version 10.2.2".to_owned(),
            },
            target: "x86_64".to_owned(),
            accelerators: vec!["tcg".to_owned(), "kvm".to_owned()],
            display_backends: vec!["none".to_owned(), "gtk".to_owned()],
        }
    }

    fn temp_disk() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "bedrockdroid-args-{}-{}.raw",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::write(&path, b"disk").expect("temp disk");
        path
    }

    fn spec(path: PathBuf) -> VmSpec {
        VmSpec {
            name: "smoke-test".to_owned(),
            disk_image: path,
            disk_format: DiskFormat::Raw,
            memory_mib: 512,
            vcpus: 2,
            accel: Accel::Tcg,
            display: DisplayMode::Headless,
        }
    }

    fn endpoint() -> QmpEndpoint {
        #[cfg(unix)]
        {
            QmpEndpoint::Unix(PathBuf::from("/tmp/bedrockdroid-test-qmp.sock"))
        }
        #[cfg(not(unix))]
        {
            QmpEndpoint::Tcp("127.0.0.1:12345".parse().expect("address"))
        }
    }

    #[test]
    fn builds_args_without_a_shell() {
        let disk = temp_disk();
        let args =
            build_qemu_args(&installation(), &spec(disk.clone()), &endpoint()).expect("build args");
        let text: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(text.iter().any(|arg| arg == "-accel"));
        assert!(text.iter().any(|arg| arg == "tcg"));
        assert!(text.iter().any(|arg| arg == "512"));
        assert!(text.iter().any(|arg| arg == "none"));
        assert!(text.iter().any(|arg| arg == "-no-user-config"));
        assert!(text.iter().any(|arg| arg == "/usr/share/qemu"));
        assert!(text.iter().any(|arg| arg.starts_with("-qmp")));
        let expected_disk = disk.to_string_lossy().into_owned();
        assert!(text.iter().any(|arg| {
            serde_json::from_str::<serde_json::Value>(arg)
                .ok()
                .and_then(|value| {
                    value
                        .get("filename")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .as_deref()
                == Some(expected_disk.as_str())
        }));
        assert!(!text.iter().any(|arg| arg.contains("sh -c")));
        let _ = std::fs::remove_file(disk);
    }

    #[test]
    fn rejects_unsupported_accelerator() {
        let disk = temp_disk();
        let mut spec = spec(disk.clone());
        spec.accel = Accel::Whpx;
        let error = build_qemu_args(&installation(), &spec, &endpoint()).expect_err("must fail");
        assert!(matches!(error, QemuError::UnsupportedAccel { .. }));
        let _ = std::fs::remove_file(disk);
    }

    #[test]
    fn rejects_unsupported_display() {
        let disk = temp_disk();
        let mut spec = spec(disk.clone());
        spec.display = DisplayMode::Sdl;
        let error = build_qemu_args(&installation(), &spec, &endpoint()).expect_err("must fail");
        assert!(matches!(error, QemuError::UnsupportedDisplay { .. }));
        let _ = std::fs::remove_file(disk);
    }

    #[test]
    fn rejects_auto_accel() {
        let disk = temp_disk();
        let mut spec = spec(disk.clone());
        spec.accel = Accel::Auto;
        let error = build_qemu_args(&installation(), &spec, &endpoint()).expect_err("must fail");
        assert!(matches!(error, QemuError::Spec(SpecError::UnresolvedAccel)));
        let _ = std::fs::remove_file(disk);
    }
}
