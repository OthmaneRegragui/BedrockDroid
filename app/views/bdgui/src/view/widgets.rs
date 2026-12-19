//! Pixel-styled widgets and small formatting helpers.

use super::theme::{
    ACCENT, ACCENT_DIM, ACCENT_HOVER, DANGER, MUTED, OK, PIXEL_BLACK, SURFACE_ALT, TEXT,
};
use crate::model::Component;
use eframe::egui;

pub(super) struct PixelButton<'a> {
    text: &'a str,
    fill: egui::Color32,
    hover_fill: egui::Color32,
    font_size: f32,
    min_size: egui::Vec2,
}

impl<'a> PixelButton<'a> {
    pub(super) fn new(
        text: &'a str,
        fill: egui::Color32,
        hover_fill: egui::Color32,
        font_size: f32,
    ) -> Self {
        Self {
            text,
            fill,
            hover_fill,
            font_size,
            min_size: egui::Vec2::ZERO,
        }
    }

    pub(super) fn min_size(mut self, size: egui::Vec2) -> Self {
        self.min_size = size;
        self
    }
}

impl egui::Widget for PixelButton<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let font_id = egui::FontId::new(self.font_size, egui::FontFamily::Proportional);
        let galley =
            ui.painter()
                .layout_no_wrap(self.text.to_owned(), font_id, egui::Color32::WHITE);
        let padding = egui::vec2(16.0, 9.0);
        let desired = egui::vec2(
            (galley.size().x + padding.x * 2.0).max(self.min_size.x),
            (galley.size().y + padding.y * 2.0).max(self.min_size.y),
        );
        let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click());
        let enabled = ui.is_enabled();
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let fill = pixel_fill(self.fill, self.hover_fill, enabled, hovered, pressed);
        let text_color = pixel_text_color(enabled);

        if ui.is_rect_visible(rect) {
            paint_pixel_surface(ui.painter(), rect, fill);
            let face = rect.shrink(5.0);
            let text_pos = (face.center() - galley.size() * 0.5).round();
            ui.painter()
                .galley_with_override_text_color(text_pos, galley, text_color);
        }

        if enabled {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        }
    }
}

fn pixel_fill(
    fill: egui::Color32,
    hover_fill: egui::Color32,
    enabled: bool,
    hovered: bool,
    pressed: bool,
) -> egui::Color32 {
    if !enabled {
        fill.gamma_multiply(0.4)
    } else if pressed {
        fill.gamma_multiply(0.75)
    } else if hovered {
        hover_fill
    } else {
        fill
    }
}

fn pixel_text_color(enabled: bool) -> egui::Color32 {
    if enabled {
        egui::Color32::WHITE
    } else {
        egui::Color32::WHITE.gamma_multiply(0.5)
    }
}

fn paint_pixel_surface(painter: &egui::Painter, rect: egui::Rect, fill: egui::Color32) {
    painter.rect_filled(rect, egui::CornerRadius::ZERO, PIXEL_BLACK);
    let inner = rect.shrink(2.0);
    painter.rect_filled(inner, egui::CornerRadius::ZERO, fill);
    let bevel = 3.0;
    if inner.width() > bevel * 2.0 && inner.height() > bevel * 2.0 {
        let light = fill.gamma_multiply(1.35);
        let dark = fill.gamma_multiply(0.55);
        painter.rect_filled(
            egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), bevel)),
            egui::CornerRadius::ZERO,
            light,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(inner.min, egui::vec2(bevel, inner.height())),
            egui::CornerRadius::ZERO,
            light,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(inner.left(), inner.bottom() - bevel),
                egui::vec2(inner.width(), bevel),
            ),
            egui::CornerRadius::ZERO,
            dark,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(inner.right() - bevel, inner.top()),
                egui::vec2(bevel, inner.height()),
            ),
            egui::CornerRadius::ZERO,
            dark,
        );
        painter.rect_filled(inner.shrink(bevel), egui::CornerRadius::ZERO, fill);
    }
}

