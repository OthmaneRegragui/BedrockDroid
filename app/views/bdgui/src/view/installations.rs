//! Installations page: AVD list, create form, and installation actions.

use super::theme::{
    ACCENT, DANGER, MUTED, OK, PIXEL_BLACK, SURFACE_ALT, TEXT, WARNING, card, section_heading,
};
use super::widgets::{
    badge, format_ram, menu_arrow, orientation_combo, orientation_label, primary_button, tag_label,
};
use crate::model::{
    BedrockGui, Config, InstallationAction, InstalledImage, LaunchTarget, RunPhase,
};
use eframe::egui;

impl BedrockGui {
    fn draw_create_card(&mut self, ui: &mut egui::Ui, allow_cancel: bool) {
        self.sync_config_image();
        let busy = self.busy.is_some();
        let name = self.config.name.trim().to_owned();
        let name_empty = name.is_empty();
        let duplicate = self.name_taken();
        let has_images = !self.status.images.is_empty();
        let can_create = !busy && self.status.emulator && has_images && !name_empty && !duplicate;
        let gpu_label = self.settings.gpu.label();
        let mut cancel = false;
        card(ui, |ui| {
            section_heading(
                ui,
                "New installation",
                "Pick an installed system image, then tune the Android virtual hardware.",
            );
            ui.add_space(6.0);
            egui::Grid::new("config-grid")
                .num_columns(2)
                .spacing([18.0, 9.0])
                .show(ui, |ui| {
                    config_identity_rows(ui, &mut self.config, &self.status.images);
                    config_resource_rows(ui, &mut self.config);
                    config_display_rows(ui, &mut self.config);
                });

            ui.add_space(6.0);
            if !has_images {
                ui.label(
                    egui::RichText::new(
                        "No system images are installed. Download one in Settings before creating an installation.",
                    )
                    .small()
                    .color(DANGER),
                );
            }
            if name_empty {
                ui.label(
                    egui::RichText::new("Enter a name for the new installation.")
                        .small()
                        .color(DANGER),
                );
            } else if duplicate {
                ui.label(
                    egui::RichText::new(format!(
                        "An installation named `{name}` already exists. Choose a different name before creating it."
                    ))
                    .small()
                    .color(DANGER),
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(can_create, primary_button("Create AVD"))
                    .clicked()
                {
                    self.start_create();
                }
                if allow_cancel && ui.button("Cancel").clicked() {
                    cancel = true;
                }
                ui.label(
                    egui::RichText::new(format!("Graphics: {gpu_label} · change it in Settings."))
                        .small()
                        .color(MUTED),
                );
            });
        });
        if cancel {
            self.creating = false;
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn draw_installations_page(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy.is_some();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{} installation(s)", self.status.avds.len()))
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!busy, primary_button("+ New installation"))
                    .clicked()
                {
                    self.creating = true;
                }
            });
        });
        ui.add_space(10.0);

        if self.creating {
            self.draw_create_card(ui, true);
            ui.add_space(14.0);
        }

        if self.status.avds.is_empty() {
            self.draw_empty_installations(ui);
            return;
        }

        let avds = self.status.avds.clone();
        let run_phase = self.run_phase;
        let run_avd = self.run_avd.clone();
        for avd in &avds {
            let mut action: Option<InstallationAction> = None;
            let selected = avd.name == self.selected_avd;
            let running = run_avd.as_deref() == Some(avd.name.as_str());
            let usage = self
                .vm_usage
                .iter()
                .find(|usage| usage.avd == avd.name)
                .cloned();
            let emulator_busy = busy || run_phase != RunPhase::Idle;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(46.0, 46.0), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(rect, egui::CornerRadius::ZERO, PIXEL_BLACK);
                    let inner = rect.shrink(2.0);
                    painter.rect_filled(
                        inner,
                        egui::CornerRadius::ZERO,
                        if selected { ACCENT } else { SURFACE_ALT },
                    );
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "BD",
                        egui::FontId::proportional(13.0),
                        egui::Color32::WHITE,
                    );
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&avd.name)
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            if selected {
                                badge(ui, "ACTIVE", OK);
                            }
                            if running {
                                badge(ui, "RUNNING", WARNING);
                            }
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "Android {} · {} · {}",
                                avd.api.as_deref().unwrap_or("?"),
                                tag_label(avd.tag.as_deref()),
                                avd.abi.as_deref().unwrap_or("x86_64")
                            ))
                            .small()
                            .color(MUTED),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} MiB RAM · {} vCPU · {} x {} · {} GiB · {}",
                                avd.memory_mib.unwrap_or(0),
                                avd.cpus.unwrap_or(0),
                                avd.width.unwrap_or(0),
                                avd.height.unwrap_or(0),
                                avd.disk_gib.unwrap_or(0),
                                orientation_label(avd.orientation.as_deref())
                            ))
                            .small()
                            .color(MUTED),
                        );
                        if let Some(usage) = &usage {
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("LIVE").size(9.0).strong().color(OK));
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} RAM",
                                        format_ram(usage.rss_bytes)
                                    ))
                                    .small()
                                    .color(TEXT),
                                );
                                ui.label(egui::RichText::new("·").small().color(MUTED));
                                ui.label(
                                    egui::RichText::new(format!("{:.0}% CPU", usage.cpu_percent))
                                        .small()
                                        .color(TEXT),
                                );
                                if let Some(cpus) = avd.cpus.filter(|cpus| *cpus > 0) {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "({:.0}% of {} vCPU)",
                                            usage.cpu_share(cpus) * 100.0,
                                            cpus
                                        ))
                                        .small()
                                        .color(MUTED),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(
                                "Summed across the VM's process tree. 100% CPU is one fully \
                                 busy host core.",
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(egui::RichText::new("Delete").color(DANGER)),
                            )
                            .clicked()
                        {
                            action = Some(InstallationAction::Delete(avd.name.clone()));
                        }
                        if ui
                            .add_enabled(!busy && !running, egui::Button::new("Edit"))
                            .clicked()
                        {
                            action = Some(InstallationAction::Edit(avd.name.clone()));
                        }
                        let mut open_android = false;
                        ui.add_enabled_ui(!emulator_busy, |ui| {
                            menu_arrow(ui, egui::vec2(32.0, 30.0), |ui| {
                                ui.set_min_width(240.0);
                                if ui.button("Open Android emulator (no Minecraft)").clicked() {
                                    ui.close();
                                    open_android = true;
                                }
                            });
                        });
                        if open_android {
                            action = Some(InstallationAction::OpenAndroid(avd.name.clone()));
                        }
                        if ui
                            .add_enabled(
                                !emulator_busy,
                                egui::Button::new(egui::RichText::new("Play").color(OK)),
                            )
                            .on_hover_text("Boot Android and start Minecraft")
                            .clicked()
                        {
                            action = Some(InstallationAction::Play(avd.name.clone()));
                        }
                        if !selected
                            && ui
                                .add_enabled(!busy, egui::Button::new("Set active"))
                                .clicked()
                        {
                            action = Some(InstallationAction::Select(avd.name.clone()));
                        }
                    });
                });
            });

            match action {
                Some(InstallationAction::Play(name)) => {
                    self.launch_avd(&name, LaunchTarget::Minecraft);
                }
                Some(InstallationAction::OpenAndroid(name)) => {
                    self.launch_avd(&name, LaunchTarget::Android);
                }
                Some(InstallationAction::Edit(name)) => self.open_edit(&name),
                Some(InstallationAction::Delete(name)) => self.request_delete(&name),
                Some(InstallationAction::Select(name)) => self.selected_avd = name,
                None => {}
            }
            ui.add_space(10.0);
        }
    }
}

