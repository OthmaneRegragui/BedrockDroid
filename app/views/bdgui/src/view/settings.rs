//! Settings page: component setup, launcher preferences, and image catalog.

use super::theme::{DANGER, MUTED, OK, TEXT, WARNING, card, section_heading};
use super::widgets::{badge, component_row, primary_button, tab_button};
use crate::model::{BedrockGui, Component, SettingsTab, UpdateStatus};
use eframe::egui;
use emulator_android::{GpuMode, GuestMemory, ScrcpyQuality};
use provision::android::AndroidImage;

impl BedrockGui {
    fn draw_components(&mut self, ui: &mut egui::Ui) {
        let adb = self.status.adb;
        let emulator = self.status.emulator;
        let image_count = self.status.images.len();
        let image_ready = image_count > 0;
        let image_detail = if image_count == 0 {
            "None installed".to_owned()
        } else {
            format!("{image_count} installed")
        };
        let emulator_revision = self.status.emulator_revision.clone();
        let busy = self.busy.is_some() || self.catalog_loading;

        card(ui, |ui| {
            section_heading(
                ui,
                "Official components",
                "Downloaded from Google only after you accept each license.",
            );
            ui.add_space(6.0);
            component_row(
                ui,
                "Android platform-tools (ADB)",
                adb,
                None,
                (!adb && !busy).then_some(Component::Adb),
                |component| self.start_install(component),
            );
            component_row(
                ui,
                "Android Emulator",
                emulator,
                emulator_revision.as_deref(),
                (!emulator && !busy).then_some(Component::Emulator),
                |component| self.start_install(component),
            );
            component_row(
                ui,
                "Android system images",
                image_ready,
                Some(&image_detail),
                None,
                |_| {},
            );
            ui.horizontal(|ui| {
                let (status, color) = match self.status.scrcpy_major {
                    Some(3..) => ("Ready", OK),
                    Some(_) => ("Mouse + keyboard only", WARNING),
                    None => ("Downloads on Play", MUTED),
                };
                badge(ui, status, color);
                ui.label(egui::RichText::new("scrcpy input bridge").color(TEXT));
                let detail = match self.status.scrcpy_major {
                    Some(major) => format!("scrcpy {major}.x in the project runtime or on PATH"),
                    None => "scrcpy is downloaded automatically on first Play".to_owned(),
                };
                ui.label(egui::RichText::new(detail).small().color(MUTED));
            });

            ui.add_space(10.0);
            let setup_label = if self.status.all_ready() {
                "All components installed"
            } else {
                "Download and set up everything"
            };
            if ui
                .add_enabled(
                    !busy && !self.status.all_ready(),
                    primary_button(setup_label),
                )
                .clicked()
            {
                self.start_setup_all();
            }
        });
    }

    pub(super) fn draw_settings_page(&mut self, ui: &mut egui::Ui) {
        if self.catalog.is_none() && self.catalog_error.is_none() && !self.catalog_loading {
            self.load_catalog();
        }
        ui.horizontal_wrapped(|ui| {
            for tab in SettingsTab::ALL {
                if tab_button(ui, tab.label(), self.settings_tab == tab).clicked() {
                    self.settings_tab = tab;
                }
            }
        });
        ui.add_space(12.0);
        match self.settings_tab {
            SettingsTab::Components => self.draw_components(ui),
            SettingsTab::Emulator => self.draw_launcher_settings(ui),
            SettingsTab::Updates => self.draw_update_settings(ui),
            SettingsTab::Images => self.draw_system_images(ui),
            SettingsTab::Project => self.draw_project_home(ui),
        }
    }

