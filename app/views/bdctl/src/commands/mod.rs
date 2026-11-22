//! CLI command dispatch and feature handlers.

use crate::cli::{AdbCommand, Command, QemuCommand, VmCommand};
use anyhow::Result;
use bd_home::Home;

pub(crate) mod adb;
pub(crate) mod android;
pub(crate) mod diagnostics;
pub(crate) mod emulator;
pub(crate) mod format;
pub(crate) mod image;
pub(crate) mod runtime;
pub(crate) mod vm;

use self::adb::{adb_info, adb_probe, adb_wait};
use self::android::android;
use self::diagnostics::{doctor, qemu_probe};
use self::emulator::emulator;
use self::image::image;
use self::runtime::runtime;
use self::vm::{VmSmokeOptions, vm_smoke};

pub(crate) async fn run(command: Command, home: &Home) -> Result<()> {
    match command {
        Command::Doctor { json } => doctor(home, json).await,
        Command::Qemu {
            command: QemuCommand::Probe { json },
        } => qemu_probe(home, json),
        Command::Vm {
            command:
                VmCommand::Smoke {
                    image,
                    format,
                    accel,
                    memory_mib,
                    cpus,
                    display,
                    hold_secs,
                    run_dir,
                    json,
                },
        } => {
            vm_smoke(
                home,
                VmSmokeOptions {
                    image,
                    format,
                    accel,
                    memory_mib,
                    cpus,
                    display,
                    hold_secs,
                    run_dir,
                    json,
                },
            )
            .await
        }
        Command::Adb {
            command: AdbCommand::Probe { json },
        } => adb_probe(home, json).await,
        Command::Adb {
            command: AdbCommand::Info { serial, json },
        } => adb_info(home, &serial, json).await,
        Command::Adb {
            command:
                AdbCommand::Wait {
                    serial,
                    timeout_secs,
                    json,
                },
        } => adb_wait(home, &serial, timeout_secs, json).await,
        Command::Runtime { command } => runtime(home, command).await,
        Command::Image { command } => image(home, command),
        Command::Android { command } => android(home, command),
        Command::Emulator { command } => emulator(home, command).await,
    }
}
