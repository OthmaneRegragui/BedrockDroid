//! Play and activity pages: hero card, launch panel, and logs.

use super::theme::{ACCENT, MUTED, OK, PIXEL_BLACK, TEXT, WARNING, card, paint_bevel_edges};
use super::widgets::{
    chip, danger_button, format_ram, menu_arrow, orientation_label, play_button, primary_button,
    tag_label,
};
use crate::model::{BedrockGui, LaunchTarget, Page, RunPhase};
use eframe::egui;
use emulator_android::{GuestFolder, MachineProfile, TransferDirection};

/// A small monospace log line plus row spacing. Used by `show_rows` so only
/// the visible slice of the (up to 400-line) log is laid out each frame.
const LOG_ROW_HEIGHT: f32 = 16.0;

/// Render the activity log, laying out only the visible rows instead of all
/// `MAX_LOG_LINES` labels every frame. Lines are truncated to one row so the
/// fixed row height stays valid; the Copy button still exposes the full text.
fn log_scroll(ui: &mut egui::Ui, log: &[String], max_height: f32, id_salt: &'static str) {
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(max_height)
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show_rows(ui, LOG_ROW_HEIGHT, log.len(), |ui, rows| {
            for index in rows {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&log[index])
                            .monospace()
                            .small()
                            .color(MUTED),
                    )
                    .selectable(true)
                    .truncate(),
                );
            }
        });
}