fn config_identity_rows(ui: &mut egui::Ui, config: &mut Config, images: &[InstalledImage]) {
    ui.label("AVD name");
    ui.add(
        egui::TextEdit::singleline(&mut config.name)
            .desired_width(220.0)
            .hint_text("bd-api29"),
    );
    ui.end_row();

    ui.label("System image");
    if images.is_empty() {
        ui.label(
            egui::RichText::new("No installed images")
                .small()
                .color(DANGER),
        );
    } else {
        let mut choice = images
            .iter()
            .position(|image| image.matches(&config.api, config.tag, &config.abi))
            .unwrap_or(0);
        let selected = &images[choice];
        egui::ComboBox::from_id_salt("installed-image")
            .width(360.0)
            .selected_text(format!("{} · rev {}", selected.label(), selected.revision))
            .show_ui(ui, |ui| {
                for (index, image) in images.iter().enumerate() {
                    ui.selectable_value(
                        &mut choice,
                        index,
                        format!("{} · rev {}", image.label(), image.revision),
                    );
                }
            });
        if let Some(image) = images.get(choice) {
            config.api.clone_from(&image.api);
            config.tag = image.tag;
            config.abi.clone_from(&image.abi);
        }
    }
    ui.end_row();

    ui.label("Initial orientation");
    orientation_combo(ui, "new-orientation", &mut config.orientation);
    ui.end_row();
}

