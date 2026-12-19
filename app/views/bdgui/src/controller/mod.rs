//! Controller: launcher workflows, background jobs, and event handling.
//!
//! The controller owns every operation that changes the model. The view calls
//! into these methods; nothing here draws.

mod jobs;

use crate::model::{
    BedrockGui, Component, Config, EditState, Event, InstalledImage, Job, LaunchTarget,
    LauncherSettings, Page, RunPhase, SettingsTab, StatusSnapshot, UpdateStatus,
};
use crate::update;
use android_adb::Adb;
use bd_home::Home;
use eframe::egui;
use emulator_android::{AvdSummary, GamingHotkey};
use provision::android as provision_android;
use provision::android::{AndroidImage, AndroidTag};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use jobs::spawn_job;

const MAX_LOG_LINES: usize = 400;

impl StatusSnapshot {
    pub(crate) fn load(home: &Home) -> Self {
        let adb = Adb::discover_in(&home.runtime_dir()).is_ok();
        let (emulator, emulator_revision) = match emulator_android::discover(home) {
            Ok(installation) => (
                true,
                installation
                    .manifest
                    .as_ref()
                    .map(|manifest| manifest.revision.clone()),
            ),
            Err(_) => (false, None),
        };
        let (images, images_error) = match provision_android::list_installed(home) {
            Ok(entries) => (
                entries
                    .into_iter()
                    .map(|entry| InstalledImage {
                        api: entry.api,
                        tag: entry.tag,
                        abi: entry.abi,
                        revision: entry.revision,
                    })
                    .collect(),
                None,
            ),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let avds = emulator_android::list_avds(home).unwrap_or_default();
        let scrcpy_major = emulator_android::find_scrcpy_in(home)
            .ok()
            .map(|found| found.major);
        Self {
            adb,
            emulator,
            emulator_revision,
            images,
            images_error,
            avds,
            scrcpy_major,
        }
    }
}

impl BedrockGui {
    pub(crate) fn new(home: Home, repaint: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = StatusSnapshot::load(&home);
        let (settings, settings_error) = match LauncherSettings::load(&home) {
            Ok(settings) => (settings, None),
            Err(error) => (LauncherSettings::default(), Some(error)),
        };
        let selected_avd = status
            .avds
            .first()
            .map_or_else(String::new, |avd| avd.name.clone());
        let mut log = vec![
            "BedrockDroid is ready. All downloads and AVDs stay in the project home.".to_owned(),
        ];
        if let Some(error) = settings_error {
            log.push(format!(
                "Could not read launcher settings: {error}. Using defaults."
            ));
        }
        let logo = repaint.load_texture(
            "bedrockdroid-logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [crate::LOGO_SIZE as usize; 2],
                crate::LOGO_RGBA,
            ),
            egui::TextureOptions::NEAREST,
        );
        let mut gui = Self {
            repaint,
            logo,
            home,
            config: Config::default(),
            settings,
            status,
            page: Page::Play,
            settings_tab: SettingsTab::Components,
            selected_avd,
            vm_usage: Vec::new(),
            usage_rx: None,
            usage_stop: None,
            creating: false,
            edit: None,
            delete_confirm: None,
            log,
            busy: None,
            catalog: None,
            catalog_choice: None,
            catalog_error: None,
            catalog_loading: false,
            update_status: UpdateStatus::Idle,
            update_prompt_open: false,
            license: None,
            run_phase: RunPhase::Idle,
            run_avd: None,
            run_serial: None,
            run_pid: None,
            run_headless: false,
            run_integrated: false,
            run_input_details: String::new(),
            gaming: false,
            gaming_pending: false,
            hotkeys: None,
            run_details: String::new(),
            tx,
            rx,
        };
        if gui.settings.check_updates_on_start {
            gui.start_update_check(false);
        }
        gui
    }

    pub(crate) fn selected_summary(&self) -> Option<&AvdSummary> {
        self.status
            .avds
            .iter()
            .find(|avd| avd.name == self.selected_avd)
    }

    pub(crate) fn open_edit(&mut self, name: &str) {
        if self.run_avd.as_deref() == Some(name) {
            self.push_log("Stop the emulator before editing this installation.");
            return;
        }
        let Some(avd) = self.status.avds.iter().find(|avd| avd.name == name) else {
            self.push_log(format!("Installation `{name}` was not found."));
            return;
        };
        self.edit = Some(EditState::from_summary(avd));
    }

