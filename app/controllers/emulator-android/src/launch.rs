//! Emulator process launch, lifecycle, and isolated ADB access.

use crate::avd::{GpuMode, align_avd_panel_orientation};
use crate::environment::{EmulatorEnvironment, discover, ensure_sdk_platform_tools};
use crate::error::EmulatorError;
use crate::fs::{create_private_dir, create_private_file};
use crate::gaming::{FullscreenWatcher, set_fullscreen};
use crate::{MAX_PORT, MIN_PORT};
use android_adb::{Adb, AdbIsolation, AndroidDeviceInfo, mirror_adb_keys};
use bd_home::{Home, validate_name};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep};

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Find a project-local ADB client with private homes and server port.
pub fn isolated_adb(home: &Home) -> Result<Adb, EmulatorError> {
    let adb = Adb::discover_in(&home.runtime_dir())?;
    Ok(Adb::isolated(
        adb.path().to_path_buf(),
        AdbIsolation {
            home: home.android_home(),
            user_home: home.android_user_home(),
            tmp_dir: home.tmp_dir(),
            server_port: home.adb_server_port(),
        },
    ))
}

#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub avd: String,
    pub headless: bool,
    pub gpu: GpuMode,
    pub memory_mib: Option<u32>,
    pub cpus: Option<u8>,
    /// `0` selects a free even console port in 5554-5584.
    pub port: u16,
    pub boot_timeout: Duration,
    /// Put the emulator window in fullscreen after Android finishes booting.
    pub fullscreen: bool,
    /// Guest display vsync rate. Play sets this to the host monitor's refresh
    /// rate so SurfaceFlinger composes more often and keeps the stream fresher.
    /// `None` leaves the emulator's 60 Hz default in place.
    pub vsync_hz: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmulatorRunPaths {
    pub run_dir: PathBuf,
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmulatorExit {
    pub exit_code: Option<i32>,
    pub exit_success: bool,
    pub logs: EmulatorRunPaths,
}

pub struct RunningEmulator {
    child: Option<Child>,
    serial: String,
    port: u16,
    pid: u32,
    paths: EmulatorRunPaths,
    fullscreen: Option<FullscreenWatcher>,
}

impl RunningEmulator {
    #[must_use]
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// Put the emulator window in fullscreen and keep it there while it settles.
    ///
    /// Safe to call once after boot; repeated calls are no-ops while the
    /// fullscreen keeper is active.
    pub fn enter_fullscreen(&mut self) -> Result<bool, EmulatorError> {
        if self.fullscreen.is_some() {
            return Ok(true);
        }
        let applied = set_fullscreen(self.pid, true)?;
        if applied {
            self.fullscreen = Some(FullscreenWatcher::start(self.pid)?);
        }
        Ok(applied)
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[must_use]
    pub fn paths(&self) -> &EmulatorRunPaths {
        &self.paths
    }

    /// Wait through the transient `offline` state until Android reports
    /// `sys.boot_completed=1`. An emulator crash is reported immediately with
    /// the log path and tail.
    pub async fn wait_for_boot(
        &mut self,
        adb: &Adb,
        timeout: Duration,
    ) -> Result<AndroidDeviceInfo, EmulatorError> {
        let deadline = Instant::now() + timeout;
        // Once the serial is in `device` state, listing devices on every tick
        // is redundant: a targeted property read is enough until boot finishes.
        let mut device_ready = false;
        loop {
            if let Some(child) = self.child.as_mut()
                && let Some(status) = child
                    .try_wait()
                    .map_err(|source| EmulatorError::io(&self.paths.stderr_log, source))?
            {
                return Err(EmulatorError::EarlyExit {
                    status: status.to_string(),
                    log: self.paths.stderr_log.clone(),
                    details: log_tail(&self.paths),
                });
            }

            if !device_ready {
                match adb.devices().await {
                    Ok(devices) => {
                        if let Some(device) =
                            devices.iter().find(|device| device.serial == self.serial)
                        {
                            match device.state.as_str() {
                                "device" => {
                                    device_ready = true;
                                }
                                // The emulator reports `offline` from launch
                                // until adbd starts inside the guest. A cold
                                // first boot on a slow or virtualized host can
                                // stay offline for minutes, so only the overall
                                // boot deadline bounds this state; a stuck
                                // unauthorized/offline device still ends in a
                                // timeout error with the emulator log tail.
                                "offline" | "connecting" | "booting" | "unauthorized" => {}
                                state => {
                                    return Err(EmulatorError::DeviceNotReady {
                                        serial: self.serial.clone(),
                                        state: state.to_owned(),
                                        log: self.paths.stderr_log.clone(),
                                        details: log_tail(&self.paths),
                                    });
                                }
                            }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(%error, "ADB device query during emulator boot");
                    }
                }
            }

            if device_ready {
                match adb.boot_state(&self.serial).await {
                    Ok((true, _)) => {
                        if let Ok(info) = adb.info(&self.serial).await {
                            return Ok(info);
                        }
                        // Transient failure reading the full property set;
                        // the next tick will read boot state again.
                    }
                    Ok((false, _)) => {}
                    Err(error) => {
                        tracing::debug!(%error, serial = %self.serial, "property read during boot");
                        // The device may have gone away; rediscover it before
                        // issuing more serial-targeted commands.
                        device_ready = false;
                    }
                }
            }

            if Instant::now() >= deadline {
                return Err(EmulatorError::BootTimeout {
                    serial: self.serial.clone(),
                    timeout_secs: timeout.as_secs(),
                    log: self.paths.stderr_log.clone(),
                    details: log_tail(&self.paths),
                });
            }
            sleep(Duration::from_secs(1)).await;
        }
    }

    /// Block until the emulator window closes (or the process exits).
    pub async fn wait_for_exit(mut self) -> Result<EmulatorExit, EmulatorError> {
        let mut child = self.child.take().ok_or_else(|| {
            EmulatorError::Process("the emulator process was already reaped".to_owned())
        })?;
        let status = child
            .wait()
            .await
            .map_err(|source| EmulatorError::io(&self.paths.stderr_log, source))?;
        Ok(EmulatorExit {
            exit_code: status.code(),
            exit_success: status.success(),
            logs: self.paths.clone(),
        })
    }

    /// Wait until the emulator window closes or the process exits. A Ctrl-C
    /// asks the guest to shut down through ADB before the child is reaped.
    pub async fn wait_for_close(&mut self, adb: &Adb) -> Result<EmulatorExit, EmulatorError> {
        let mut child = self.child.take().ok_or_else(|| {
            EmulatorError::Process("the emulator process was already reaped".to_owned())
        })?;
        tokio::select! {
            status = child.wait() => {
                let status = status
                    .map_err(|source| EmulatorError::io(&self.paths.stderr_log, source))?;
                Ok(EmulatorExit {
                    exit_code: status.code(),
                    exit_success: status.success(),
                    logs: self.paths.clone(),
                })
            }
            _ = tokio::signal::ctrl_c() => {
                tracing::info!(serial = %self.serial, "shutting down the Android Emulator");
                let _ = adb.kill_emulator(&self.serial).await;
                match tokio::time::timeout(Duration::from_secs(20), child.wait()).await {
                    Ok(Ok(status)) => Ok(EmulatorExit {
                        exit_code: status.code(),
                        exit_success: status.success(),
                        logs: self.paths.clone(),
                    }),
                    Ok(Err(source)) => {
                        Err(EmulatorError::io(&self.paths.stderr_log, source))
                    }
                    Err(_) => {
                        self.force_stop(&mut child);
                        let _ = child.wait().await;
                        Err(EmulatorError::Process(
                            "the emulator did not exit after `adb emu kill`".to_owned(),
                        ))
                    }
                }
            }
        }
    }

    /// Kill the emulator together with the QEMU workers it launched.
    ///
    /// The official launcher owns a separate QEMU process. Killing only the
    /// launcher leaves that child alive holding the AVD lock, guest RAM, and
    /// console port, so the next launch exits immediately with an error.
    fn force_stop(&self, child: &mut Child) {
        let _ = terminate_process(self.pid);
        let _ = child.start_kill();
    }

    /// Ask ADB to shut the emulator down, then wait briefly before killing it.
    pub async fn shutdown(mut self, adb: &Adb) -> Result<EmulatorExit, EmulatorError> {
        let graceful = adb.kill_emulator(&self.serial).await.is_ok();
        let mut child = self.child.take().ok_or_else(|| {
            EmulatorError::Process("the emulator process was already reaped".to_owned())
        })?;
        if !graceful {
            // The console refused the shutdown (or ADB was already gone).
            // Kill the emulator process now instead of waiting for a timeout.
            // The stop request itself succeeded.
            self.force_stop(&mut child);
            let _ = child.wait().await;
            return Ok(EmulatorExit {
                exit_code: None,
                exit_success: true,
                logs: self.paths.clone(),
            });
        }
        let status = match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(source)) => return Err(EmulatorError::io(&self.paths.stderr_log, source)),
            Err(_) => {
                self.force_stop(&mut child);
                let _ = child.wait().await;
                return Ok(EmulatorExit {
                    exit_code: None,
                    exit_success: true,
                    logs: self.paths.clone(),
                });
            }
        };
        Ok(EmulatorExit {
            exit_code: status.code(),
            exit_success: status.success(),
            logs: self.paths.clone(),
        })
    }
}

impl Drop for RunningEmulator {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = terminate_process(self.pid);
            let _ = child.start_kill();
        }
    }
}

