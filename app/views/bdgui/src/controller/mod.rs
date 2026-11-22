//! Controller: launcher workflows, background jobs, and event handling.
//!
//! The controller owns every operation that changes the model. The view calls
//! into these methods; nothing here draws.

mod jobs;

use crate::model::{
    BedrockGui, Component, Config, EditState, Event, InstalledImage, Job, LaunchTarget,
    LauncherSettings, Page, RunPhase, StatusSnapshot,
};
use android_adb::Adb;
use bd_home::Home;
use emulator_android::{AvdSummary, GamingHotkey};
use provision::android as provision_android;
use provision::android::{AndroidImage, AndroidTag};
use std::sync::mpsc;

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
    pub(crate) fn new(home: Home) -> Self {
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
        Self {
            home,
            config: Config::default(),
            settings,
            status,
            page: Page::Play,
            selected_avd,
            vm_usage: Vec::new(),
            usage_monitor: emulator_android::UsageMonitor::new(),
            creating: false,
            edit: None,
            delete_confirm: None,
            log,
            busy: None,
            catalog: None,
            catalog_choice: None,
            catalog_error: None,
            catalog_loading: false,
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
        }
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

    pub(crate) fn refresh(&mut self) {
        self.status = StatusSnapshot::load(&self.home);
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

    /// Refresh per-VM RAM/CPU usage while a session is live.
    ///
    /// Sampling walks all of `/proc`, so with no emulator running there is
    /// nothing to report and the scan is skipped entirely. This also clears
    /// stale readings when a session ends.
    pub(crate) fn refresh_usage(&mut self) {
        if self.run_avd.is_none() && self.run_pid.is_none() {
            if !self.vm_usage.is_empty() {
                self.vm_usage.clear();
            }
            return;
        }
        let known = match (&self.run_avd, self.run_pid) {
            (Some(avd), Some(pid)) => Some((avd.as_str(), pid)),
            _ => None,
        };
        self.usage_monitor.refresh(known);
        self.vm_usage = self.usage_monitor.take_samples();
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
        let integrated_input = self.settings.input_integration && !self.config.headless;
        self.run_integrated = integrated_input;
        self.run_input_details.clear();
        if integrated_input {
            self.run_input_details.push_str("scrcpy UHID (starting)");
        }
        self.run_details.clear();
        self.start_job(
            "Starting Android Emulator",
            Job::Launch {
                avd: avd_name,
                headless: self.config.headless,
                gpu,
                orientation,
                auto_run,
                fullscreen: self.settings.fullscreen,
                integrated_input,
                scrcpy_quality: self.settings.scrcpy_quality,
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
        // Dropping the watcher releases the key grabs; ungrab the pointer too.
        self.hotkeys = None;
        emulator_android::release_pointer_capture();
    }

    pub(crate) fn stop_for_exit(&mut self) {
        let Some(serial) = self.run_serial.take() else {
            return;
        };
        let pid = self.run_pid;
        let Ok(adb) = emulator_android::isolated_adb(&self.home) else {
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
    }

    pub(crate) fn save_settings(&mut self) {
        if let Err(error) = self.settings.save(&self.home) {
            self.push_log(format!("Could not save launcher settings: {error}"));
        }
    }
}
