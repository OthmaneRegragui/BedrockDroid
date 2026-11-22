//! Host, QEMU, and doctor diagnostics.

use crate::commands::format::{join_or_none, os_label, virtualization_label};
use anyhow::{Context, Result};
use app_core::{DoctorReport, Readiness};
use bd_home::Home;
use emulator_qemu::QemuInstallation;

pub(crate) async fn doctor(home: &Home, json: bool) -> Result<()> {
    let report = app_core::doctor(home).await;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_doctor(&report);
    }
    Ok(())
}

pub(crate) fn print_doctor(report: &DoctorReport) {
    println!("BedrockDroid doctor (foundation proof of concept)");
    println!("Home:        {}", report.isolation.home.display());
    println!("Runtime:     {}", report.isolation.runtime_dir.display());
    println!("Images:      {}", report.isolation.images_dir.display());
    println!(
        "ADB port:    {} (private)",
        report.isolation.adb_server_port
    );
    println!(
        "Isolation:   {} (project-local tools only)",
        if report.isolation.layout_ready {
            "layout ready"
        } else {
            "layout error"
        }
    );
    println!(
        "Host:        {} / {} ({})",
        report.host.os_name,
        report.host.arch_raw,
        os_label(report.host.os)
    );
    println!(
        "Virtualization: {} (expected accelerator: {})",
        virtualization_label(report.host.virtualization.status),
        report.host.virtualization.expected_accel.unwrap_or("none")
    );
    for evidence in &report.host.virtualization.evidence {
        println!("  + {evidence}");
    }
    for blocker in &report.host.virtualization.blockers {
        println!("  ! {blocker}");
    }

    match &report.qemu.details {
        Some(qemu) => {
            println!(
                "QEMU:        {} (version {}.{}.{}, target {})",
                qemu.path.display(),
                qemu.version.major,
                qemu.version.minor,
                qemu.version.patch,
                qemu.target
            );
            println!("  accelerators: {}", join_or_none(&qemu.accelerators));
            println!("  displays:     {}", join_or_none(&qemu.display_backends));
        }
        None => println!(
            "QEMU:        not available ({})",
            report.qemu.error.as_deref().unwrap_or("unknown error")
        ),
    }

    match &report.adb.details {
        Some(adb) => {
            println!(
                "ADB:         {} ({})",
                adb.path.display(),
                adb.version.summary()
            );
            if adb.devices.is_empty() {
                println!("  devices:     none");
            } else {
                for device in &adb.devices {
                    println!("  device:      {} ({})", device.serial, device.state);
                }
            }
        }
        None => println!(
            "ADB:         not available ({})",
            report.adb.error.as_deref().unwrap_or("unknown error")
        ),
    }

    println!(
        "Readiness:   {}",
        match report.readiness {
            Readiness::HostReadyForVmSpike => "host ready for the VM feasibility spike",
            Readiness::Incomplete => "incomplete host prerequisites",
        }
    );
    println!("Warnings:");
    for warning in &report.warnings {
        println!("  - {warning}");
    }
}

pub(crate) fn qemu_probe(home: &Home, json: bool) -> Result<()> {
    let qemu = emulator_qemu::discover_in(&home.runtime_dir()).context("QEMU probe failed")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&qemu)?);
    } else {
        print_qemu(&qemu);
    }
    Ok(())
}

pub(crate) fn print_qemu(qemu: &QemuInstallation) {
    println!("QEMU: {}", qemu.path.display());
    println!("Runtime: {}", qemu.invocation.kind);
    println!("Program: {}", qemu.invocation.program.display());
    println!(
        "Version: {}.{}.{}",
        qemu.version.major, qemu.version.minor, qemu.version.patch
    );
    println!("Raw version: {}", qemu.version.raw_line);
    println!("Target: {}", qemu.target);
    if let Some(data_dir) = &qemu.invocation.data_dir {
        println!("Data dir: {}", data_dir.display());
    }
    println!("Accelerators: {}", join_or_none(&qemu.accelerators));
    println!("Display backends: {}", join_or_none(&qemu.display_backends));
}