/// Ask an emulator process tree to terminate when its console refused a clean
/// shutdown. The PID is the emulator child recorded by the launcher; the
/// emulator spawns QEMU workers beneath it, so descendants must go down too.
pub fn terminate_process(pid: u32) -> Result<(), EmulatorError> {
    if pid == 0 {
        return Err(EmulatorError::Invalid(
            "cannot terminate an emulator with PID 0".to_owned(),
        ));
    }
    #[cfg(unix)]
    {
        let mut pids = process_descendants(pid);
        // Children first so the launcher cannot respawn anything while its
        // own shutdown handler is still running.
        pids.reverse();
        let mut signaled_root = false;
        for target in pids {
            let status = std::process::Command::new("kill")
                .arg("-TERM")
                .arg(target.to_string())
                .status();
            match status {
                Ok(status) if status.success() && target == pid => signaled_root = true,
                Ok(_) => {}
                Err(source) => {
                    return Err(EmulatorError::Process(format!(
                        "could not run the process terminator for PID {target}: {source}"
                    )));
                }
            }
        }
        if signaled_root {
            Ok(())
        } else {
            Err(EmulatorError::Process(format!(
                "could not terminate emulator PID {pid}"
            )))
        }
    }
    #[cfg(windows)]
    {
        let status = std::process::Command::new("taskkill")
            .arg("/PID")
            .arg(pid.to_string())
            .args(["/T", "/F"])
            .status();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(EmulatorError::Process(format!(
                "could not terminate emulator PID {pid}: {status}"
            ))),
            Err(source) => Err(EmulatorError::Process(format!(
                "could not run the process terminator for PID {pid}: {source}"
            ))),
        }
    }
    #[cfg(not(any(unix, windows)))]
    Err(EmulatorError::Process(
        "process termination is not implemented on this platform".to_owned(),
    ))
}

