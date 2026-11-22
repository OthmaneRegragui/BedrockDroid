//! Minecraft-style palette, typography, and painted decorations.

use eframe::egui;

const PIXEL_FONT: &[u8] = include_bytes!("../../assets/Monocraft.ttf");
pub(super) const BG: egui::Color32 = egui::Color32::from_rgb(24, 26, 29);
pub(super) const TOP_BAR: egui::Color32 = egui::Color32::from_rgb(17, 18, 20);
pub(super) const SURFACE: egui::Color32 = egui::Color32::from_rgb(37, 39, 43);
pub(super) const SURFACE_ALT: egui::Color32 = egui::Color32::from_rgb(49, 52, 57);
pub(super) const PIXEL_BLACK: egui::Color32 = egui::Color32::from_rgb(8, 9, 11);
pub(super) const BUTTON: egui::Color32 = egui::Color32::from_rgb(78, 82, 88);
pub(super) const BUTTON_HOVER: egui::Color32 = egui::Color32::from_rgb(98, 103, 110);
pub(super) const ACCENT: egui::Color32 = egui::Color32::from_rgb(60, 133, 39);
pub(super) const ACCENT_HOVER: egui::Color32 = egui::Color32::from_rgb(82, 170, 55);
pub(super) const ACCENT_DIM: egui::Color32 = egui::Color32::from_rgb(42, 84, 31);
pub(super) const TEXT: egui::Color32 = egui::Color32::from_rgb(233, 236, 239);
pub(super) const MUTED: egui::Color32 = egui::Color32::from_rgb(155, 161, 168);
pub(super) const DANGER: egui::Color32 = egui::Color32::from_rgb(196, 74, 74);
pub(super) const OK: egui::Color32 = egui::Color32::from_rgb(120, 210, 140);
pub(super) const WARNING: egui::Color32 = egui::Color32::from_rgb(224, 183, 82);

pub(crate) fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "monocraft".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(PIXEL_FONT)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "monocraft".to_owned());
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (
            egui::TextStyle::Small,
            egui::FontId::new(10.0, egui::FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Body,
            egui::FontId::new(13.0, egui::FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Button,
            egui::FontId::new(13.0, egui::FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Heading,
            egui::FontId::new(20.0, egui::FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Monospace,
            egui::FontId::new(11.0, egui::FontFamily::Monospace),
        ),
    ]
    .into();

    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = SURFACE;
    style.visuals.faint_bg_color = SURFACE_ALT;
    style.visuals.extreme_bg_color = egui::Color32::from_rgb(14, 15, 17);
    style.visuals.code_bg_color = SURFACE_ALT;
    style.visuals.window_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.window_corner_radius = egui::CornerRadius::ZERO;
    style.visuals.menu_corner_radius = egui::CornerRadius::ZERO;
    style.visuals.window_shadow = egui::epaint::Shadow::NONE;
    style.visuals.popup_shadow = egui::epaint::Shadow::NONE;
    style.visuals.selection.bg_fill = ACCENT_DIM;
    style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT_HOVER);
    style.visuals.hyperlink_color = ACCENT_HOVER;
    style.visuals.disabled_alpha = 0.45;

    style.visuals.widgets.noninteractive.bg_fill = SURFACE;
    style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    style.visuals.widgets.inactive.bg_fill = BUTTON;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    style.visuals.widgets.hovered.bg_fill = BUTTON_HOVER;
    style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
    style.visuals.widgets.active.bg_fill = ACCENT_DIM;
    style.visuals.widgets.active.bg_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
    style.visuals.widgets.open.bg_fill = BUTTON_HOVER;
    style.visuals.widgets.open.bg_stroke = egui::Stroke::new(2.0, PIXEL_BLACK);
    style.visuals.widgets.open.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0, TEXT);

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 8.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.scroll.foreground_color = false;
    style.spacing.scroll.floating_width = 4.0;
    style.spacing.scroll.bar_width = 8.0;
    ctx.set_global_style(style);
}

