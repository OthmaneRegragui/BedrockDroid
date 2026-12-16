//! Emulator, AVD, and emulator-owned command handling.

use crate::cli::{AvdCommand, EmulatorCommand, FilesCommand};
use crate::commands::format::print_adb_info;
use anyhow::{Context, Result, bail};
use bd_home::Home;
use emulator_android::{
    AvdSpec, AvdSummary, GpuMode, GuestFolder, LaunchOptions, PlayEvent, PlayMode, PlayOptions,
    ScrcpyQuality, TransferDirection,
};
use provision::android::AndroidTag;
use provision::emulator as provision_emulator;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

#[allow(clippy::too_many_lines)]
pub(crate) async fn emulator(home: &Home, command: EmulatorCommand) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    match command {
        EmulatorCommand::Plan { json } => {
            let plan = provision_emulator::emulator_plan(home)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                println!(
                    "Android Emulator {} (official stable channel)",
                    plan.revision
                );
                println!("Host:    {}/{}", plan.host_os, plan.host_arch);
                println!("Archive: {} ({} bytes)", plan.url, plan.size);
                println!("SHA-1:   {}", plan.sha1);
                println!("License: {}", plan.license_id);
                println!();
                println!("{}", plan.license_text);
            }
            Ok(())
        }
        EmulatorCommand::Install {
            accept_license,
            print_license,
            keep_archive,
            force,
            json,
        } => {
            let plan = provision_emulator::emulator_plan(home)?;
            if print_license || !accept_license {
                println!("Android Emulator {}", plan.revision);
                println!("Archive: {} ({} bytes)", plan.url, plan.size);
                println!("SHA-1:   {}", plan.sha1);
                println!("License: {}", plan.license_id);
                println!();
                println!("{}", plan.license_text);
                if !print_license {
                    bail!("review the license above and re-run with --accept-license");
                }
                return Ok(());
            }
            let report = provision_emulator::install_emulator(home, &plan, force, keep_archive)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("Project-local Android Emulator installed");
                println!("Revision: {}", report.revision);
                println!("Version:  {}", report.version);
                println!("Emulator: {}", report.executable.display());
                println!("Manifest: {}", report.manifest.display());
                println!("Source:   {}", report.source);
            }
            Ok(())
        }
        EmulatorCommand::Status { json } => emulator_status(home, json),
        EmulatorCommand::Avd { command } => match command {
            AvdCommand::Create {
                name,
                api,
                tag,
                abi,
                memory_mib,
                cpus,
                width,
                height,
                density,
                disk_gib,
                orientation,
                gpu,
                auto_run,
                force,
                json,
            } => {
                let tag = AndroidTag::from(tag);
                let spec = AvdSpec {
                    name,
                    api,
                    tag: tag.id().to_owned(),
                    abi,
                    memory_mib,
                    cpus,
                    width,
                    height,
                    density,
                    disk_gib,
                    orientation,
                    gpu: gpu.into(),
                    auto_run_package: auto_run.unwrap_or_default().trim().to_owned(),
                };
                let avd = emulator_android::create_avd(home, &spec, force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&avd)?);
                } else {
                    println!("Created project-local AVD");
                    println!("Name:   {}", avd.spec.name);
                    println!("API:    {} ({})", avd.spec.api, avd.spec.tag);
                    println!("ABI:    {}", avd.spec.abi);
                    println!("Image:  {}", avd.image.display());
                    println!("Config: {}", avd.directory.join("config.ini").display());
                    println!("INI:    {}", avd.ini.display());
                    println!(
                        "Display: {}x{} @ {} dpi; {} MiB RAM; {} vCPUs; {} GiB data; {}; GPU {}",
                        avd.spec.width,
                        avd.spec.height,
                        avd.spec.density,
                        avd.spec.memory_mib,
                        avd.spec.cpus,
                        avd.spec.disk_gib,
                        avd.spec.orientation,
                        avd.spec.gpu.label()
                    );
                    print_launch_params(&avd.spec.auto_run_package);
                }
                Ok(())
            }
            AvdCommand::Update {
                name,
                auto_run,
                json,
            } => {
                emulator_android::set_avd_launch_params(home, &name, auto_run.as_deref())?;
                let summary = emulator_android::list_avds(home)?
                    .into_iter()
                    .find(|avd| avd.name == name)
                    .with_context(|| format!("AVD `{name}` disappeared after the update"))?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                } else {
                    println!("Updated launch parameters for `{name}`");
                    print_launch_params(summary.auto_run_package.as_deref().unwrap_or(""));
                }
                Ok(())
            }
            AvdCommand::List { json } => {
                let avds = emulator_android::list_avds(home)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&avds)?);
                } else {
                    print_avds(&avds);
                }
                Ok(())
            }
        },
        EmulatorCommand::Run {
            avd,
            headless,
            no_fullscreen,
            gpu,
            memory_mib,
            cpus,
            port,
            boot_timeout_secs,
        } => {
            let summary = emulator_android::list_avds(home)?
                .into_iter()
                .find(|candidate| candidate.name == avd)
                .with_context(|| format!("AVD `{avd}` was not found under the project AVD home"))?;
            let orientation = summary
                .orientation
                .clone()
                .unwrap_or_else(|| "portrait".to_owned());
            let auto_run = summary
                .auto_run_package
                .clone()
                .filter(|package| !package.trim().is_empty());
            let options = LaunchOptions {
                avd,
                headless,
                gpu: gpu.into(),
                memory_mib,
                cpus,
                port,
                boot_timeout: Duration::from_secs(boot_timeout_secs),
                fullscreen: !headless && !no_fullscreen,
                vsync_hz: None,
            };
            let mut running = emulator_android::start(home, &options)?;
            let pid = running.pid();
            println!(
                "Android Emulator started (pid {}, serial {}, port {}, GPU {})",
                pid,
                running.serial(),
                running.port(),
                options.gpu.label()
            );
            println!("Logs: {}", running.paths().run_dir.display());
            let adb = emulator_android::isolated_adb(home)?;
            let info = running.wait_for_boot(&adb, options.boot_timeout).await?;
            println!("Android boot completed");
            print_adb_info(&info);
            let serial = running.serial().to_owned();
            if let Err(error) = adb.tune_interactive(&serial).await {
                eprintln!("warning: could not apply the emulator performance profile: {error}");
            }
            let launch_packages = emulator_android::ensure_launch_packages(&adb, &serial).await;
            if launch_packages.enabled > 0 {
                println!(
                    "Re-enabled {} package(s) needed for the emulator home screen.",
                    launch_packages.enabled
                );
            }
            for error in launch_packages.errors {
                eprintln!("warning: could not re-enable a launch package: {error}");
            }
            if let Err(error) = adb
                .apply_orientation(&serial, orientation == "landscape")
                .await
            {
                eprintln!("warning: could not lock the {orientation} orientation: {error}");
            } else {
                println!("Orientation: {orientation}");
            }
            if !headless && let Some(package) = auto_run.as_deref() {
                match adb
                    .set_immersive_mode_for_package(&serial, Some(package), true)
                    .await
                {
                    Ok(()) => println!(
                        "Android system bars: hidden while {package} is in front \
                         (policy_control verified)"
                    ),
                    Err(error) => {
                        eprintln!(
                            "warning: could not hide the Android system bars for `{package}`: {error}"
                        );
                    }
                }
            } else if !headless && let Err(error) = adb.set_immersive_mode(&serial, false).await {
                eprintln!("warning: could not restore the Android system bars: {error}");
            }
            if let Some(package) = auto_run.as_deref() {
                match adb.launch_package(&serial, package).await {
                    Ok(details) => {
                        println!("Auto-run: {details}");
                        if !headless {
                            match adb.lock_task_for_package(&serial, package).await {
                                Ok(task_id) => println!(
                                    "Kiosk mode: task {task_id} is pinned; Home, Recents, Back, \
                                     the notification shade, and heads-up alerts are blocked"
                                ),
                                Err(error) => eprintln!(
                                    "warning: could not pin `{package}` to the screen: {error}"
                                ),
                            }
                        }
                    }
                    Err(error) => eprintln!("warning: could not auto-run `{package}`: {error}"),
                }
            }
            if options.fullscreen {
                match running.enter_fullscreen() {
                    Ok(true) => println!("Fullscreen: enabled"),
                    Ok(false) => {
                        eprintln!("warning: fullscreen is not available on this platform");
                    }
                    Err(error) => {
                        eprintln!("warning: could not make the emulator fullscreen: {error}");
                    }
                }
            }
            println!("Close the emulator window or press Ctrl-C to shut it down.");
            let exit = running.wait_for_close(&adb).await?;
            println!(
                "Android Emulator exited ({})",
                match exit.exit_code {
                    Some(code) => format!("code {code}"),
                    None => "no exit code".to_owned(),
                }
            );
            println!("Logs: {}", exit.logs.run_dir.display());
            if !exit.exit_success {
                bail!("Android Emulator did not exit successfully");
            }
            Ok(())
        }
        EmulatorCommand::Play {
            avd,
            no_fullscreen,
            gpu,
            quality,
            memory,
            match_display,
            windowed,
            no_freeze,
            boot_timeout_secs,
        } => {
            let summary = emulator_android::list_avds(home)?
                .into_iter()
                .find(|candidate| candidate.name == avd)
                .with_context(|| format!("AVD `{avd}` was not found under the project AVD home"))?;
            let orientation = summary
                .orientation
                .clone()
                .unwrap_or_else(|| "portrait".to_owned());
            let auto_run = summary
                .auto_run_package
                .clone()
                .filter(|package| !package.trim().is_empty());
            if windowed {
                println!("Play mode: emulator window (keyboard only; mouse maps to touch)");
            } else {
                if emulator_android::find_scrcpy_in(home)
                    .ok()
                    .is_none_or(|found| found.major != emulator_android::SCRCPY_PINNED_MAJOR)
                {
                    println!(
                        "Scrcpy mode: downloading scrcpy {} into the project runtime...",
                        emulator_android::SCRCPY_PINNED_RELEASE
                    );
                }
                let ensured = provision::scrcpy::ensure(home)
                    .context("could not prepare the scrcpy input bridge")?;
                if let Some(warning) = ensured.warning {
                    eprintln!("warning: {warning}");
                }
                println!(
                    "Input bridge: scrcpy {}.x ({})",
                    ensured.installation.major,
                    if ensured.installation.major >= 3 {
                        "mouse, keyboard, gamepad"
                    } else {
                        "mouse and keyboard"
                    }
                );
            }
            let scrcpy_quality: ScrcpyQuality = quality.into();
            let options = PlayOptions {
                avd,
                orientation,
                auto_run_package: auto_run,
                resolution: scrcpy_quality.auto_resolution(),
                update_resolution: match_display,
                boot_timeout: Duration::from_secs(boot_timeout_secs),
                gpu: gpu.into(),
                fullscreen: !no_fullscreen,
                scrcpy_quality,
                guest_memory: memory.into(),
                mode: if windowed {
                    PlayMode::Windowed
                } else {
                    PlayMode::Scrcpy
                },
                freeze_apps: !no_freeze,
                handle_ctrl_c: true,
            };
            let report = emulator_android::play(home, &options, |event| match event {
                PlayEvent::Stage(message) | PlayEvent::Note(message) => println!("{message}"),
                PlayEvent::Warning(message) => eprintln!("warning: {message}"),
                PlayEvent::Resolution {
                    width,
                    height,
                    density,
                    source,
                    updated,
                } => {
                    let origin = source.map_or_else(String::new, |source| format!(" ({source})"));
                    println!(
                        "Display panel: {width}x{height} at {density} dpi{origin}{}",
                        if updated { ", AVD updated" } else { "" }
                    );
                }
                PlayEvent::Started {
                    serial,
                    pid,
                    log_dir,
                } => {
                    println!("Android Emulator started (pid {pid}, serial {serial})");
                    println!("Logs: {}", log_dir.display());
                }
                PlayEvent::Booted(info) => {
                    println!("Android boot completed");
                    print_adb_info(&info);
                }
                PlayEvent::ScrcpyStarted { version, gamepad } => {
                    println!(
                        "scrcpy {version}: UHID mouse and keyboard{}",
                        if gamepad {
                            ", UHID gamepad"
                        } else {
                            " (scrcpy 3+ adds gamepads)"
                        }
                    );
                }
            })
            .await?;
            let frontend = match report.mode {
                PlayMode::Windowed => "emulator window".to_owned(),
                PlayMode::Scrcpy => format!(
                    "scrcpy ({})",
                    match report.scrcpy_exit_code {
                        Some(code) => format!("exit code {code}"),
                        None => "closed".to_owned(),
                    }
                ),
            };
            println!(
                "Play session ended: {frontend}, emulator {}",
                match report.emulator.exit_code {
                    Some(code) => format!("exit code {code}"),
                    None => "closed".to_owned(),
                }
            );
            println!("Logs: {}", report.emulator.logs.run_dir.display());
            if report.scrcpy_exit_code.is_some_and(|code| code != 0) {
                bail!("scrcpy did not exit successfully");
            }
            if !report.emulator.exit_success {
                bail!("Android Emulator did not exit successfully");
            }
            Ok(())
        }
        EmulatorCommand::RestoreApps {
            avd,
            boot_timeout_secs,
        } => {
            let launch = LaunchOptions {
                avd: avd.clone(),
                headless: true,
                gpu: GpuMode::Swangle,
                memory_mib: None,
                cpus: None,
                port: 0,
                boot_timeout: Duration::from_secs(boot_timeout_secs),
                fullscreen: false,
                vsync_hz: None,
            };
            let mut running = emulator_android::start(home, &launch)?;
            let serial = running.serial().to_owned();
            let adb = emulator_android::isolated_adb(home)?;
            running
                .wait_for_boot(&adb, Duration::from_secs(boot_timeout_secs))
                .await?;
            let report = emulator_android::restore_play_apps(&adb, &serial).await;
            println!(
                "Restored {} guest apps and reinstalled {} removed apps.",
                report.enabled, report.reinstalled
            );
            for error in report.errors {
                eprintln!("warning: could not restore an app: {error}");
            }
            // PackageManagerService writes component state asynchronously. Give
            // it time to flush before `adb emu kill` stops the guest.
            tokio::time::sleep(Duration::from_secs(5)).await;
            let exit = running.shutdown(&adb).await?;
            if !exit.exit_success {
                bail!("Android Emulator did not exit successfully");
            }
            Ok(())
        }
        EmulatorCommand::Files { action } => emulator_files(home, action).await,
    }
}

