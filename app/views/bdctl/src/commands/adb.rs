//! ADB probe, device info, and boot-wait commands.

use crate::commands::format::print_adb_info;
use android_adb::{Adb, AdbDevice, AdbIsolation, AdbVersion};
use anyhow::{Context, Result};
use bd_home::Home;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Serialize)]
pub(crate) struct AdbProbeOutput {
    pub(crate) path: PathBuf,
    pub(crate) version: AdbVersion,
    pub(crate) devices: Vec<AdbDevice>,
}

pub(crate) fn isolated_adb(home: &Home) -> Result<Adb> {
    let adb = Adb::discover_in(&home.runtime_dir()).context("ADB probe failed")?;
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

pub(crate) async fn adb_probe(home: &Home, json: bool) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    let adb = isolated_adb(home)?;
    let output = AdbProbeOutput {
        path: adb.path().to_path_buf(),
        version: adb.version().await.context("ADB version query failed")?,
        devices: adb.devices().await.context("ADB devices query failed")?,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("ADB: {}", output.path.display());
        println!("Version: {}", output.version.summary());
        if output.devices.is_empty() {
            println!("Devices: none");
        } else {
            println!("Devices:");
            for device in &output.devices {
                let details = if device.details.is_empty() {
                    String::new()
                } else {
                    format!(" {:?}", device.details)
                };
                println!("  {} ({}){details}", device.serial, device.state);
            }
        }
    }
    Ok(())
}

pub(crate) async fn adb_info(home: &Home, serial: &str, json: bool) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    let adb = isolated_adb(home)?;
    let info = adb
        .info(serial)
        .await
        .with_context(|| format!("could not read properties from `{serial}`"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        print_adb_info(&info);
    }
    Ok(())
}

pub(crate) async fn adb_wait(
    home: &Home,
    serial: &str,
    timeout_secs: u64,
    json: bool,
) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    let adb = isolated_adb(home)?;
    let info = adb
        .wait_for_boot(serial, Duration::from_secs(timeout_secs))
        .await
        .with_context(|| format!("device `{serial}` did not become boot-ready"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        print_adb_info(&info);
    }
    Ok(())
}