impl BedrockGui {
    pub(super) fn draw_activity_page(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.log.is_empty(), egui::Button::new("Copy").small())
                        .on_hover_text("Copy the whole activity log")
                        .clicked()
                    {
                        ui.ctx().copy_text(self.log.join("\n"));
                    }
                    ui.label(
                        egui::RichText::new(format!("{} lines", self.log.len()))
                            .small()
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(4.0);
            let height = (ui.available_height() - 12.0).max(260.0);
            log_scroll(ui, &self.log, height, "full-activity-log");
        });
    }

    pub(super) fn draw_play_page(&mut self, ui: &mut egui::Ui) {
        if self.status.avds.is_empty() {
            self.draw_empty_installations(ui);
            return;
        }

        let busy = self.busy.is_some();
        let available = ui.available_width();
        // Keep the launch panel and the file-access card inside the window.
        // Narrow windows stack the columns instead of pushing the right column
        // off-screen.
        if available >= 900.0 {
            let right_width = 320.0;
            let left_width = available - right_width - 14.0;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(left_width);
                    self.draw_hero(ui);
                    ui.add_space(12.0);
                    self.draw_file_access(ui);
                    ui.add_space(12.0);
                    self.draw_activity_card(ui, 260.0);
                });
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.set_width(right_width);
                    self.draw_launch_panel(ui, busy);
                });
            });
        } else {
            ui.vertical(|ui| {
                self.draw_hero(ui);
                ui.add_space(12.0);
                self.draw_launch_panel(ui, busy);
                ui.add_space(12.0);
                self.draw_file_access(ui);
                ui.add_space(12.0);
                self.draw_activity_card(ui, 260.0);
            });
        }
    }

    pub(super) fn draw_empty_installations(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(34.0);
                ui.label(
                    egui::RichText::new("No installations yet")
                        .size(20.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    egui::RichText::new(
                        "Download the official components and create your first Android installation.",
                    )
                    .color(MUTED),
                );
                ui.add_space(16.0);
                if ui.add(primary_button("Set up BedrockDroid")).clicked() {
                    self.page = Page::Settings;
                }
                ui.add_space(34.0);
            });
        });
    }

    fn draw_hero(&self, ui: &mut egui::Ui) {
        let Some(avd) = self.selected_summary() else {
            return;
        };
        let running = self.run_avd.as_deref() == Some(avd.name.as_str());
        let hero_fill = egui::Color32::from_rgb(28, 48, 25);
        let hero = egui::Frame::NONE
            .fill(PIXEL_BLACK)
            .inner_margin(egui::Margin::same(2))
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(hero_fill)
                    .inner_margin(egui::Margin::same(24))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(if running {
                                        "ANDROID IS RUNNING"
                                    } else {
                                        "READY TO PLAY"
                                    })
                                    .size(9.0)
                                    .color(OK),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(&avd.name)
                                        .size(26.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Android {} · {} · {}",
                                        avd.api.as_deref().unwrap_or("?"),
                                        tag_label(avd.tag.as_deref()),
                                        avd.abi.as_deref().unwrap_or("x86_64")
                                    ))
                                    .size(11.0)
                                    .color(MUTED),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(86.0, 86.0),
                                    egui::Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(rect, egui::CornerRadius::ZERO, PIXEL_BLACK);
                                let inner = rect.shrink(3.0);
                                painter.rect_filled(inner, egui::CornerRadius::ZERO, ACCENT);
                                paint_bevel_edges(ui, inner, ACCENT, 3.0);
                                painter.text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "BD",
                                    egui::FontId::proportional(20.0),
                                    egui::Color32::WHITE,
                                );
                            });
                        });
                        ui.add_space(18.0);
                        ui.horizontal_wrapped(|ui| {
                            chip(ui, &format!("{} MiB RAM", avd.memory_mib.unwrap_or(0)));
                            chip(ui, &format!("{} vCPU", avd.cpus.unwrap_or(0)));
                            chip(
                                ui,
                                &format!(
                                    "{} x {}",
                                    avd.width.unwrap_or(0),
                                    avd.height.unwrap_or(0)
                                ),
                            );
                            chip(ui, &format!("{} dpi", avd.density.unwrap_or(0)));
                            chip(ui, &format!("{} GiB data", avd.disk_gib.unwrap_or(0)));
                            chip(ui, orientation_label(avd.orientation.as_deref()));
                            if running
                                && let Some(usage) =
                                    self.vm_usage.iter().find(|usage| usage.avd == avd.name)
                            {
                                chip(
                                    ui,
                                    &format!(
                                        "{} RAM · {:.0}% CPU",
                                        format_ram(usage.rss_bytes),
                                        usage.cpu_percent
                                    ),
                                );
                            }
                        });
                    })
            });
        paint_bevel_edges(ui, hero.inner.response.rect, hero_fill, 2.0);
    }

    #[allow(clippy::too_many_lines)]
    fn draw_launch_panel(&mut self, ui: &mut egui::Ui, busy: bool) {
        let avd_names: Vec<String> = self
            .status
            .avds
            .iter()
            .map(|avd| avd.name.clone())
            .collect();
        let details = self.selected_summary().map(|avd| {
            (
                avd.api.clone().unwrap_or_default(),
                tag_label(avd.tag.as_deref()).to_owned(),
                avd.memory_mib.unwrap_or(0),
                avd.cpus.unwrap_or(0),
                avd.width.unwrap_or(0),
                avd.height.unwrap_or(0),
            )
        });
        let mut launch_target = None;
        let selected_text = if self.selected_avd.is_empty() {
            "No installation selected".to_owned()
        } else {
            self.selected_avd.clone()
        };
        let memory_hint = self.selected_summary().map(|avd| {
            self.settings
                .guest_memory
                .resolve(MachineProfile::detect(avd))
                .describe(self.settings.guest_memory)
        });

        card(ui, |ui| {
            ui.label(
                egui::RichText::new("SELECTED INSTALLATION")
                    .size(9.0)
                    .color(MUTED),
            );
            ui.add_space(2.0);
            egui::ComboBox::from_id_salt("play-avd")
                .width(ui.available_width())
                .selected_text(selected_text)
                .show_ui(ui, |ui| {
                    for name in &avd_names {
                        ui.selectable_value(&mut self.selected_avd, name.clone(), name);
                    }
                });

            if let Some((api, tag, memory, cpus, width, height)) = details {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("Android {api} · {tag}"))
                        .small()
                        .color(MUTED),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{memory} MiB RAM · {cpus} vCPU · {width} x {height}"
                    ))
                    .small()
                    .color(MUTED),
                );
            }

            ui.add_space(18.0);
            let can_launch = !busy
                && self.status.emulator
                && !self.selected_avd.is_empty()
                && self.run_phase == RunPhase::Idle;
            let running = matches!(
                self.run_phase,
                RunPhase::Starting | RunPhase::Booting | RunPhase::Running
            );
            if running {
                let can_stop = self.run_serial.is_some() && self.run_phase != RunPhase::Stopping;
                if ui
                    .add_enabled(
                        can_stop,
                        danger_button("STOP").min_size(egui::vec2(ui.available_width(), 52.0)),
                    )
                    .clicked()
                {
                    self.start_stop();
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if matches!(
                        self.run_phase,
                        RunPhase::Starting | RunPhase::Booting | RunPhase::Stopping
                    ) {
                        ui.spinner();
                    } else {
                        // A static marker avoids a needless continuous animation
                        // for the whole time the emulator is running.
                        ui.label(egui::RichText::new("●").color(OK));
                    }
                    ui.label(egui::RichText::new(self.run_phase.label()).color(WARNING));
                });
                if let Some(serial) = &self.run_serial {
                    ui.label(egui::RichText::new(serial).monospace().small().color(MUTED));
                }
                if !self.run_details.is_empty() {
                    ui.label(egui::RichText::new(&self.run_details).small().color(MUTED));
                }
                if let Some(usage) = self
                    .run_avd
                    .as_deref()
                    .and_then(|avd| self.vm_usage.iter().find(|usage| usage.avd == avd))
                {
                    ui.label(
                        egui::RichText::new(format!(
                            "Live usage: {} RAM · {:.0}% CPU",
                            format_ram(usage.rss_bytes),
                            usage.cpu_percent
                        ))
                        .small()
                        .color(OK),
                    )
                    .on_hover_text(
                        "Summed across the VM's process tree. 100% CPU is one fully busy host \
                         core.",
                    );
                }
                if self.run_integrated {
                    ui.add_space(6.0);
                    let details = if self.run_input_details.is_empty() {
                        "mouse + keyboard + gamepad via scrcpy UHID".to_owned()
                    } else {
                        self.run_input_details.clone()
                    };
                    ui.label(
                        egui::RichText::new(format!("Input: {details}"))
                            .small()
                            .color(OK),
                    );
                }
                if !self.run_headless && !self.run_integrated {
                    ui.add_space(10.0);
                    let gaming_label = if self.gaming {
                        "Leave gaming mode (F11)"
                    } else {
                        "Enter gaming mode (F11)"
                    };
                    if ui
                        .add_enabled(
                            self.run_pid.is_some() && !self.gaming_pending,
                            egui::Button::new(gaming_label)
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                        )
                        .clicked()
                    {
                        self.start_gaming_mode(!self.gaming);
                    }
                }
            } else {
                ui.horizontal(|ui| {
                    let arrow_width = 48.0;
                    let gap = ui.spacing().item_spacing.x;
                    let play_width = (ui.available_width() - arrow_width - gap).max(80.0);
                    if ui
                        .add_enabled(
                            can_launch,
                            play_button().min_size(egui::vec2(play_width, 52.0)),
                        )
                        .on_hover_text("Boot Android and start Minecraft")
                        .clicked()
                    {
                        launch_target = Some(LaunchTarget::Minecraft);
                    }
                    ui.add_enabled_ui(can_launch, |ui| {
                        menu_arrow(ui, egui::vec2(arrow_width, 52.0), |ui| {
                            ui.set_min_width(260.0);
                            if ui.button("Open Android emulator (no Minecraft)").clicked() {
                                ui.close();
                                launch_target = Some(LaunchTarget::Android);
                            }
                        });
                    });
                });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "Play starts Minecraft. The arrow opens Android without it.",
                    )
                    .small()
                    .color(MUTED),
                );
                ui.label(
                    egui::RichText::new(format!("GPU: {}", self.settings.gpu.label()))
                        .small()
                        .color(MUTED),
                )
                .on_hover_text(self.settings.gpu.description());
                ui.label(
                    egui::RichText::new(if self.settings.fullscreen {
                        "Fullscreen after boot: on (guest matches the monitor)"
                    } else {
                        "Fullscreen after boot: off"
                    })
                    .small()
                    .color(MUTED),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "scrcpy quality: {}",
                        self.settings.scrcpy_quality.label()
                    ))
                    .small()
                    .color(MUTED),
                );
                if let Some(hint) = &memory_hint {
                    ui.label(egui::RichText::new(hint).small().color(MUTED))
                        .on_hover_text(self.settings.guest_memory.description());
                }
                let integration = if self.settings.use_scrcpy {
                    match self.status.scrcpy_major {
                        Some(3..) => "Play display: scrcpy UHID (mouse, keyboard, gamepad)",
                        Some(_) => {
                            "Play display: scrcpy UHID (mouse and keyboard; scrcpy 3+ adds gamepad)"
                        }
                        None => "Play display: scrcpy downloads automatically on first Play",
                    }
                } else {
                    "Play display: emulator window (keyboard only; mouse maps to touch)"
                };
                ui.label(egui::RichText::new(integration).small().color(MUTED));
                let reason = if busy {
                    "Another task is running."
                } else if !self.status.emulator {
                    "Install the official emulator first."
                } else if self.selected_avd.is_empty() {
                    "Create an installation first."
                } else {
                    "Ready."
                };
                ui.label(egui::RichText::new(reason).small().color(MUTED));
            }
        });
        if let Some(target) = launch_target {
            self.start_launch(target);
        }
    }

    /// Compact, always-visible card for the two curated guest folders.
    /// Buttons wrap instead of overflowing when the window is narrow.
    fn draw_file_access(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("PC file access")
                        .size(14.0)
                        .strong()
                        .color(TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("staged under <home>/shared")
                            .small()
                            .color(MUTED),
                    );
                });
            });
            ui.label(
                egui::RichText::new(
                    "Copy Android's Downloads or Minecraft folder to this PC, or the other way around. Copying needs a running guest.",
                )
                .small()
                .color(MUTED),
            );
            let copy_ready = self.run_serial.is_some() && self.busy.is_none();
            for folder in GuestFolder::ALL {
                ui.add_space(6.0);
                ui.separator();
                ui.label(egui::RichText::new(folder.label()).small().strong());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(copy_ready, egui::Button::new("From Android").small())
                        .on_hover_text(format!("Copy {} from the guest to this PC", folder.label()))
                        .clicked()
                    {
                        self.start_files(folder, TransferDirection::Pull);
                    }
                    if ui
                        .add_enabled(copy_ready, egui::Button::new("To Android").small())
                        .on_hover_text(format!(
                            "Copy {} from this PC into the guest",
                            folder.label()
                        ))
                        .clicked()
                    {
                        self.start_files(folder, TransferDirection::Push);
                    }
                    if ui
                        .add_enabled(self.busy.is_none(), egui::Button::new("Open on PC").small())
                        .on_hover_text("Open the staged folder in the file manager")
                        .clicked()
                    {
                        self.start_open_folder(folder);
                    }
                });
            }
        });
    }

    fn draw_activity_card(&self, ui: &mut egui::Ui, max_height: f32) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Activity")
                        .size(14.0)
                        .strong()
                        .color(TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.log.is_empty(), egui::Button::new("Copy").small())
                        .on_hover_text("Copy the whole activity log")
                        .clicked()
                    {
                        ui.ctx().copy_text(self.log.join("\n"));
                    }
                    ui.label(
                        egui::RichText::new(format!("{} lines", self.log.len()))
                            .small()
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(4.0);
            log_scroll(ui, &self.log, max_height, "activity-log");
        });
    }
}