/// Handle `bdctl emulator files` subcommands.
async fn emulator_files(home: &Home, action: FilesCommand) -> Result<()> {
    match action {
        FilesCommand::Info { folder } => {
            let folder = GuestFolder::from(folder);
            let host_dir = folder.host_dir(home);
            println!("Folder:  {}", folder.label());
            println!("Host:    {}", host_dir.display());
            println!("Guest:   {}", folder.guest_paths().join(", "));
            println!("{}", folder.description());
            Ok(())
        }
        FilesCommand::Pull {
            folder,
            serial,
            json,
        } => copy_folder(home, folder.into(), &serial, TransferDirection::Pull, json).await,
        FilesCommand::Push {
            folder,
            serial,
            json,
        } => copy_folder(home, folder.into(), &serial, TransferDirection::Push, json).await,
        FilesCommand::Open { folder } => {
            emulator_android::open_host_dir(home, folder.into())?;
            Ok(())
        }
        FilesCommand::OpenAndroid {
            folder,
            serial,
            json,
        } => {
            let folder = GuestFolder::from(folder);
            let adb = emulator_android::isolated_adb(home)?;
            let report =
                emulator_android::sync_and_open_in_android(home, &adb, &serial, folder).await?;
            print_transfer_report(&report, json)?;
            Ok(())
        }
        FilesCommand::OpenPc {
            folder,
            serial,
            json,
        } => {
            let folder = GuestFolder::from(folder);
            let adb = emulator_android::isolated_adb(home)?;
            let report = emulator_android::sync_and_open_on_pc(home, &adb, &serial, folder).await?;
            print_transfer_report(&report, json)?;
            Ok(())
        }
    }
}