    pub(crate) fn request_delete(&mut self, name: &str) {
        if self.run_avd.as_deref() == Some(name) {
            self.push_log("Stop the emulator before deleting this installation.");
            return;
        }
        self.delete_confirm = Some(name.to_owned());
    }

    /// Start sampling per-VM RAM/CPU usage on a background thread.
    ///
    /// Walking `/proc` can take tens of milliseconds when the host is busy, so
    /// it must never run on the UI thread. The sampler only sends on fresh
    /// samples, which also stops the live-usage labels from blinking on every
    /// repaint that falls between 1 Hz samples.
    fn start_usage_sampler(&mut self, avd: String, pid: u32) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let repaint = self.repaint.clone();
        self.usage_stop = Some(Arc::clone(&stop));
        self.usage_rx = Some(rx);
        std::thread::spawn(move || {
            let mut monitor = emulator_android::UsageMonitor::new();
            while !stop.load(Ordering::SeqCst) {
                if monitor.refresh(Some((&avd, pid))) {
                    let samples = monitor.take_samples();
                    if tx.send(samples).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
                // Wake at 10 Hz, but `refresh` throttles the actual scan to 1 Hz.
                // The short interval keeps shutdown responsive.
                for _ in 0..10 {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }

    /// Stop the background sampler and clear stale readings.
    fn stop_usage_sampler(&mut self) {
        if let Some(stop) = self.usage_stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.usage_rx = None;
        self.vm_usage.clear();
    }

    pub(crate) fn push_log(&mut self, message: impl Into<String>) {
        self.log.push(message.into());
        if self.log.len() > MAX_LOG_LINES {
            self.log.drain(0..self.log.len() - MAX_LOG_LINES);
        }
    }

    /// Apply queued background events.
    ///
    /// Returns whether anything changed so the caller can request a repaint
    /// immediately instead of waiting for the next polling tick.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn poll_events(&mut self) -> bool {
        let mut changed = false;
        // Drain background usage samples first. Only fresh 1 Hz samples arrive,
        // so the live-usage labels stay stable between updates.
        if let Some(rx) = &self.usage_rx {
            while let Ok(samples) = rx.try_recv() {
                self.vm_usage = samples;
                changed = true;
            }
        }
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            match event {
                Event::Stage(stage) => self.busy = Some(stage),
                Event::Log(message) => self.push_log(message),
                Event::License(dialog) => self.license = Some(dialog),
                Event::Status(status) => {
                    self.status = status;
                    if self
                        .status
                        .avds
                        .iter()
                        .all(|avd| avd.name != self.selected_avd)
                    {
                        self.selected_avd = self
                            .status
                            .avds
                            .first()
                            .map_or_else(String::new, |avd| avd.name.clone());
                    }
                }
                Event::CatalogLoaded(images) => {
                    self.catalog_loading = false;
                    self.catalog_error = None;
                    self.catalog_choice = (!images.is_empty()).then_some(0);
                    let count = images.len();
                    self.catalog = Some(images);
                    self.push_log(format!(
                        "Loaded {count} official Google Play system image(s)."
                    ));
                }
                Event::CatalogFailed(message) => {
                    self.catalog_loading = false;
                    self.catalog_error = Some(message.clone());
                    self.push_log(format!(
                        "Could not load the Google Play system image catalog: {message}"
                    ));
                }
                Event::UpdateChecked { result, manual } => match result {
                    Ok(release) => {
                        if update::is_newer(&release) {
                            let ignored = self.settings.ignored_update_version.as_deref()
                                == Some(release.tag.as_str());
                            if ignored && !manual {
                                self.update_status = UpdateStatus::Ignored(release);
                            } else {
                                self.push_log(format!(
                                    "Update available on GitHub: {}",
                                    release.tag
                                ));
                                self.update_status = UpdateStatus::Available(release);
                                self.update_prompt_open = true;
                            }
                        } else {
                            self.push_log(format!(
                                "BedrockDroid v{} is up to date (latest release {}).",
                                env!("CARGO_PKG_VERSION"),
                                release.tag
                            ));
                            self.update_status = UpdateStatus::UpToDate {
                                latest: release.tag,
                            };
                        }
                    }
                    Err(message) => {
                        self.push_log(format!("Update check failed: {message}"));
                        self.update_status = UpdateStatus::Failed(message);
                    }
                },
                Event::AvdCreated(name) => {
                    self.selected_avd.clone_from(&name);
                    self.creating = false;
                    self.push_log(format!("Created project-local AVD `{name}`."));
                    // The job sends a fresh Event::Status after this event;
                    // reloading here would scan the whole home twice.
                }
                Event::Started {
                    serial,
                    log_dir,
                    pid,
                } => {
                    self.busy = Some("Waiting for Android boot".to_owned());
                    self.run_phase = RunPhase::Booting;
                    self.run_serial = Some(serial.clone());
                    self.run_pid = Some(pid);
                    self.run_details.clear();
                    if let Some(avd) = self.run_avd.clone() {
                        self.start_usage_sampler(avd, pid);
                    }
                    self.push_log(format!(
                        "Emulator started as {serial}. Logs: {}",
                        log_dir.display()
                    ));
                }
                Event::Booted { details } => {
                    self.busy = None;
                    self.run_phase = RunPhase::Running;
                    self.run_details.clone_from(&details);
                    self.push_log(format!("Android boot completed: {details}"));
                }
                Event::GamingHotkey(hotkey) => match hotkey {
                    GamingHotkey::Toggle => self.start_gaming_mode(!self.gaming),
                    GamingHotkey::Exit => {
                        if self.gaming {
                            self.start_gaming_mode(false);
                        }
                    }
                },
                Event::HotkeysReady(watcher) => {
                    watcher.set_escape_enabled(self.gaming);
                    self.hotkeys = Some(watcher);
                    self.push_log("Gaming hotkeys ready: F11 toggles, Escape exits.");
                }
                Event::InputReady { details } => {
                    self.run_integrated = true;
                    self.run_input_details.clone_from(&details);
                    self.push_log(format!(
                        "Automatic input integration active: {details}. No manual gaming-mode \
                         capture is needed."
                    ));
                }
                Event::InputUnavailable { reason } => {
                    self.run_integrated = false;
                    self.run_input_details.clear();
                    self.push_log(format!(
                        "Automatic input integration is unavailable: {reason}. Falling back to \
                         the emulator window; install scrcpy 3 or newer for UHID mouse, keyboard, \
                         and gamepad input."
                    ));
                }
                Event::GamingMode { enabled, result } => {
                    self.gaming_pending = false;
                    match result {
                        Ok(state) => {
                            self.gaming = enabled;
                            if let Some(watcher) = &self.hotkeys {
                                watcher.set_escape_enabled(enabled);
                            }
                            self.push_log(format!(
                                "Gaming mode {}: pointer captured {}, Android bar override {}.",
                                if enabled { "on" } else { "off" },
                                if state.pointer_captured { "on" } else { "off" },
                                if state.guest_applied {
                                    "applied"
                                } else {
                                    "not applied"
                                }
                            ));
                            if !state.guest_applied {
                                self.push_log(if enabled {
                                    "The Android system bars could not be hidden; see the \
                                     gaming-mode warning below."
                                } else {
                                    "The Android system bars could not be restored; see the \
                                     gaming-mode warning below."
                                });
                            }
                            for warning in state.warnings {
                                self.push_log(format!("Gaming mode warning: {warning}"));
                            }
                        }
                        Err(error) => {
                            self.push_log(format!("Could not change gaming mode: {error}"));
                        }
                    }
                }
                Event::Stopped { success, details } => {
                    let intentional_stop = self.run_phase == RunPhase::Stopping;
                    self.busy = None;
                    self.run_phase = RunPhase::Idle;
                    self.run_avd = None;
                    self.run_serial = None;
                    self.run_pid = None;
                    self.run_headless = false;
                    self.run_integrated = false;
                    self.run_input_details.clear();
                    self.stop_usage_sampler();
                    self.clear_gaming_state();
                    self.run_details.clear();
                    self.push_log(details);
                    if !success && !intentional_stop {
                        self.push_log("The emulator did not exit successfully.");
                    }
                }
                Event::Done => {
                    self.busy = None;
                }
                Event::Failed(message) => {
                    self.busy = None;
                    if matches!(self.run_phase, RunPhase::Starting | RunPhase::Booting) {
                        self.run_phase = RunPhase::Idle;
                        self.run_avd = None;
                        self.run_serial = None;
                        self.run_pid = None;
                        self.run_headless = false;
                        self.run_integrated = false;
                        self.run_input_details.clear();
                        self.stop_usage_sampler();
                        self.clear_gaming_state();
                        self.run_details.clear();
                    } else if self.run_phase == RunPhase::Stopping {
                        self.run_phase = RunPhase::Running;
                    }
                    self.push_log(format!("Error: {message}"));
                }
            }
        }
        changed
    }

    pub(crate) fn start_job(&mut self, label: &str, job: Job) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.to_owned());
        self.push_log(label);
        spawn_job(self.home.clone(), self.tx.clone(), job);
    }

