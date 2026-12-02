//! The WeftOS house style for a native egui surface: the tokens of `docs/DESIGN.md` (dark
//! only, accent for focus and selection only, 1 px strokes, 4 px radius, 22 px hit targets,
//! no pure white or black). Every colour literal in the crate lives in this file.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

pub const BG_APP: Color32 = Color32::from_rgb(0x08, 0x08, 0x0A);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x0E, 0x0E, 0x12);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x16, 0x16, 0x1C);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x20, 0x20, 0x28);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x36);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xE0, 0xDE, 0xE8);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xAA, 0xA8, 0xB4);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x70, 0x6E, 0x7A);
pub const ACCENT: Color32 = Color32::from_rgb(0xC4, 0xA2, 0x5C);
pub const OK: Color32 = Color32::from_rgb(0x6E, 0xC8, 0x96);
pub const WARN: Color32 = Color32::from_rgb(0xDC, 0xAF, 0x55);
pub const CRIT: Color32 = Color32::from_rgb(0xDC, 0x5F, 0x5F);

const RADIUS: u8 = 4;
const RADIUS_WINDOW: u8 = 8;

fn stroke_hair() -> Stroke {
    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 14))
}

fn stroke_soft() -> Stroke {
    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24))
}

/// Install the theme. Dark only: the preference is pinned so the OS setting cannot undo it.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(style);
}

fn style(s: &mut egui::Style) {
    s.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(18.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();
    s.spacing.item_spacing = egui::vec2(6.0, 6.0);
    s.spacing.button_padding = egui::vec2(10.0, 5.0);
    s.spacing.indent = 14.0;
    s.spacing.interact_size = egui::vec2(22.0, 22.0);

    let v = &mut s.visuals;
    v.dark_mode = true;
    v.override_text_color = Some(TEXT_PRIMARY);
    v.panel_fill = BG_PANEL;
    v.window_fill = BG_SURFACE;
    v.extreme_bg_color = BG_APP;
    v.faint_bg_color = BG_SURFACE;
    v.code_bg_color = BG_APP;
    v.window_corner_radius = CornerRadius::same(RADIUS_WINDOW);
    v.window_stroke = stroke_soft();
    v.menu_corner_radius = CornerRadius::same(RADIUS);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = CRIT;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xC4, 0xA2, 0x5C, 80);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG_PANEL;
    w.noninteractive.weak_bg_fill = BG_PANEL;
    w.noninteractive.bg_stroke = stroke_hair();
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
    w.inactive.bg_fill = BG_SURFACE;
    w.inactive.weak_bg_fill = BG_SURFACE;
    w.inactive.bg_stroke = stroke_soft();
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    w.hovered.bg_fill = BG_HOVER;
    w.hovered.weak_bg_fill = BG_HOVER;
    w.hovered.bg_stroke = stroke_soft();
    w.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    w.active.bg_fill = BG_ACTIVE;
    w.active.weak_bg_fill = BG_ACTIVE;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    w.open.bg_fill = BG_ACTIVE;
    w.open.weak_bg_fill = BG_ACTIVE;
    for wv in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        wv.corner_radius = CornerRadius::same(RADIUS);
        // Hover and press change the fill only; nothing grows or moves.
        wv.expansion = 0.0;
    }
}
