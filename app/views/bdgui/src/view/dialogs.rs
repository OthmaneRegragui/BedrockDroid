//! Modal dialogs: edit, delete, and license review.

use super::theme::{MUTED, TEXT};
use super::widgets::{danger_button, orientation_combo, orientation_label, primary_button};
use crate::model::{BedrockGui, UpdateStatus};
use eframe::egui;

impl BedrockGui {
    pub(super) fn draw_update_window(&mut self, ctx: &egui::Context) {
        if !self.update_prompt_open {
            return;
        }
        let UpdateStatus::Available(release) = &self.update_status else {
            self.update_prompt_open = false;
            return;
        };
        let release = release.clone();
        let mut download = false;
        let mut ignore = false;
        egui::Window::new("Update available")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!("BedrockDroid {} is available", release.tag))
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                if release.title != release.tag {
                    ui.label(egui::RichText::new(&release.title).color(TEXT));
                }
                ui.label(
                    egui::RichText::new(format!(
                        "You are running v{}. A newer release is published on GitHub.",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .small()
                    .color(MUTED),
                );
                if let Some(published) = &release.published_at {
                    let date = published.split('T').next().unwrap_or(published);
                    ui.label(
                        egui::RichText::new(format!("Published {date}"))
                            .small()
                            .color(MUTED),
                    );
                }
                ui.add_space(8.0);
                if release.notes.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Open the GitHub release for notes and the build for this PC.",
                        )
                        .color(MUTED),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("update-release-notes")
                        .max_height(200.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(release.notes.as_str())
                                        .small()
                                        .color(MUTED),
                                )
                                .selectable(true),
                            );
                        });
                }
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(release.url.as_str())
                            .monospace()
                            .small()
                            .color(MUTED),
                    )
                    .selectable(true),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .button("Ignore this version")
                        .on_hover_text("Do not prompt for this release again")
                        .clicked()
                    {
                        ignore = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(primary_button("Download from GitHub"))
                            .on_hover_text("Open the GitHub release download page")
                            .clicked()
                        {
                            download = true;
                        }
                    });
                });
            });

        if download {
            self.open_update_download();
        } else if ignore {
            self.ignore_update();
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn draw_edit_window(&mut self, ctx: &egui::Context) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        egui::Window::new("Edit installation")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(&edit.name)
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    egui::RichText::new(
                        "Changes are written to this AVD. Its Android data stays in place.",
                    )
                    .small()
                    .color(MUTED),
                );
                ui.add_space(10.0);
                egui::Grid::new("edit-grid")
                    .num_columns(2)
                    .spacing([20.0, 10.0])
                    .show(ui, |ui| {
                        ui.label("RAM");
                        egui::ComboBox::from_id_salt("edit-memory")
                            .selected_text(format!("{} MiB", edit.memory_mib))
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for value in [2048, 4096, 6144, 8192, 16_384] {
                                    ui.selectable_value(
                                        &mut edit.memory_mib,
                                        value,
                                        format!("{value} MiB"),
                                    );
                                }
                            });
                        ui.end_row();

                        ui.label("vCPUs");
                        egui::ComboBox::from_id_salt("edit-cpus")
                            .selected_text(edit.cpus.to_string())
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for value in [2, 4, 6, 8] {
                                    ui.selectable_value(&mut edit.cpus, value, value.to_string());
                                }
                            });
                        ui.end_row();

                        ui.label("Display");
                        let resolution = format!("{} x {}", edit.width, edit.height);
                        // Write through a local tuple; a temporary
                        // `&mut (edit.width, edit.height)` is discarded and
                        // leaves the selected resolution unchanged.
                        let mut selected = (edit.width, edit.height);
                        egui::ComboBox::from_id_salt("edit-resolution")
                            .selected_text(resolution)
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for (width, height) in
                                    [(720, 1280), (1080, 1920), (1440, 2560), (1080, 2400)]
                                {
                                    let label = format!("{width} x {height}");
                                    ui.selectable_value(
                                        &mut selected,
                                        (width, height),
                                        label,
                                    );
                                }
                            });
                        if selected != (edit.width, edit.height) {
                            edit.width = selected.0;
                            edit.height = selected.1;
                        }
                        ui.end_row();

                        ui.label("Density");
                        egui::ComboBox::from_id_salt("edit-density")
                            .selected_text(format!("{} dpi", edit.density))
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for value in [160, 240, 320, 480] {
                                    ui.selectable_value(
                                        &mut edit.density,
                                        value,
                                        format!("{value} dpi"),
                                    );
                                }
                            });
                        ui.end_row();

                        ui.label("Data partition");
                        egui::ComboBox::from_id_salt("edit-disk")
                            .selected_text(format!("{} GiB", edit.disk_gib))
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                for value in [4, 6, 8, 16, 32] {
                                    ui.selectable_value(
                                        &mut edit.disk_gib,
                                        value,
                                        format!("{value} GiB"),
                                    );
                                }
                            });
                        ui.end_row();

                        ui.label("Initial orientation");
                        orientation_combo(ui, "edit-orientation", &mut edit.orientation);
                        ui.end_row();
                    });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Android {} · {} · {} · {}",
                        edit.api,
                        edit.tag_label(),
                        edit.abi,
                        orientation_label(Some(&edit.orientation))
                    ))
                    .small()
                    .color(MUTED),
                );
                ui.label(
                    egui::RichText::new(
                        "Android version, image tag, ABI, and name are fixed. A new data partition size may need a fresh installation to take effect.",
                    )
                    .small()
                    .color(MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(primary_button("Save changes")).clicked() {
                            save = true;
                        }
                    });
                });
            });

        if cancel {
            self.edit = None;
        } else if save && let Some(edit) = self.edit.take() {
            self.start_update(&edit);
        }
    }

    pub(super) fn draw_delete_window(&mut self, ctx: &egui::Context) {
        let Some(name) = self.delete_confirm.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Delete installation")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!("Delete `{name}`?"))
                        .size(15.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "This removes the AVD and all of its project-local Android data, including installed apps and worlds.",
                    )
                    .color(MUTED),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(danger_button("Delete installation")).clicked() {
                            confirm = true;
                        }
                    });
                });
            });

        if cancel {
            self.delete_confirm = None;
        } else if confirm {
            self.delete_confirm = None;
            self.start_delete(name);
        }
    }

    pub(super) fn draw_license(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.license else {
            return;
        };
        let mut decision = None;
        let text = dialog.text.clone();
        egui::Window::new(dialog.title.as_str())
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(true)
            .default_width(760.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Review the official license before installing this component.");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new("Copy").small())
                            .on_hover_text("Copy the license text")
                            .clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                        }
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("license-scroll")
                    .max_height(380.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text.as_str()).monospace())
                                .selectable(true),
                        );
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("Decline").color(egui::Color32::LIGHT_RED),
                        ))
                        .clicked()
                    {
                        decision = Some(false);
                    }
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("Accept and install").strong(),
                        ))
                        .clicked()
                    {
                        decision = Some(true);
                    }
                });
            });

        if let Some(accepted) = decision
            && let Some(dialog) = self.license.take()
        {
            let _ = dialog.reply.send(accepted);
            if accepted {
                self.push_log(format!("Accepted license: {}", dialog.title));
            } else {
                self.push_log(format!("Declined license: {}", dialog.title));
            }
        }
    }
}