/// Collect `pid` and its live descendants. Linux reads `/proc`; other Unix
/// systems only know the root process.
#[cfg(unix)]
fn process_descendants(pid: u32) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let processes = platform::sample_processes_where(|_| true);
        let mut pids: Vec<u32> = platform::process_tree(&processes, pid)
            .into_iter()
            .map(|process| process.pid)
            .collect();
        if !pids.contains(&pid) {
            pids.push(pid);
        }
        pids
    }
    #[cfg(not(target_os = "linux"))]
    {
        vec![pid]
    }
}

/// Highest guest refresh rate Play asks the emulator to synthesize.
///
/// The emulator documents rates above the host monitor's as undefined, and a
/// 120 Hz guest already halves the worst-case time between compositions, so
/// faster host monitors are capped here instead of raising guest load further.
const MAX_GUEST_VSYNC_HZ: u32 = 120;

/// Detect the host monitor's refresh rate and map it to a guest vsync override.
///
/// Play uses this to keep SurfaceFlinger composing at the display rate. Reading
/// the monitor configuration is best-effort: when detection fails the emulator
/// keeps its default rate rather than guessing.
#[must_use]
pub fn host_vsync_hz() -> Option<u32> {
    platform::detect_primary_display()
        .ok()
        .and_then(|display| guest_vsync_hz(display.refresh_hz))
}