/// Pixel-styled drop-down arrow for a split button.
///
/// The triangle is painted as a shape instead of a font glyph: the bundled
/// fonts do not reliably contain `U+25BE`, which made the previous arrow
/// invisible.
pub(super) fn menu_arrow<R>(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();

    if ui.is_rect_visible(rect) {
        let fill = pixel_fill(ACCENT, ACCENT_HOVER, enabled, hovered, pressed);
        paint_pixel_surface(ui.painter(), rect, fill);
        let center = rect.center() + egui::vec2(0.0, 1.0);
        let half_width = 5.5;
        let half_height = 3.5;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(center.x - half_width, center.y - half_height),
                egui::pos2(center.x + half_width, center.y - half_height),
                egui::pos2(center.x, center.y + half_height),
            ],
            pixel_text_color(enabled),
            egui::Stroke::NONE,
        ));
    }

    if !enabled {
        return None;
    }

    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Launch options");
    egui::Popup::menu(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .width(260.0)
        .show(content)
        .map(|inner| inner.inner)
}

pub(super) fn primary_button(text: &str) -> PixelButton<'_> {
    PixelButton::new(text, ACCENT, ACCENT_HOVER, 13.0)
}

pub(super) fn danger_button(text: &str) -> PixelButton<'_> {
    PixelButton::new(text, DANGER, DANGER.gamma_multiply(1.25), 13.0)
}

pub(super) fn play_button() -> PixelButton<'static> {
    PixelButton::new("PLAY", ACCENT, ACCENT_HOVER, 20.0).min_size(egui::vec2(0.0, 48.0))
}

pub(super) fn nav_button(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let text_color = if selected { egui::Color32::WHITE } else { TEXT };
    ui.add_sized(
        egui::vec2(ui.available_width(), 40.0),
        egui::Button::new(egui::RichText::new(label).size(13.0).color(text_color))
            .fill(if selected { ACCENT_DIM } else { SURFACE_ALT })
            .stroke(egui::Stroke::new(2.0, PIXEL_BLACK))
            .corner_radius(egui::CornerRadius::ZERO),
    )
}

pub(super) fn tab_button(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let text_color = if selected { egui::Color32::WHITE } else { TEXT };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(12.0).color(text_color))
            .fill(if selected { ACCENT_DIM } else { SURFACE_ALT })
            .stroke(egui::Stroke::new(
                2.0,
                if selected { ACCENT } else { PIXEL_BLACK },
            ))
            .corner_radius(egui::CornerRadius::ZERO)
            .min_size(egui::vec2(0.0, 36.0)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::NONE
        .fill(color.gamma_multiply(0.18))
        .stroke(egui::Stroke::new(2.0, color.gamma_multiply(0.55)))
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(9.0).strong().color(color));
        });
}

pub(super) fn chip(ui: &mut egui::Ui, text: &str) {
    egui::Frame::NONE
        .fill(SURFACE_ALT)
        .stroke(egui::Stroke::new(1.0, PIXEL_BLACK))
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(10.0).color(TEXT));
        });
}

/// Compact resident-memory readout for live VM usage.
pub(super) fn format_ram(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    #[allow(clippy::cast_precision_loss)]
    let mib = bytes as f64 / MIB;
    if mib >= 1024.0 {
        format!("{:.2} GiB", mib / 1024.0)
    } else {
        format!("{mib:.0} MiB")
    }
}

pub(super) fn orientation_combo(ui: &mut egui::Ui, id: &str, value: &mut String) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(orientation_label(Some(value)))
        .width(190.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, "portrait".to_owned(), "Portrait");
            ui.selectable_value(value, "landscape".to_owned(), "Landscape");
        })
        .response
        .on_hover_text(
            "Applied after boot; the launcher turns off auto-rotation and locks the display.",
        );
}

pub(super) fn orientation_label(value: Option<&str>) -> &'static str {
    match value {
        Some("landscape") => "Landscape",
        _ => "Portrait",
    }
}

pub(super) fn tag_label(tag: Option<&str>) -> &'static str {
    match tag {
        Some("google_apis_playstore") => "Google Play",
        Some("google_apis") => "Google APIs",
        _ => "Android",
    }
}

pub(super) fn component_row(
    ui: &mut egui::Ui,
    label: &str,
    installed: bool,
    detail: Option<&str>,
    install: Option<Component>,
    mut on_install: impl FnMut(Component),
) {
    ui.horizontal(|ui| {
        let (status, color) = if installed {
            ("Installed", OK)
        } else {
            ("Not installed", DANGER)
        };
        badge(ui, status, color);
        ui.label(egui::RichText::new(label).color(TEXT));
        if let Some(detail) = detail {
            ui.label(egui::RichText::new(detail).small().color(MUTED));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(component) = install
                && ui.button("Install").clicked()
            {
                on_install(component);
            }
        });
    });
}