    pub(crate) fn start_setup_all(&mut self) {
        let spec = self.config.spec(self.settings.gpu);
        self.start_job("Setting up BedrockDroid", Job::SetupAll(spec));
    }

    pub(crate) fn start_install(&mut self, component: Component) {
        self.start_job(
            &format!("Installing {}", component.label()),
            Job::Install(component),
        );
    }

    pub(crate) fn start_install_image(&mut self, image: AndroidImage) {
        self.start_job(
            &format!("Downloading {}", image.display_name),
            Job::InstallImage(image),
        );
    }

    pub(crate) fn load_catalog(&mut self) {
        if self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_error = None;
        let home = self.home.clone();
        let tx = self.tx.clone();
        let panic_tx = tx.clone();
        std::thread::spawn(move || {
            // Match spawn_job's panic guard: without it a panic would leave
            // catalog_loading true and the spinner repainting forever.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let abi = provision::host_android_abi().unwrap_or("x86_64");
                match provision_android::catalog(&home, Some(AndroidTag::GooglePlay), Some(abi)) {
                    Ok(images) => {
                        let _ = tx.send(Event::CatalogLoaded(images));
                    }
                    Err(error) => {
                        let _ = tx.send(Event::CatalogFailed(error.to_string()));
                    }
                }
            }));
            if outcome.is_err() {
                let _ = panic_tx.send(Event::CatalogFailed(
                    "The catalog request stopped unexpectedly; see the terminal for details."
                        .to_owned(),
                ));
            }
        });
    }

    pub(crate) fn sync_config_image(&mut self) {
        if self.status.images.is_empty() {
            return;
        }
        let selected_is_installed = {
            let config = &self.config;
            self.status
                .images
                .iter()
                .any(|image| image.matches(&config.api, config.tag, &config.abi))
        };
        if selected_is_installed {
            return;
        }
        if let Some(image) = self.status.images.first() {
            self.config.api.clone_from(&image.api);
            self.config.tag = image.tag;
            self.config.abi.clone_from(&image.abi);
        }
    }

    pub(crate) fn name_taken(&self) -> bool {
        let name = self.config.name.trim();
        !name.is_empty() && self.status.avds.iter().any(|avd| avd.name == name)
    }

    pub(crate) fn start_create(&mut self) {
        if self.name_taken() {
            self.push_log(format!(
                "An installation named `{}` already exists. Choose a different name.",
                self.config.name.trim()
            ));
            return;
        }
        let spec = self.config.spec(self.settings.gpu);
        self.start_job("Creating project-local AVD", Job::Create(spec));
    }

    pub(crate) fn start_launch(&mut self, target: LaunchTarget) {
        if self.selected_avd.is_empty() || self.selected_summary().is_none() {
            self.push_log("Select or create an AVD before launching.");
            return;
        }
        self.save_settings();
        let Some(avd) = self.selected_summary() else {
            return;
        };
        let avd_name = avd.name.clone();
        let orientation = avd
            .orientation
            .clone()
            .unwrap_or_else(|| "portrait".to_owned());
        let gpu = self.settings.gpu;
        let auto_run = match target {
            LaunchTarget::Minecraft => Some(emulator_android::MINECRAFT_PACKAGE.to_owned()),
            LaunchTarget::Android => None,
        };

        self.run_phase = RunPhase::Starting;
        self.run_avd = Some(avd_name.clone());
        self.run_headless = self.config.headless;
        let integrated_input = self.settings.use_scrcpy && !self.config.headless;
        self.run_integrated = integrated_input;
        self.run_input_details.clear();
        if integrated_input {
            self.run_input_details.push_str("scrcpy UHID (starting)");
        } else if !self.config.headless {
            self.run_input_details
                .push_str("emulator window (keyboard only; mouse maps to touch)");
        }
        self.run_details.clear();
        self.start_job(
            "Starting Android Emulator",
            Job::Launch {
                avd: avd_name,
                repaint: self.repaint.clone(),
                headless: self.config.headless,
                gpu,
                orientation,
                auto_run,
                fullscreen: self.settings.fullscreen,
                integrated_input,
                scrcpy_quality: self.settings.scrcpy_quality,
                guest_memory: self.settings.guest_memory,
                freeze_apps: self.settings.freeze_apps,
            },
        );
    }

    pub(crate) fn launch_avd(&mut self, name: &str, target: LaunchTarget) {
        if self.run_phase != RunPhase::Idle {
            self.push_log("An emulator is already running. Stop it first.");
            return;
        }
        name.clone_into(&mut self.selected_avd);
        self.start_launch(target);
    }

    pub(crate) fn start_update(&mut self, edit: &EditState) {
        let name = edit.name.clone();
        self.start_job(
            &format!("Saving installation `{name}`"),
            Job::Update {
                name,
                spec: edit.spec(),
            },
        );
    }

    pub(crate) fn start_delete(&mut self, name: String) {
        self.start_job(
            &format!("Deleting installation `{name}`"),
            Job::Delete { name },
        );
    }

    pub(crate) fn start_stop(&mut self) {
        let Some(serial) = self.run_serial.clone() else {
            return;
        };
        self.run_phase = RunPhase::Stopping;
        self.busy = Some("Stopping Android Emulator".to_owned());
        // Stop is deliberately not routed through start_job: the launch job is
        // still running and waiting for the emulator process to exit.
        spawn_job(
            self.home.clone(),
            self.tx.clone(),
            Job::Stop {
                serial,
                pid: self.run_pid,
            },
        );
    }

    /// Sync the staged PC folder into the guest and open it in Android.
    pub(crate) fn start_open_in_android(&mut self, folder: emulator_android::GuestFolder) {
        let Some(serial) = self.run_serial.clone() else {
            self.push_log("Start Android before opening a shared folder.");
            return;
        };
        self.start_job(
            &format!("Open {} in Android", folder.label()),
            Job::OpenInAndroid { folder, serial },
        );
    }

    /// Sync the guest folder into the staged PC folder and open it on the PC.
    pub(crate) fn start_open_on_pc(&mut self, folder: emulator_android::GuestFolder) {
        let Some(serial) = self.run_serial.clone() else {
            self.push_log("Start Android before opening a shared folder.");
            return;
        };
        self.start_job(
            &format!("Open {} on PC", folder.label()),
            Job::OpenOnPc { folder, serial },
        );
    }

    /// Enter or leave gaming mode. Called by the F11/Escape hotkeys and by the
    /// Play panel button; the work runs on a background job because it waits on
    /// the emulator window and the guest ADB connection.
    pub(crate) fn start_gaming_mode(&mut self, enabled: bool) {
        if self.gaming_pending || enabled == self.gaming {
            return;
        }
        if self.run_headless {
            self.push_log("Gaming mode is unavailable while the emulator is headless.");
            return;
        }
        if self.run_integrated {
            self.push_log(
                "Automatic input integration manages the pointer and system bars; gaming mode \
                 is not needed.",
            );
            return;
        }
        let (Some(pid), Some(serial)) = (self.run_pid, self.run_serial.clone()) else {
            self.push_log("Start the emulator before using gaming mode.");
            return;
        };
        self.gaming_pending = true;
        self.push_log(format!(
            "{} gaming mode...",
            if enabled { "Entering" } else { "Leaving" }
        ));
        spawn_job(
            self.home.clone(),
            self.tx.clone(),
            Job::GamingMode {
                pid,
                serial,
                enabled,
            },
        );
    }

    fn clear_gaming_state(&mut self) {
        self.gaming = false;
        self.gaming_pending = false;
        // Dropping the watcher joins its thread (~250 ms poll timeout plus X11
        // round trips). Move that to a background thread so the UI never stalls.
        let hotkeys = self.hotkeys.take();
        std::thread::spawn(move || {
            drop(hotkeys);
            emulator_android::release_pointer_capture();
        });
    }

    pub(crate) fn stop_for_exit(&mut self) {
        let Some(serial) = self.run_serial.take() else {
            return;
        };
        self.stop_usage_sampler();
        let hotkeys = self.hotkeys.take();
        let pid = self.run_pid;
        let home = self.home.clone();
        // Shutdown can block for up to the 15 s ADB command timeout, and the
        // hotkey watcher join takes another ~250 ms. Do both on a background
        // thread so closing the window never freezes the UI.
        std::thread::spawn(move || {
            drop(hotkeys);
            let Ok(adb) = emulator_android::isolated_adb(&home) else {
                if let Some(pid) = pid {
                    let _ = emulator_android::terminate_process(pid);
                }
                return;
            };
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            if runtime.block_on(adb.kill_emulator(&serial)).is_err()
                && let Some(pid) = pid
            {
                let _ = emulator_android::terminate_process(pid);
            }
        });
    }

    pub(crate) fn start_update_check(&mut self, manual: bool) {
        if matches!(self.update_status, UpdateStatus::Checking) {
            return;
        }
        self.update_prompt_open = false;
        self.update_status = UpdateStatus::Checking;
        if manual {
            self.push_log("Checking GitHub for a newer BedrockDroid release...");
        }
        let tx = self.tx.clone();
        let panic_tx = tx.clone();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let result = update::fetch_latest_release();
                let _ = tx.send(Event::UpdateChecked { result, manual });
            }));
            if outcome.is_err() {
                let _ = panic_tx.send(Event::UpdateChecked {
                    result: Err(
                        "The update check stopped unexpectedly; see the terminal for details."
                            .to_owned(),
                    ),
                    manual,
                });
            }
        });
    }

    pub(crate) fn ignore_update(&mut self) {
        let release = match &self.update_status {
            UpdateStatus::Available(release) => release.clone(),
            _ => return,
        };
        self.settings.ignored_update_version = Some(release.tag.clone());
        self.save_settings();
        self.push_log(format!(
            "Ignored update {}. Startup checks will not prompt for it again.",
            release.tag
        ));
        self.update_status = UpdateStatus::Ignored(release);
        self.update_prompt_open = false;
    }

    pub(crate) fn open_update_download(&mut self) {
        let (tag, url) = match &self.update_status {
            UpdateStatus::Available(release) | UpdateStatus::Ignored(release) => {
                (release.tag.clone(), release.url.clone())
            }
            _ => return,
        };
        match update::open_url(&url) {
            Ok(()) => {
                self.update_prompt_open = false;
                self.push_log(format!("Opened the download page for {tag}: {url}"));
            }
            Err(error) => self.push_log(error),
        }
    }

    pub(crate) fn open_releases_page(&mut self) {
        match update::open_url(update::RELEASES_PAGE) {
            Ok(()) => self.push_log(format!(
                "Opened the BedrockDroid releases page: {}",
                update::RELEASES_PAGE
            )),
            Err(error) => self.push_log(error),
        }
    }

    pub(crate) fn show_update_prompt(&mut self) {
        if matches!(self.update_status, UpdateStatus::Available(_)) {
            self.update_prompt_open = true;
        }
    }

    pub(crate) fn clear_ignored_update(&mut self) {
        self.settings.ignored_update_version = None;
        self.save_settings();
        if let UpdateStatus::Ignored(release) = &self.update_status {
            let release = release.clone();
            let tag = release.tag.clone();
            self.update_status = UpdateStatus::Available(release);
            self.update_prompt_open = true;
            self.push_log(format!("Version {tag} will be offered again."));
        }
    }

    pub(crate) fn save_settings(&mut self) {
        if let Err(error) = self.settings.save(&self.home) {
            self.push_log(format!("Could not save launcher settings: {error}"));
        }
    }
}