/// Map a host monitor refresh rate in Hz to a guest vsync override.
///
/// The emulator defaults to 60 Hz, so slower or unknown monitors return `None`.
/// A higher guest rate lets a 60 fps app be composed and encoded on the next
/// vsync instead of waiting up to a full frame. In Play measurements that
/// removed a 60 Hz frame-phase beat and cut stream latency at 1280 px from
/// 66-83 ms to 46-48 ms, with a smaller gain at native resolution.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn guest_vsync_hz(host_refresh_hz: f32) -> Option<u32> {
    if !host_refresh_hz.is_finite() || host_refresh_hz < 90.0 {
        return None;
    }
    Some((host_refresh_hz.floor() as u32).min(MAX_GUEST_VSYNC_HZ))
}

/// Build the emulator argv vector.
///
/// Headless sessions keep the regular QEMU binary and suppress its display at
/// the QEMU layer. The emulator's dedicated `-no-window` path selects a smaller
/// headless QEMU build whose PulseAudio backend fails to initialize here, which
/// silently leaves the guest without audio output. `-qemu` must be the last
/// emulator-level argument; everything after it is forwarded to QEMU verbatim.
pub(crate) fn build_launch_args(options: &LaunchOptions, port: u16, gpu: GpuMode) -> Vec<String> {
    let mut args = vec![
        "-avd".to_owned(),
        options.avd.clone(),
        "-port".to_owned(),
        port.to_string(),
        "-no-snapshot".to_owned(),
        "-no-boot-anim".to_owned(),
        "-netfast".to_owned(),
        "-accel".to_owned(),
        "on".to_owned(),
        "-gpu".to_owned(),
        gpu.id().to_owned(),
        "-no-metrics".to_owned(),
        "-camera-back".to_owned(),
        "none".to_owned(),
        "-camera-front".to_owned(),
        "none".to_owned(),
        "-verbose".to_owned(),
    ];
    if let Some(memory) = options.memory_mib {
        args.push("-memory".to_owned());
        args.push(memory.to_string());
    }
    if let Some(cpus) = options.cpus {
        args.push("-cores".to_owned());
        args.push(cpus.to_string());
    }
    if let Some(vsync_hz) = options.vsync_hz {
        args.extend(["-vsync-rate".to_owned(), vsync_hz.to_string()]);
    }
    if options.headless {
        args.extend(["-qemu".to_owned(), "-display".to_owned(), "none".to_owned()]);
    }
    args
}