pub(super) fn paint_pixel_background(ui: &egui::Ui) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::ZERO, BG);

    let tile = 16.0;
    let mut y = rect.top();
    let mut row = 0u32;
    while y < rect.bottom() {
        let mut x = rect.left();
        let mut column = 0u32;
        while x < rect.right() {
            let hash = pixel_hash(column, row);
            let color = match hash % 5 {
                0 => egui::Color32::from_rgb(26, 28, 31),
                1 => egui::Color32::from_rgb(23, 25, 28),
                2 => egui::Color32::from_rgb(25, 27, 30),
                _ => BG,
            };
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(tile, tile)),
                egui::CornerRadius::ZERO,
                color,
            );
            if hash.is_multiple_of(6) {
                let fleck_x = match hash % 3 {
                    0 => 4.0,
                    1 => 8.0,
                    _ => 12.0,
                };
                let fleck_y = match (hash >> 3) % 3 {
                    0 => 4.0,
                    1 => 8.0,
                    _ => 12.0,
                };
                let fleck = if hash & 1 == 0 {
                    egui::Color32::from_rgb(30, 32, 36)
                } else {
                    egui::Color32::from_rgb(20, 22, 25)
                };
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(x + fleck_x, y + fleck_y),
                        egui::vec2(4.0, 4.0),
                    ),
                    egui::CornerRadius::ZERO,
                    fleck,
                );
            }
            x += tile;
            column += 1;
        }
        y += tile;
        row += 1;
    }
}

fn pixel_hash(x: u32, y: u32) -> u32 {
    let mut value = x
        .wrapping_mul(3_747_613_393)
        .wrapping_add(y.wrapping_mul(668_265_263));
    value = (value ^ (value >> 13)).wrapping_mul(1_274_126_177);
    value ^ (value >> 16)
}

pub(super) fn paint_top_bar_border(ui: &egui::Ui, rect: egui::Rect) {
    let painter = ui.painter();
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - 2.0),
            egui::vec2(rect.width(), 2.0),
        ),
        egui::CornerRadius::ZERO,
        PIXEL_BLACK,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - 4.0),
            egui::vec2(rect.width(), 2.0),
        ),
        egui::CornerRadius::ZERO,
        ACCENT,
    );
}

pub(super) fn paint_status_bar_border(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 2.0)),
        egui::CornerRadius::ZERO,
        PIXEL_BLACK,
    );
}

pub(super) fn paint_sidebar_border(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.right() - 2.0, rect.top()),
            egui::vec2(2.0, rect.height()),
        ),
        egui::CornerRadius::ZERO,
        PIXEL_BLACK,
    );
}

pub(super) fn card<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let outer = egui::Frame::NONE
        .fill(PIXEL_BLACK)
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            egui::Frame::NONE
                .fill(SURFACE)
                .corner_radius(egui::CornerRadius::ZERO)
                .inner_margin(egui::Margin::same(14))
                .show(ui, add_contents)
        });
    let inner = outer.inner;
    paint_bevel_edges(ui, inner.response.rect, SURFACE, 2.0);
    inner
}

pub(super) fn paint_bevel_edges(ui: &egui::Ui, rect: egui::Rect, fill: egui::Color32, width: f32) {
    let painter = ui.painter();
    let light = fill.gamma_multiply(1.35);
    let dark = fill.gamma_multiply(0.55);
    painter.rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), width)),
        egui::CornerRadius::ZERO,
        light,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height())),
        egui::CornerRadius::ZERO,
        light,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - width),
            egui::vec2(rect.width(), width),
        ),
        egui::CornerRadius::ZERO,
        dark,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.right() - width, rect.top()),
            egui::vec2(width, rect.height()),
        ),
        egui::CornerRadius::ZERO,
        dark,
    );
}

pub(super) fn section_heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(egui::RichText::new(title).size(15.0).strong().color(TEXT));
    ui.label(egui::RichText::new(subtitle).small().color(MUTED));
}
