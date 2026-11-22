//! QEMU VM smoke-test command.

use crate::cli::{AccelArg, DiskFormatArg, DisplayArg};
use anyhow::{Context, Result, bail};
use bd_home::Home;
use emulator_api::{Accel, VmSpec};
use emulator_qemu::{QemuVm, RunSummary};
use platform::{HostInfo, VirtualizationStatus};
use std::path::PathBuf;
use std::time::Duration;

pub(crate) struct VmSmokeOptions {
    pub(crate) image: PathBuf,
    pub(crate) format: DiskFormatArg,
    pub(crate) accel: AccelArg,
    pub(crate) memory_mib: u32,
    pub(crate) cpus: u8,
    pub(crate) display: DisplayArg,
    pub(crate) hold_secs: u64,
    pub(crate) run_dir: Option<String>,
    pub(crate) json: bool,
}

pub(crate) async fn vm_smoke(home: &Home, options: VmSmokeOptions) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    let qemu = emulator_qemu::discover_in(&home.runtime_dir()).context("QEMU probe failed")?;
    let image = if options.image.is_absolute() {
        home.ensure_inside(&options.image, &home.images_dir())
            .context("the disk image must live under the project images directory")?
    } else {
        home.resolve_image(&options.image)
            .context("could not resolve the disk image inside the project")?
    };
    home.ensure_existing_file(&image)
        .context("disk image does not exist; create it with `bdctl image create`")?;
    let run_root = home
        .resolve_run_root(options.run_dir.as_deref())
        .context("invalid run directory name")?;
    let host = platform::probe_host();
    let accel = resolve_accel(options.accel, &host)?;
    if accel == Accel::Tcg {
        tracing::warn!(
            "TCG is selected explicitly. It is a diagnostic path, not a viable gaming configuration."
        );
    }

    let spec = VmSpec {
        name: "smoke-test".to_owned(),
        disk_image: image,
        disk_format: options.format.into(),
        memory_mib: options.memory_mib,
        vcpus: options.cpus,
        accel,
        display: options.display.into(),
    };
    spec.validate().context("invalid VM configuration")?;

    let mut vm = QemuVm::start(&qemu, spec, &run_root)
        .await
        .context("QEMU did not reach a running QMP state")?;
    if options.hold_secs > 0 {
        tokio::time::sleep(Duration::from_secs(options.hold_secs)).await;
    }
    let status = vm.status().await.context("QMP status query failed")?;
    let summary = vm.stop().await.context("QEMU shutdown failed")?;

    if options.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print_smoke(&summary, status);
    }
    if !summary.graceful {
        bail!(
            "QEMU did not shut down gracefully; see {}",
            summary.logs.stderr_log.display()
        );
    }
    Ok(())
}

pub(crate) fn resolve_accel(requested: AccelArg, host: &HostInfo) -> Result<Accel> {
    if requested != AccelArg::Auto {
        return Ok(requested.into());
    }
    if host.virtualization.status != VirtualizationStatus::Available {
        bail!(
            "hardware acceleration is not available ({}). Use --accel tcg only for a diagnostic smoke test.",
            host.virtualization.blockers.join("; ")
        );
    }
    let expected = host
        .virtualization
        .expected_accel
        .context("host reports no expected accelerator")?;
    let accel = Accel::from_qemu_name(expected)
        .with_context(|| format!("unsupported host accelerator `{expected}`"))?;
    Ok(accel)
}

pub(crate) fn print_smoke(summary: &RunSummary, status: emulator_api::VmState) {
    println!("QEMU lifecycle smoke test");
    println!("VM:             {}", summary.vm);
    println!("PID:            {}", summary.qemu_pid);
    println!("QMP status:     {status:?}");
    println!("Graceful quit:  {}", summary.graceful);
    println!("Exit success:   {}", summary.exit_success);
    println!("Uptime:         {} ms", summary.uptime_ms);
    println!("Run directory:  {}", summary.logs.run_dir.display());
    println!("stdout log:     {}", summary.logs.stdout_log.display());
    println!("stderr log:     {}", summary.logs.stderr_log.display());
    println!(
        "Note: this proves QEMU process/QMP lifecycle only. It does not prove Android booted or Minecraft is supported."
    );
}
