//! Project runtime provisioning, imports, and status.

use crate::cli::{ImportComponent, ProvisionComponent, RuntimeCommand};
use android_adb::{Adb, AdbIsolation};
use anyhow::{Result, bail};
use bd_home::Home;
use emulator_qemu::QemuInstallation;
use provision::android as provision_android;
use provision::{adb as provision_adb, qemu as provision_qemu};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
pub(crate) struct RuntimeAdbStatus {
    pub(crate) path: PathBuf,
    pub(crate) version: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct RuntimeStatus {
    pub(crate) home: PathBuf,
    pub(crate) layout_ready: bool,
    pub(crate) runtime_dir: PathBuf,
    pub(crate) images_dir: PathBuf,
    pub(crate) sdk_dir: PathBuf,
    pub(crate) adb_server_port: u16,
    pub(crate) qemu: Option<QemuInstallation>,
    pub(crate) qemu_error: Option<String>,
    pub(crate) adb: Option<RuntimeAdbStatus>,
    pub(crate) adb_error: Option<String>,
    pub(crate) installed_android_images: usize,
    pub(crate) ignored_android_paths: usize,
    pub(crate) existing_android_paths: usize,
}

pub(crate) async fn runtime(home: &Home, command: RuntimeCommand) -> Result<()> {
    match command {
        RuntimeCommand::Status { json } => runtime_status(home, json).await,
        RuntimeCommand::Provision { component } => match component {
            ProvisionComponent::Qemu { force, json } => {
                let report = provision_qemu::provision_qemu(home, force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("Contained QEMU runtime installed");
                    println!("Kind:      {}", report.kind);
                    println!("Version:   {}", report.version);
                    println!("Program:   {}", report.program.display());
                    println!("Binary:    {}", report.binary.display());
                    if let Some(data_dir) = &report.data_dir {
                        println!("Data dir:  {}", data_dir.display());
                    }
                    println!("Manifest:  {}", report.manifest.display());
                    println!("Source:    {}", report.source);
                    println!(
                        "Note: the runtime is entirely inside the project home and does not use system QEMU."
                    );
                }
                Ok(())
            }
            ProvisionComponent::Adb {
                accept_license,
                print_license,
                force,
                json,
            } => {
                let plan = provision_adb::platform_tools_plan(home)?;
                if print_license || !accept_license {
                    println!("Android SDK Platform-Tools {}", plan.revision);
                    println!("Archive:  {} ({} bytes)", plan.url, plan.size);
                    println!("SHA-1:    {}", plan.sha1);
                    println!("License:  {}", plan.license_id);
                    println!();
                    println!("{}", plan.license_text);
                    if !print_license {
                        bail!("review the license above and re-run with --accept-license");
                    }
                    return Ok(());
                }
                let report = provision_adb::provision_adb(home, &plan, force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("Project-local ADB installed");
                    println!("Revision: {}", report.revision);
                    println!("ADB:      {}", report.adb.display());
                    println!("Manifest: {}", report.manifest.display());
                    println!("{}", report.version_output);
                }
                Ok(())
            }
        },
        RuntimeCommand::Import { component } => match component {
            ImportComponent::Qemu {
                binary,
                data_dir,
                force,
                json,
            } => {
                let report =
                    provision_qemu::import_qemu(home, &binary, data_dir.as_deref(), force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("QEMU runtime imported");
                    println!("Version:  {}", report.version);
                    println!("Binary:   {}", report.binary.display());
                    println!("Manifest: {}", report.manifest.display());
                    println!("Source:   {}", report.source);
                }
                Ok(())
            }
            ImportComponent::Adb {
                binary,
                force,
                json,
            } => {
                let report = provision_adb::import_adb(home, &binary, force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("ADB imported");
                    println!("ADB:      {}", report.adb.display());
                    println!("Manifest: {}", report.manifest.display());
                    println!("{}", report.version_output);
                }
                Ok(())
            }
        },
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn runtime_status(home: &Home, json: bool) -> Result<()> {
    let layout_ready = home.ensure_layout().is_ok();
    let (qemu, qemu_error) = match emulator_qemu::discover_in(&home.runtime_dir()) {
        Ok(installation) => (Some(installation), None),
        Err(error) => (None, Some(error.to_string())),
    };
    let (adb, adb_error) = match Adb::discover_in(&home.runtime_dir()) {
        Ok(adb) => {
            let adb = Adb::isolated(
                adb.path().to_path_buf(),
                AdbIsolation {
                    home: home.android_home(),
                    user_home: home.android_user_home(),
                    tmp_dir: home.tmp_dir(),
                    server_port: home.adb_server_port(),
                },
            );
            let path = adb.path().to_path_buf();
            match adb.version().await {
                Ok(version) => (
                    Some(RuntimeAdbStatus {
                        path,
                        version: version.summary(),
                    }),
                    None,
                ),
                Err(error) => (None, Some(error.to_string())),
            }
        }
        Err(error) => (None, Some(error.to_string())),
    };
    let installed_android_images =
        provision_android::list_installed(home).map_or(0, |images| images.len());
    let status = RuntimeStatus {
        home: home.root().to_path_buf(),
        layout_ready,
        runtime_dir: home.runtime_dir(),
        images_dir: home.images_dir(),
        sdk_dir: home.sdk_dir(),
        adb_server_port: home.adb_server_port(),
        qemu,
        qemu_error,
        adb,
        adb_error,
        installed_android_images,
        ignored_android_paths: home.ignored_android_paths().len(),
        existing_android_paths: home
            .ignored_android_paths()
            .iter()
            .filter(|entry| entry.exists)
            .count(),
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!("BedrockDroid project runtime");
        println!("Home:            {}", status.home.display());
        println!("Runtime:         {}", status.runtime_dir.display());
        println!("Images:          {}", status.images_dir.display());
        println!("SDK:             {}", status.sdk_dir.display());
        println!(
            "Layout:          {}",
            if status.layout_ready {
                "ready"
            } else {
                "not writable"
            }
        );
        println!("ADB server port: {} (private)", status.adb_server_port);
        match &status.qemu {
            Some(qemu) => println!(
                "QEMU:            {} ({} {}.{}.{})",
                qemu.invocation.binary.display(),
                qemu.invocation.kind,
                qemu.version.major,
                qemu.version.minor,
                qemu.version.patch
            ),
            None => println!(
                "QEMU:            not provisioned ({})",
                status.qemu_error.as_deref().unwrap_or("unknown error")
            ),
        }
        match &status.adb {
            Some(adb) => println!("ADB:             {} ({})", adb.path.display(), adb.version),
            None => println!(
                "ADB:             not provisioned ({})",
                status.adb_error.as_deref().unwrap_or("unknown error")
            ),
        }
        println!(
            "Android images:  {} installed under the project SDK",
            status.installed_android_images
        );
        println!(
            "Isolation:       {} known Android paths ignored ({} currently exist)",
            status.ignored_android_paths, status.existing_android_paths
        );
    }
    Ok(())
}