    fn draw_project_home(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            section_heading(
                ui,
                "Project home",
                "Every download, AVD, and log stays inside this directory.",
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(self.home.root().display().to_string())
                    .monospace()
                    .small()
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Existing Android Studio SDK, AVD, and ADB installations are never selected or modified.",
                )
                .small()
                .color(MUTED),
            );
        });
    }

    #[allow(clippy::too_many_lines)]
    fn draw_update_settings(&mut self, ui: &mut egui::Ui) {
        let checking = matches!(self.update_status, UpdateStatus::Checking);
        let mut auto_check = self.settings.check_updates_on_start;
        let mut check_now = false;
        let mut open_releases = false;
        let mut open_download = false;
        let mut show_prompt = false;
        let mut stop_ignoring = false;

        card(ui, |ui| {
            section_heading(
                ui,
                "Launcher updates",
                "Checks the official GitHub releases for a newer BedrockDroid.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Installed version v{}",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .color(TEXT),
                );
                let (label, color) = match &self.update_status {
                    UpdateStatus::Idle => ("Not checked", MUTED),
                    UpdateStatus::Checking => ("Checking", WARNING),
                    UpdateStatus::UpToDate { .. } => ("Up to date", OK),
                    UpdateStatus::Available(_) => ("Update available", WARNING),
                    UpdateStatus::Ignored(_) => ("Ignored", MUTED),
                    UpdateStatus::Failed(_) => ("Check failed", DANGER),
                };
                badge(ui, label, color);
            });
            ui.add_space(2.0);
            match &self.update_status {
                UpdateStatus::Idle => {
                    ui.label(
                        egui::RichText::new(
                            "Run a check to compare this build with the latest GitHub release.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }
                UpdateStatus::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new("Contacting GitHub...")
                                .small()
                                .color(WARNING),
                        );
                    });
                }
                UpdateStatus::UpToDate { latest } => {
                    ui.label(
                        egui::RichText::new(format!("The latest GitHub release is {latest}."))
                            .small()
                            .color(MUTED),
                    );
                }
                UpdateStatus::Available(release) => {
                    ui.label(
                        egui::RichText::new(format!(
                            "Version {} is available on GitHub.",
                            release.tag
                        ))
                        .color(TEXT),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("Download from GitHub")).clicked() {
                            open_download = true;
                        }
                        if !self.update_prompt_open && ui.button("Show update prompt").clicked() {
                            show_prompt = true;
                        }
                    });
                }
                UpdateStatus::Ignored(release) => {
                    ui.label(
                        egui::RichText::new(format!(
                            "Version {} is available but ignored; startup checks will not prompt for it.",
                            release.tag
                        ))
                        .small()
                        .color(MUTED),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Download from GitHub").clicked() {
                            open_download = true;
                        }
                        if ui.button("Stop ignoring").clicked() {
                            stop_ignoring = true;
                        }
                    });
                }
                UpdateStatus::Failed(message) => {
                    ui.label(
                        egui::RichText::new(format!("Could not check for updates: {message}"))
                            .small()
                            .color(DANGER),
                    );
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!checking, egui::Button::new("Check now"))
                    .clicked()
                {
                    check_now = true;
                }
                if ui.button("Open releases page").clicked() {
                    open_releases = true;
                }
            });
            ui.add_space(4.0);
            ui.checkbox(
                &mut auto_check,
                "Check GitHub for updates when BedrockDroid starts",
            );
        });

        if auto_check != self.settings.check_updates_on_start {
            self.settings.check_updates_on_start = auto_check;
            self.save_settings();
        }
        if check_now {
            self.start_update_check(true);
        }
        if open_releases {
            self.open_releases_page();
        }
        if open_download {
            self.open_update_download();
        }
        if show_prompt {
            self.show_update_prompt();
        }
        if stop_ignoring {
            self.clear_ignored_update();
        }
    }

    #[allow(clippy::too_many_lines)]
    fn draw_launcher_settings(&mut self, ui: &mut egui::Ui) {
        let mut gpu_changed = false;
        let mut fullscreen_changed = false;
        let mut input_changed = false;
        let mut quality_changed = false;
        let mut memory_changed = false;
        let mut commit = false;
        let selected_gpu = self.settings.gpu;
        let selected_quality = self.settings.scrcpy_quality;
        let selected_memory = self.settings.guest_memory;

        card(ui, |ui| {
            section_heading(
                ui,
                "Emulator graphics",
                "The renderer applies to every launch. Play always starts Minecraft.",
            );
            ui.add_space(6.0);
            egui::Grid::new("launcher-settings-grid")
                .num_columns(2)
                .spacing([18.0, 9.0])
                .show(ui, |ui| {
                    ui.label("Graphics renderer");
                    egui::ComboBox::from_id_salt("launcher-gpu")
                        .width(320.0)
                        .selected_text(selected_gpu.label())
                        .show_ui(ui, |ui| {
                            for mode in GpuMode::ALL {
                                if ui
                                    .selectable_value(&mut self.settings.gpu, mode, mode.label())
                                    .changed()
                                {
                                    gpu_changed = true;
                                }
                            }
                        });
                    ui.end_row();

                    ui.label("Window");
                    fullscreen_changed = ui
                        .checkbox(
                            &mut self.settings.fullscreen,
                            "Start fullscreen and match the monitor",
                        )
                        .changed();
                    ui.end_row();

                    ui.label("Play input");
                    input_changed |= ui
                        .checkbox(
                            &mut self.settings.use_scrcpy,
                            "scrcpy UHID mouse, keyboard, and gamepad (recommended)",
                        )
                        .changed();
                    ui.end_row();

                    ui.label("Guest RAM");
                    egui::ComboBox::from_id_salt("launcher-guest-memory")
                        .width(320.0)
                        .selected_text(selected_memory.label())
                        .show_ui(ui, |ui| {
                            for memory in GuestMemory::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.guest_memory,
                                        memory,
                                        memory.label(),
                                    )
                                    .changed()
                                {
                                    memory_changed = true;
                                }
                            }
                        });
                    ui.end_row();

                    ui.label("Guest cleanup");
                    input_changed |= ui
                        .checkbox(
                            &mut self.settings.freeze_apps,
                            "Freeze unused apps before Play (recommended)",
                        )
                        .changed();
                    ui.end_row();

                    ui.label("scrcpy quality");
                    egui::ComboBox::from_id_salt("launcher-scrcpy-quality")
                        .width(320.0)
                        .selected_text(selected_quality.label())
                        .show_ui(ui, |ui| {
                            for quality in ScrcpyQuality::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.scrcpy_quality,
                                        quality,
                                        quality.label(),
                                    )
                                    .changed()
                                {
                                    quality_changed = true;
                                }
                            }
                        });
                    ui.end_row();
                });

            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(self.settings.gpu.description())
                    .small()
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Vulkan is used through the host GPU, Lavapipe, and SwiftShader paths; select Host GPU for hardware Vulkan.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Guest RAM sets the emulator's -memory and -cores for Play without changing the installation. Auto keeps about 2.5 GiB outside the guest: a 4 GiB PC gets 1536 MiB and two vCPUs, a 6 GiB PC gets 3584 MiB, and larger hosts stop at 4096 MiB and four vCPUs. Compact always uses 1536 MiB / two vCPUs with a zero background-process cache, the cached-app freezer, and aggressive cache trimming. Full keeps the AVD's configured resources. `bdctl emulator run` always uses the AVD configuration instead.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(self.settings.guest_memory.description())
                    .small()
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(self.settings.scrcpy_quality.description())
                    .small()
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Play uses scrcpy by default so Android sees real UHID mouse, keyboard, and gamepad devices. Guest audio reaches the host through the emulator's audio backend in both modes; clipboard text syncs both ways in scrcpy mode. Uncheck to use the emulator window instead: keyboard works, but mouse clicks map to touches and no UHID devices reach the guest. Fullscreen applies to the selected window. When the panel is matched to the monitor it is capped by the resolved preset (Auto follows the detected machine; Balanced/High 1920x1080, Performance 1280x800, Ultra 2560x1600). Play also raises the guest refresh rate to match a monitor faster than 60 Hz, capped at 120 Hz, which measured 46-48 ms of stream latency at 1280 px versus 66-83 ms at 60 Hz. Use the host window manager to leave fullscreen.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Every Play session pins the guest panel to full brightness and uses the pinned SDL2-based scrcpy 3.3.4 client, because the guest encoder emits BT.601 limited-range YUV without color metadata and newer SDL3 clients assume BT.709 and shift hues. It also force-stops the Android home launcher, maxes guest audio streams, and raises the emulator's host volume to 150%. Freeze unused apps additionally uninstalls Calendar, Camera, Android Auto, Gmail, Maps, the Google app, speech recognition, and other heavy apps for the owner user, and disables optional system apps such as the bundled IMEs, Chrome, and the print stack. Google Play services, the Play Store, and the game stay enabled, and later emulator-window launches re-enable the home launcher. Cleanup persists across boots; uncheck the option and use `bdctl emulator restore-apps` to bring those apps back.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Play pins Minecraft to the screen: the status bar is blanked, notifications and heads-up alerts are hidden, the shade cannot open, and Home, Recents, and Back are disabled. Android's long-press Back+Recents escape still works. Launch Android without Minecraft to keep the normal system bars.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Scrcpy mode boots Android headless and opens scrcpy, forwarding the host mouse, keyboard, and gamepad as UHID devices. scrcpy 3.3.4 is downloaded into the project runtime on first use; a color-compatible SDL2-based 3.x system scrcpy on PATH is also used, while 4+ clients assume BT.709 and shift the guest's colors. scrcpy 3 adds gamepad forwarding. Without scrcpy, Play falls back to the emulator window, where the keyboard works but mouse clicks become touches. Guest audio reaches the host through the emulator in either mode.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(8.0);
            if ui.button("Save settings").clicked() {
                commit = true;
            }
        });

        if gpu_changed
            || fullscreen_changed
            || input_changed
            || quality_changed
            || memory_changed
            || commit
        {
            self.save_settings();
        }
    }

    #[allow(clippy::too_many_lines)]
    fn draw_system_images(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy.is_some();
        let installed = self.status.images.clone();
        let installed_error = self.status.images_error.clone();
        let loading = self.catalog_loading;
        let catalog_error = self.catalog_error.clone();
        let catalog = self.catalog.as_deref();
        let catalog_len = catalog.map_or(0, <[AndroidImage]>::len);
        let mut choice = self
            .catalog_choice
            .unwrap_or(0)
            .min(catalog_len.saturating_sub(1));
        let mut install: Option<AndroidImage> = None;
        let mut reload = false;

        card(ui, |ui| {
            section_heading(
                ui,
                "Google Play system images",
                "Download official images from Google. Installed images become available in New installation.",
            );
            ui.add_space(6.0);

            if installed.is_empty() {
                if let Some(error) = &installed_error {
                    ui.label(
                        egui::RichText::new(format!("Could not read installed images: {error}"))
                            .small()
                            .color(DANGER),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("No system images are installed yet.")
                            .small()
                            .color(MUTED),
                    );
                }
            } else {
                for image in &installed {
                    ui.horizontal(|ui| {
                        badge(ui, "Installed", OK);
                        ui.label(egui::RichText::new(image.label()).color(TEXT));
                        ui.label(
                            egui::RichText::new(format!("revision {}", image.revision))
                                .small()
                                .color(MUTED),
                        );
                    });
                }
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("AVAILABLE FROM GOOGLE")
                    .size(9.0)
                    .color(MUTED),
            );

            if loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new("Loading the official catalog...").color(WARNING));
                });
            } else if let Some(error) = &catalog_error {
                ui.label(
                    egui::RichText::new(format!("Could not load the catalog: {error}"))
                        .small()
                        .color(DANGER),
                );
                if ui.button("Retry catalog").clicked() {
                    reload = true;
                }
            } else if let Some(images) = catalog {
                if images.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Google publishes no images for this host ABI in the Google Play catalog.",
                        )
                        .small()
                        .color(MUTED),
                    );
                    if ui
                        .add_enabled(!busy, egui::Button::new("Refresh catalog"))
                        .clicked()
                    {
                        reload = true;
                    }
                } else {
                    let current = &images[choice];
                    let selected_text = format!(
                        "Android {} · {} · {} · rev {}",
                        current.api,
                        current.tag.display(),
                        current.abi,
                        current.revision
                    );
                    egui::ComboBox::from_id_salt("catalog-image")
                        .width(420.0)
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            for (index, image) in images.iter().enumerate() {
                                let already_installed = installed
                                    .iter()
                                    .any(|entry| entry.matches(&image.api, image.tag, &image.abi));
                                let suffix = if already_installed {
                                    " · installed"
                                } else {
                                    ""
                                };
                                let label = format!(
                                    "Android {} · {} · {} · rev {}{}",
                                    image.api,
                                    image.tag.display(),
                                    image.abi,
                                    image.revision,
                                    suffix
                                );
                                ui.selectable_value(&mut choice, index, label);
                            }
                        });
                    let current = &images[choice];
                    let already_installed = installed
                        .iter()
                        .any(|entry| entry.matches(&current.api, current.tag, &current.abi));
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · {} MiB download",
                            current.display_name,
                            current.size / (1024 * 1024)
                        ))
                        .small()
                        .color(MUTED),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let label = if already_installed {
                            "Already installed"
                        } else {
                            "Download selected image"
                        };
                        if ui
                            .add_enabled(!busy && !already_installed, primary_button(label))
                            .clicked()
                        {
                            install = Some(current.clone());
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Refresh catalog"))
                            .clicked()
                        {
                            reload = true;
                        }
                    });
                }
            } else {
                ui.label(
                    egui::RichText::new("The official catalog has not been loaded yet.")
                        .small()
                        .color(MUTED),
                );
                if ui
                    .add_enabled(!busy, egui::Button::new("Load available images"))
                    .clicked()
                {
                    reload = true;
                }
            }
        });

        if reload {
            self.load_catalog();
        } else if catalog_len > 0 {
            self.catalog_choice = Some(choice);
        }

        if let Some(image) = install {
            self.start_install_image(image);
        }
    }
}