fn print_transfer_report(report: &emulator_android::FileTransferReport, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(report)?);
    } else {
        println!("{}", report.summary());
        if let Some(error) = &report.viewer_error {
            eprintln!("warning: no guest file manager opened the folder: {error}");
        }
    }
    Ok(())
}

async fn copy_folder(
    home: &Home,
    folder: GuestFolder,
    serial: &str,
    direction: TransferDirection,
    json: bool,
) -> Result<()> {
    let adb = emulator_android::isolated_adb(home)?;
    let report = emulator_android::transfer_files(home, &adb, serial, folder, direction).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{}", report.summary());
        if !report.output.is_empty() {
            println!("ADB: {}", report.output);
        }
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub(crate) struct EmulatorStatus {
    pub(crate) home: PathBuf,
    pub(crate) sdk: PathBuf,
    pub(crate) avd_home: PathBuf,
    pub(crate) executable: Option<PathBuf>,
    pub(crate) revision: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) sha1: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) avds: Vec<AvdSummary>,
}

pub(crate) fn emulator_status(home: &Home, json: bool) -> Result<()> {
    let (executable, revision, sha1, version, error) = match emulator_android::discover(home) {
        Ok(installation) => {
            let version = emulator_android::probe_version(home, &installation.executable).ok();
            let (revision, sha1) = installation
                .manifest
                .as_ref()
                .map_or((None, None), |manifest| {
                    (Some(manifest.revision.clone()), Some(manifest.sha1.clone()))
                });
            (Some(installation.executable), revision, sha1, version, None)
        }
        Err(error) => (None, None, None, None, Some(error.to_string())),
    };
    let avds = emulator_android::list_avds(home)?;
    let status = EmulatorStatus {
        home: home.root().to_path_buf(),
        sdk: home.sdk_dir(),
        avd_home: home.avd_dir(),
        executable,
        revision,
        version,
        sha1,
        error,
        avds,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!("BedrockDroid Android Emulator");
        println!("Home:      {}", status.home.display());
        println!("SDK:       {}", status.sdk.display());
        println!("AVD home:  {}", status.avd_home.display());
        match (&status.executable, &status.version) {
            (Some(executable), Some(version)) => {
                println!("Emulator:  {} ({version})", executable.display());
            }
            (Some(executable), None) => {
                println!("Emulator:  {} (version probe failed)", executable.display());
            }
            (None, _) => {
                println!(
                    "Emulator:  not installed ({})",
                    status.error.as_deref().unwrap_or("unknown error")
                );
            }
        }
        if let (Some(revision), Some(sha1)) = (&status.revision, &status.sha1) {
            println!("Package:   {revision} (SHA-1 {sha1})");
        }
        print_avds(&status.avds);
    }
    Ok(())
}

pub(crate) fn print_avds(avds: &[AvdSummary]) {
    if avds.is_empty() {
        println!("AVDs:      none under the project AVD home");
        return;
    }
    println!("AVDs:");
    for avd in avds {
        let api = avd.api.as_deref().unwrap_or("?");
        let memory = avd
            .memory_mib
            .map_or_else(|| "?".to_owned(), |value| format!("{value} MiB"));
        let cpus = avd
            .cpus
            .map_or_else(|| "?".to_owned(), |value| format!("{value} vCPUs"));
        println!("  {:<24} API {:<4} {:<10} {}", avd.name, api, memory, cpus);
        println!(
            "    {} · GPU {}",
            avd.directory.display(),
            avd.gpu.map_or("?", GpuMode::id)
        );
        if let Some(package) = avd.auto_run_package.as_deref() {
            println!("    Launch: auto-run {package}");
        }
    }
}

fn print_launch_params(auto_run: &str) {
    let package = auto_run.trim();
    let package = if package.is_empty() {
        "(none)"
    } else {
        package
    };
    println!("Auto-run: {package}");
}