/// Start the official emulator with project-local state and logs.
pub fn start(home: &Home, options: &LaunchOptions) -> Result<RunningEmulator, EmulatorError> {
    home.ensure_layout()?;
    validate_name("AVD", &options.avd)?;
    if !avd_exists(home, &options.avd) {
        return Err(EmulatorError::AvdNotFound {
            name: options.avd.clone(),
            root: home.avd_dir(),
        });
    }
    align_avd_panel_orientation(home, &options.avd)?;
    if let Some(memory) = options.memory_mib
        && !(256..=131_072).contains(&memory)
    {
        return Err(EmulatorError::Invalid(
            "memory must be between 256 and 131072 MiB".to_owned(),
        ));
    }
    if let Some(cpus) = options.cpus
        && !(1..=64).contains(&cpus)
    {
        return Err(EmulatorError::Invalid(
            "vCPU count must be between 1 and 64".to_owned(),
        ));
    }
    ensure_sdk_platform_tools(home)?;
    let installation = discover(home)?;
    let port = if options.port == 0 {
        find_free_port()?
    } else {
        validate_port(options.port)?
    };
    let paths = create_run_paths(home, &options.avd)?;
    // Headless auto-selection has chosen a crashing Vulkan path on this host;
    // keep headless sessions on the conservative software renderer.
    let gpu = if options.headless && options.gpu == GpuMode::Auto {
        GpuMode::Swangle
    } else {
        options.gpu
    };

    let mut command = Command::new(&installation.executable);
    command.args(build_launch_args(options, port, gpu));

    let stdout = create_private_file(&paths.stdout_log)?;
    let stderr = create_private_file(&paths.stderr_log)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .kill_on_drop(true);
    EmulatorEnvironment::new(home, !options.headless).apply(&mut command);
    // The emulator reads the host ADB key from ANDROID_USER_HOME; the client
    // uses HOME. Without a mirrored key pair the guest reports `unauthorized`.
    mirror_adb_keys(&home.android_home(), &home.android_user_home())
        .map_err(|error| EmulatorError::Invalid(error.to_string()))?;

    tracing::info!(
        executable = %installation.executable.display(),
        avd = %options.avd,
        serial = %format!("emulator-{port}"),
        gpu = gpu.id(),
        headless = options.headless,
        fullscreen = options.fullscreen,
        logs = %paths.run_dir.display(),
        "starting Android Emulator"
    );

    let child = command.spawn().map_err(|error| {
        EmulatorError::Process(format!(
            "{} ({error}); see {}",
            installation.executable.display(),
            paths.stderr_log.display()
        ))
    })?;
    let pid = child.id().unwrap_or_default();

    Ok(RunningEmulator {
        child: Some(child),
        serial: format!("emulator-{port}"),
        port,
        pid,
        paths,
        fullscreen: None,
    })
}

fn avd_exists(home: &Home, name: &str) -> bool {
    validate_name("AVD", name).is_ok()
        && home.avd_dir().join(format!("{name}.ini")).is_file()
        && home.avd_dir().join(format!("{name}.avd")).is_dir()
}

pub(crate) fn validate_port(port: u16) -> Result<u16, EmulatorError> {
    if !(MIN_PORT..=MAX_PORT).contains(&port) || !port.is_multiple_of(2) {
        return Err(EmulatorError::Invalid(format!(
            "emulator console port must be an even number between {MIN_PORT} and {MAX_PORT}"
        )));
    }
    Ok(port)
}

pub(crate) fn find_free_port() -> Result<u16, EmulatorError> {
    for port in (MIN_PORT..=MAX_PORT).step_by(2) {
        let console = std::net::TcpListener::bind(("127.0.0.1", port));
        let adb = std::net::TcpListener::bind(("127.0.0.1", port + 1));
        if console.is_ok() && adb.is_ok() {
            return Ok(port);
        }
    }
    Err(EmulatorError::Invalid(format!(
        "no free Android Emulator console/ADB port pair was found in {MIN_PORT}-{MAX_PORT}"
    )))
}

fn create_run_paths(home: &Home, avd: &str) -> Result<EmulatorRunPaths, EmulatorError> {
    let run_root = home.runs_dir();
    std::fs::create_dir_all(&run_root).map_err(|source| EmulatorError::io(&run_root, source))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let counter = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let run_dir = run_root.join(format!(
        "emulator-{avd}-{stamp}-{}-{counter}",
        std::process::id()
    ));
    create_private_dir(&run_dir)?;
    Ok(EmulatorRunPaths {
        stdout_log: run_dir.join("emulator.stdout.log"),
        stderr_log: run_dir.join("emulator.stderr.log"),
        run_dir,
    })
}

/// Last lines of the emulator's stderr and stdout logs, for error messages.
///
/// The emulator writes most diagnostics (including the reason it exited) to
/// stdout while stderr often carries only toolkit warnings, so both streams
/// are included.
fn log_tail(paths: &EmulatorRunPaths) -> String {
    let mut parts = Vec::new();
    for (label, path) in [("stderr", &paths.stderr_log), ("stdout", &paths.stdout_log)] {
        let tail = file_tail(path, 12);
        if !tail.is_empty() {
            parts.push(format!("[{label}] {tail}"));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(": {}", parts.join("\n"))
    }
}

fn file_tail(path: &Path, lines: usize) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let tail: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .rev()
        .take(lines)
        .collect();
    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
}
