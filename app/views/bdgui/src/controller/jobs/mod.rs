//! Background job dispatch and the per-workflow implementations.

pub(super) mod install;
pub(super) mod launch;
pub(super) mod support;

use crate::model::{Event, Job, StatusSnapshot};
use bd_home::Home;
use install::{
    create_avd_job, delete_avd_job, install_component, install_image_job, setup_all, update_avd_job,
};
use launch::{gaming_mode_job, launch_job, stop_job};
use std::sync::mpsc;
use support::{open_in_android_job, open_on_pc_job};

fn run_job(home: &Home, job: Job, tx: &mpsc::Sender<Event>) {
    match job {
        Job::RefreshStatus => {
            let _ = tx.send(Event::Status(StatusSnapshot::load(home)));
            let _ = tx.send(Event::Done);
        }
        Job::SetupAll(spec) => finish(home, tx, setup_all(home, tx, &spec)),
        Job::Install(component) => {
            finish(home, tx, install_component(home, tx, component));
        }
        Job::InstallImage(image) => finish(home, tx, install_image_job(home, tx, &image)),
        Job::Create(spec) => finish(home, tx, create_avd_job(home, tx, &spec)),
        Job::Update { name, spec } => {
            finish(home, tx, update_avd_job(home, tx, &name, &spec));
        }
        Job::Delete { name } => finish(home, tx, delete_avd_job(home, tx, &name)),
        Job::Launch {
            avd,
            repaint,
            headless,
            gpu,
            orientation,
            auto_run,
            fullscreen,
            integrated_input,
            scrcpy_quality,
            guest_memory,
            freeze_apps,
        } => launch_job(
            home,
            tx,
            &avd,
            &repaint,
            headless,
            gpu,
            &orientation,
            auto_run.as_deref(),
            fullscreen,
            integrated_input,
            scrcpy_quality,
            guest_memory,
            freeze_apps,
        ),
        Job::Stop { serial, pid } => finish(home, tx, stop_job(home, tx, &serial, pid)),
        Job::GamingMode {
            pid,
            serial,
            enabled,
        } => gaming_mode_job(home, tx, pid, &serial, enabled),
        Job::OpenInAndroid { folder, serial } => {
            finish(home, tx, open_in_android_job(home, tx, folder, &serial));
        }
        Job::OpenOnPc { folder, serial } => {
            finish(home, tx, open_on_pc_job(home, tx, folder, &serial));
        }
    }
}

fn finish(home: &Home, tx: &mpsc::Sender<Event>, result: Result<(), String>) {
    match result {
        Ok(()) => {
            let _ = tx.send(Event::Status(StatusSnapshot::load(home)));
            let _ = tx.send(Event::Done);
        }
        Err(message) => {
            let _ = tx.send(Event::Failed(message));
        }
    }
}

pub(super) fn spawn_job(home: Home, tx: mpsc::Sender<Event>, job: Job) {
    let panic_tx = tx.clone();
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_job(&home, job, &tx);
        }));
        if outcome.is_err() {
            let _ = panic_tx.send(Event::Failed(
                "The background task stopped unexpectedly; see the terminal for details."
                    .to_owned(),
            ));
        }
    });
}
