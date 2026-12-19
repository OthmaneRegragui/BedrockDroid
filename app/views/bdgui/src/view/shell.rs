//! Application shell: navigation, status bars, and top-level layout.

use super::theme::{
    MUTED, OK, SURFACE, TEXT, TOP_BAR, WARNING, paint_pixel_background, paint_sidebar_border,
    paint_status_bar_border, paint_top_bar_border,
};
use super::widgets::{badge, format_ram, nav_button, tag_label};
use crate::model::{BedrockGui, Job, Page, RunPhase, UpdateStatus};
use eframe::egui;
use std::time::Duration;

impl BedrockGui {
    fn draw_page(&mut self, ui: &mut egui::Ui) {
        let scroll_id = match self.page {
            Page::Settings => format!("page-scroll-settings-{}", self.settings_tab.label()),
            _ => format!("page-scroll-{}", self.page.label()),
        };
        egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(self.page.label())
                        .size(26.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    egui::RichText::new(self.page.subtitle())
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add_space(14.0);
                match self.page {
                    Page::Play => self.draw_play_page(ui),
                    Page::Installations => self.draw_installations_page(ui),
                    Page::Settings => self.draw_settings_page(ui),
                    Page::Activity => self.draw_activity_page(ui),
                }
            });
    }

    fn draw_top_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::from_texture((self.logo.id(), egui::vec2(36.0, 36.0)))
                    .fit_to_exact_size(egui::vec2(36.0, 36.0)),
            );
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("BedrockDroid")
                        .size(17.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    egui::RichText::new("ANDROID GAME LAUNCHER")
                        .size(9.0)
                        .color(MUTED),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(busy) = &self.busy {
                    ui.spinner();
                    ui.label(egui::RichText::new(busy).color(WARNING));
                } else {
                    let (label, color) = match self.run_phase {
                        RunPhase::Idle => ("READY", OK),
                        RunPhase::Running => ("ANDROID RUNNING", OK),
                        _ => ("WORKING", WARNING),
                    };
                    badge(ui, label, color);
                }
            });
        });
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.label(egui::RichText::new("LIBRARY").size(9.0).color(MUTED));
        ui.add_space(4.0);
        for page in Page::ALL {
            if nav_button(ui, page.label(), self.page == page).clicked() {
                self.page = page;
            }
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("ACTIVE INSTALLATION")
                .size(9.0)
                .color(MUTED),
        );
        ui.add_space(2.0);
        if let Some(avd) = self.selected_summary() {
            ui.label(
                egui::RichText::new(&avd.name)
                    .size(14.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                egui::RichText::new(format!(
                    "Android {} · {}",
                    avd.api.as_deref().unwrap_or("?"),
                    tag_label(avd.tag.as_deref())
                ))
                .size(10.0)
                .color(MUTED),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} MiB RAM · {} vCPU",
                    avd.memory_mib.unwrap_or(0),
                    avd.cpus.unwrap_or(0)
                ))
                .size(10.0)
                .color(MUTED),
            );
            if let Some(usage) = self.vm_usage.iter().find(|usage| usage.avd == avd.name) {
                ui.label(
                    egui::RichText::new(format!(
                        "Live: {} RAM · {:.0}% CPU",
                        format_ram(usage.rss_bytes),
                        usage.cpu_percent
                    ))
                    .size(10.0)
                    .color(OK),
                );
            }
        } else {
            ui.label(egui::RichText::new("None selected").color(MUTED));
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(9.0)
                    .color(MUTED),
            );
            ui.label(
                egui::RichText::new("Project-local SDK")
                    .size(9.0)
                    .color(MUTED),
            );
        });
    }

    fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(busy) = &self.busy {
                ui.spinner();
                ui.label(egui::RichText::new(busy).small().color(WARNING));
            } else {
                ui.label(egui::RichText::new("Ready").small().color(OK));
            }
            ui.separator();
            ui.label(
                egui::RichText::new(self.home.root().display().to_string())
                    .small()
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        self.busy.is_none(),
                        egui::Button::new(egui::RichText::new("Refresh status").small()),
                    )
                    .clicked()
                {
                    self.push_log("Refreshing component status...");
                    self.start_job("Refreshing component status", Job::RefreshStatus);
                }
                if let Some(serial) = &self.run_serial {
                    ui.label(egui::RichText::new(serial).monospace().small().color(MUTED));
                }
            });
        });
    }
}
impl eframe::App for BedrockGui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.poll_events() {
            // A job, hotkey, or fresh usage sample landed: draw it now.
            ui.ctx().request_repaint();
        }
        // Fast repaint only while a spinner is actually animating. During a
        // running session there is no continuous animation: usage samples,
        // hotkeys, and job events each request their own repaint, so the UI
        // stays responsive without competing with the emulator at 4 Hz.
        let animating = self.busy.is_some()
            || self.catalog_loading
            || self.gaming_pending
            || matches!(self.update_status, UpdateStatus::Checking)
            || matches!(
                self.run_phase,
                RunPhase::Starting | RunPhase::Booting | RunPhase::Stopping
            );
        if animating {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let modal = self.license.is_some()
            || self.edit.is_some()
            || self.delete_confirm.is_some()
            || self.update_prompt_open;

        // No frame fill: paint_pixel_background covers the whole area (and
        // falls back to a solid BG rect itself), so a solid fill here would
        // just be a redundant full-screen quad.
        egui::Frame::NONE.show(ui, |ui| {
            paint_pixel_background(ui.ctx(), ui);
            let top = egui::Panel::top("launcher-top")
                .frame(
                    egui::Frame::NONE
                        .fill(TOP_BAR)
                        .inner_margin(egui::Margin::symmetric(18, 10)),
                )
                .show(ui, |ui| self.draw_top_bar(ui));
            paint_top_bar_border(ui, top.response.rect);
            let status = egui::Panel::bottom("launcher-status")
                .frame(
                    egui::Frame::NONE
                        .fill(TOP_BAR)
                        .inner_margin(egui::Margin::symmetric(18, 5)),
                )
                .show(ui, |ui| self.draw_status_bar(ui));
            paint_status_bar_border(ui, status.response.rect);
            let sidebar = egui::Panel::left("launcher-sidebar")
                .exact_size(212.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    egui::Frame::NONE
                        .fill(SURFACE)
                        .inner_margin(egui::Margin::symmetric(14, 16)),
                )
                .show(ui, |ui| self.draw_sidebar(ui));
            paint_sidebar_border(ui, sidebar.response.rect);
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(egui::Color32::TRANSPARENT)
                        .inner_margin(egui::Margin::symmetric(24, 18)),
                )
                .show(ui, |ui| {
                    ui.add_enabled_ui(!modal, |ui| self.draw_page(ui));
                });
        });

        self.draw_license(ui.ctx());
        self.draw_edit_window(ui.ctx());
        self.draw_delete_window(ui.ctx());
        self.draw_update_window(ui.ctx());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_for_exit();
    }
}