fn config_resource_rows(ui: &mut egui::Ui, config: &mut Config) {
    ui.label("RAM");
    egui::ComboBox::from_id_salt("memory")
        .selected_text(format!("{} MiB", config.memory_mib))
        .show_ui(ui, |ui| {
            for value in [2048, 4096, 6144, 8192, 16_384] {
                ui.selectable_value(&mut config.memory_mib, value, format!("{value} MiB"));
            }
        });
    ui.end_row();

    ui.label("vCPUs");
    egui::ComboBox::from_id_salt("cpus")
        .selected_text(format!("{}", config.cpus))
        .show_ui(ui, |ui| {
            for value in [2, 4, 6, 8] {
                ui.selectable_value(&mut config.cpus, value, value.to_string());
            }
        });
    ui.end_row();

    ui.label("Data partition");
    egui::ComboBox::from_id_salt("disk")
        .selected_text(format!("{} GiB", config.disk_gib))
        .show_ui(ui, |ui| {
            for value in [4, 6, 8, 16, 32] {
                ui.selectable_value(&mut config.disk_gib, value, format!("{value} GiB"));
            }
        });
    ui.end_row();
}

fn config_display_rows(ui: &mut egui::Ui, config: &mut Config) {
    ui.label("Display");
    let resolution = format!("{} x {}", config.width, config.height);
    // `selectable_value` needs a real place to write into. A temporary tuple
    // such as `&mut (config.width, config.height)` is discarded immediately, so
    // the Display menu appeared to ignore every selection.
    let mut selected = (config.width, config.height);
    egui::ComboBox::from_id_salt("resolution")
        .selected_text(&resolution)
        .show_ui(ui, |ui| {
            for (width, height) in [(720, 1280), (1080, 1920), (1440, 2560), (1080, 2400)] {
                let text = format!("{width} x {height}");
                ui.selectable_value(&mut selected, (width, height), text);
            }
        });
    if selected != (config.width, config.height) {
        config.width = selected.0;
        config.height = selected.1;
    }
    ui.end_row();

    ui.label("Density");
    egui::ComboBox::from_id_salt("density")
        .selected_text(format!("{} dpi", config.density))
        .show_ui(ui, |ui| {
            for value in [160, 240, 320, 480] {
                ui.selectable_value(&mut config.density, value, format!("{value} dpi"));
            }
        });
    ui.end_row();

    ui.label("Window");
    ui.checkbox(&mut config.headless, "Run headless (no emulator window)");
    ui.end_row();
}
