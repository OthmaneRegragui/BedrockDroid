//! Component, system-image, and AVD installation workflows.

use super::support::{ask_license, display_error, report_stage};
use crate::model::{Component, Event};
use android_adb::Adb;
use bd_home::Home;
use emulator_android::AvdSpec;
use provision::android::{AndroidImage, AndroidTag};
use provision::{
    adb as provision_adb, android as provision_android, emulator as provision_emulator,
};
use std::sync::mpsc;

pub(super) fn setup_all(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    spec: &AvdSpec,
) -> Result<(), String> {
    home.ensure_layout().map_err(display_error)?;
    ensure_adb(home, tx, false)?;
    ensure_emulator(home, tx, false)?;
    ensure_image(home, tx, spec)?;
    ensure_avd(home, tx, spec, true)?;
    report_stage(
        tx,
        format!("Setup complete: AVD `{}` is ready to launch", spec.name),
    )?;
    let _ = tx.send(Event::Log(
        "All official components are installed under the project home.".to_owned(),
    ));
    Ok(())
}

pub(super) fn install_component(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    component: Component,
) -> Result<(), String> {
    match component {
        Component::Adb => ensure_adb(home, tx, false),
        Component::Emulator => ensure_emulator(home, tx, false),
    }
}

fn ensure_adb(home: &Home, tx: &mpsc::Sender<Event>, force: bool) -> Result<(), String> {
    if !force && Adb::discover_in(&home.runtime_dir()).is_ok() {
        let _ = tx.send(Event::Log(
            "Android platform-tools are already installed.".to_owned(),
        ));
        return Ok(());
    }
    report_stage(tx, "Resolving the official platform-tools package")?;
    let plan = provision_adb::platform_tools_plan(home).map_err(display_error)?;
    ask_license(
        tx,
        &format!("Android SDK Platform-Tools license ({})", plan.license_id),
        &plan.license_text,
    )?;
    report_stage(
        tx,
        format!(
            "Downloading official platform-tools revision {} ({} MiB)",
            plan.revision,
            plan.size / (1024 * 1024)
        ),
    )?;
    let report = provision_adb::provision_adb(home, &plan, force).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Installed platform-tools revision {} at {}.",
        report.revision,
        report.adb.display()
    )));
    Ok(())
}

fn ensure_emulator(home: &Home, tx: &mpsc::Sender<Event>, force: bool) -> Result<(), String> {
    if !force && emulator_android::discover(home).is_ok() {
        let _ = tx.send(Event::Log(
            "The Android Emulator is already installed.".to_owned(),
        ));
        return Ok(());
    }
    report_stage(tx, "Resolving the official stable Android Emulator package")?;
    let plan = provision_emulator::emulator_plan(home).map_err(display_error)?;
    ask_license(
        tx,
        &format!("Android Emulator license ({})", plan.license_id),
        &plan.license_text,
    )?;
    report_stage(
        tx,
        format!(
            "Downloading Android Emulator revision {} ({} MiB)",
            plan.revision,
            plan.size / (1024 * 1024)
        ),
    )?;
    let report =
        provision_emulator::install_emulator(home, &plan, force, false).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Installed Android Emulator revision {} (version {}) at {}.",
        report.revision,
        report.version,
        report.executable.display()
    )));
    Ok(())
}

fn ensure_image(home: &Home, tx: &mpsc::Sender<Event>, spec: &AvdSpec) -> Result<(), String> {
    let tag = image_tag(spec)?;
    let installed = provision_android::list_installed(home).map_err(display_error)?;
    if installed
        .iter()
        .any(|entry| entry.api == spec.api && entry.tag == tag && entry.abi == spec.abi)
    {
        let _ = tx.send(Event::Log(format!(
            "{} API {} {} image is already installed.",
            tag.display(),
            spec.api,
            spec.abi
        )));
        return Ok(());
    }

    report_stage(
        tx,
        format!(
            "Resolving the official {} API {} system image",
            tag.display(),
            spec.api
        ),
    )?;
    let images =
        provision_android::catalog(home, Some(tag), Some(&spec.abi)).map_err(display_error)?;
    let image = images
        .into_iter()
        .find(|image| image.api == spec.api && image.tag == tag && image.abi == spec.abi)
        .ok_or_else(|| {
            format!(
                "The official catalog has no {} {} image for API `{}`. Use API 29 for the verified configuration.",
                tag.display(),
                spec.abi,
                spec.api
            )
        })?;

    ask_license(
        tx,
        &format!("{} license ({})", image.display_name, image.license_id),
        &image.license_text,
    )?;
    report_stage(
        tx,
        format!(
            "Downloading {} ({} MiB)",
            image.display_name,
            image.size / (1024 * 1024)
        ),
    )?;
    let report =
        provision_android::install_image(home, &image, false, false).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Installed {} revision {} at {}.",
        image.display_name,
        image.revision,
        report.path.display()
    )));
    Ok(())
}

