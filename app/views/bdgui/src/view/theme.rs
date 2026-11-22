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

const PIXEL_BACKGROUND_ID: &str = "bd-pixel-background";

/// Paint the pixel pattern from a cached texture.
///
/// The old immediate-mode version issued one `rect_filled` per 16px tile
/// (~4,000 shapes per frame at the default window size). Building the pattern
/// once per window size turns that into a single textured quad per frame.
pub(super) fn paint_pixel_background(ctx: &egui::Context, ui: &egui::Ui) {
    let rect = ui.max_rect();
    let size = rect.size();
    let cache_id = egui::Id::unique(PIXEL_BACKGROUND_ID);
    // Do not call `load_texture` (which takes egui's write lock) while holding
    // `data_mut`'s lock on the same context — that would deadlock.
    let cached: Option<(egui::TextureHandle, egui::Vec2)> =
        ctx.data_mut(|data| data.get_temp(cache_id));
    let texture = match cached {
        Some((handle, cached_size)) if cached_size == size => handle,
        _ => {
            let max_side = ctx.input(|input| input.max_texture_side);
            let image = build_background_image(size, max_side);
            let handle =
                ctx.load_texture(PIXEL_BACKGROUND_ID, image, egui::TextureOptions::NEAREST);
            ctx.data_mut(|data| data.insert_temp(cache_id, (handle.clone(), size)));
            handle
        }
    };
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn build_background_image(size: egui::Vec2, max_side: usize) -> egui::ColorImage {
    // Screen-space dimensions are non-negative; clamp to the GPU texture limit
    // so very large monitors fall back to a slightly scaled pattern.
    let width = (size.x.ceil().max(1.0) as usize).min(max_side);
    let height = (size.y.ceil().max(1.0) as usize).min(max_side);
    let mut pixels = vec![BG; width * height];
    let tile = 16usize;

    for row in 0..height.div_ceil(tile) {
        for column in 0..width.div_ceil(tile) {
            let hash = pixel_hash(column as u32, row as u32);
            let color = match hash % 5 {
                0 => egui::Color32::from_rgb(26, 28, 31),
                1 => egui::Color32::from_rgb(23, 25, 28),
                2 => egui::Color32::from_rgb(25, 27, 30),
                _ => BG,
            };
            let top = row * tile;
            let left = column * tile;
            let right = (left + tile).min(width);
            for y in top..(top + tile).min(height) {
                pixels[y * width + left..y * width + right].fill(color);
            }
            if hash.is_multiple_of(6) {
                let fleck_x = match hash % 3 {
                    0 => 4,
                    1 => 8,
                    _ => 12,
                };
                let fleck_y = match (hash >> 3) % 3 {
                    0 => 4,
                    1 => 8,
                    _ => 12,
                };
                let fleck = if hash & 1 == 0 {
                    egui::Color32::from_rgb(30, 32, 36)
                } else {
                    egui::Color32::from_rgb(20, 22, 25)
                };
                for dy in 0..4 {
                    let y = top + fleck_y + dy;
                    if y >= height {
                        break;
                    }
                    for dx in 0..4 {
                        let x = left + fleck_x + dx;
                        if x < width {
                            pixels[y * width + x] = fleck;
                        }
                    }
                }
            }
        }
    }
    egui::ColorImage {
        size: [width, height],
        source_size: egui::vec2(width as f32, height as f32),
        pixels,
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