pub(super) fn install_image_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    image: &AndroidImage,
) -> Result<(), String> {
    report_stage(
        tx,
        format!(
            "Preparing {} API {} {}",
            image.tag.display(),
            image.api,
            image.abi
        ),
    )?;
    ask_license(
        tx,
        &format!("{} license ({})", image.display_name, image.license_id),
        &image.license_text,
    )?;
    report_stage(
        tx,
        format!(
            "Downloading {} ({} MiB)",
            image.display_name,
            image.size / (1024 * 1024)
        ),
    )?;
    let report =
        provision_android::install_image(home, image, false, false).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Installed {} revision {} at {}.",
        image.display_name,
        image.revision,
        report.path.display()
    )));
    Ok(())
}

fn image_tag(spec: &AvdSpec) -> Result<AndroidTag, String> {
    if spec.tag == AndroidTag::GooglePlay.id() {
        Ok(AndroidTag::GooglePlay)
    } else if spec.tag == AndroidTag::GoogleApis.id() {
        Ok(AndroidTag::GoogleApis)
    } else {
        Err(format!(
            "Unsupported image tag `{}`. Choose Google Play or Google APIs.",
            spec.tag
        ))
    }
}

pub(super) fn create_avd_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    spec: &AvdSpec,
) -> Result<(), String> {
    ensure_avd(home, tx, spec, false)
}

pub(super) fn update_avd_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    name: &str,
    spec: &AvdSpec,
) -> Result<(), String> {
    report_stage(tx, format!("Saving installation `{name}`"))?;
    let avd = emulator_android::update_avd(home, name, spec).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Saved installation `{}` ({} MiB RAM, {} vCPU, {} x {}, {}, {}).",
        avd.spec.name,
        avd.spec.memory_mib,
        avd.spec.cpus,
        avd.spec.width,
        avd.spec.height,
        avd.spec.orientation,
        avd.spec.gpu.label()
    )));
    Ok(())
}

pub(super) fn delete_avd_job(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    name: &str,
) -> Result<(), String> {
    report_stage(tx, format!("Deleting installation `{name}`"))?;
    emulator_android::delete_avd(home, name).map_err(display_error)?;
    let _ = tx.send(Event::Log(format!(
        "Deleted installation `{name}` and its project-local data."
    )));
    Ok(())
}

fn ensure_avd(
    home: &Home,
    tx: &mpsc::Sender<Event>,
    spec: &AvdSpec,
    keep_existing: bool,
) -> Result<(), String> {
    let existing = emulator_android::list_avds(home)
        .map_err(display_error)?
        .iter()
        .any(|avd| avd.name == spec.name);
    if existing {
        if keep_existing {
            let _ = tx.send(Event::Log(format!(
                "AVD `{}` already exists; keeping it.",
                spec.name
            )));
            return Ok(());
        }
        return Err(format!(
            "The AVD `{}` already exists. Choose a different name.",
            spec.name
        ));
    }

    report_stage(tx, format!("Creating project-local AVD `{}`", spec.name))?;
    let avd = emulator_android::create_avd(home, spec, false).map_err(display_error)?;
    let _ = tx.send(Event::AvdCreated(avd.spec.name.clone()));
    let _ = tx.send(Event::Log(format!(
        "AVD `{}` uses {} and lives at {}.",
        avd.spec.name,
        avd.image.display(),
        avd.directory.display()
    )));
    Ok(())
}
