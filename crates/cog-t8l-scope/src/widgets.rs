//! Small drawing helpers shared by the tabs: badges, value bars, the empty, loading and
//! offline states of the house style, and section frames.

use cog_gamepad_map::profile::Button;
use eframe::egui::{self, Color32, RichText};

use crate::model::{Badge, Tone};
use crate::theme;

/// The XInput buttons in display order, with the label shown for each.
pub const XINPUT_BUTTONS: [(Button, &str); 15] = [
    (Button::A, "A"),
    (Button::B, "B"),
    (Button::X, "X"),
    (Button::Y, "Y"),
    (Button::LeftShoulder, "LB"),
    (Button::RightShoulder, "RB"),
    (Button::Back, "Back"),
    (Button::Start, "Start"),
    (Button::Guide, "Guide"),
    (Button::LeftThumb, "L3"),
    (Button::RightThumb, "R3"),
    (Button::DpadUp, "Up"),
    (Button::DpadDown, "Down"),
    (Button::DpadLeft, "Left"),
    (Button::DpadRight, "Right"),
];

/// The colour of a tone. Colour only reinforces the words; every badge says its state.
#[must_use]
pub fn tone_color(t: Tone) -> Color32 {
    match t {
        Tone::Ok => theme::OK,
        Tone::Warn => theme::WARN,
        Tone::Crit => theme::CRIT,
        Tone::Dim => theme::TEXT_DIM,
    }
}

/// A status chip: the tone's word first, then the label.
pub fn badge(ui: &mut egui::Ui, b: &Badge) {
    let word = match b.tone {
        Tone::Ok => "OK",
        Tone::Warn => "CHECK",
        Tone::Crit => "FAIL",
        Tone::Dim => "-",
    };
    egui::Frame::new()
        .fill(theme::BG_SURFACE)
        .stroke(egui::Stroke::new(1.0, tone_color(b.tone)))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("{word}  {}", b.label))
                    .color(tone_color(b.tone))
                    .small(),
            );
        });
}

/// Italic dim text for a state that is still arriving. No spinner.
pub fn loading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).italics().color(theme::TEXT_DIM));
}

/// Italic dim text for a state with nothing in it, with the way to fill it.
pub fn empty(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).italics().color(theme::TEXT_DIM));
}

/// A failed-or-offline state: a critical chip and a monospace remedy.
pub fn offline(ui: &mut egui::Ui, what: &str, remedy: &str) {
    badge(
        ui,
        &Badge {
            tone: Tone::Crit,
            label: what.to_string(),
        },
    );
    ui.label(
        RichText::new(remedy)
            .monospace()
            .color(theme::TEXT_SECONDARY),
    );
}

/// A titled group.
pub fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::BG_SURFACE)
        .stroke(egui::Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
        ))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong().color(theme::TEXT_SECONDARY));
            add(ui);
        });
}

/// A horizontal value bar over `lo..=hi` with a centre mark at the middle of the range. A
/// `None` value is drawn empty and labelled `null`: the source said it has no number.
pub fn bar(ui: &mut egui::Ui, label: &str, value: Option<f64>, lo: f64, hi: f64) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [88.0, 18.0],
            egui::Label::new(
                RichText::new(label)
                    .monospace()
                    .color(theme::TEXT_SECONDARY),
            ),
        );
        let (rect, _) = ui.allocate_exact_size(egui::vec2(180.0, 16.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 3.0, theme::BG_APP);
        let at =
            |v: f64| rect.left() + (((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32) * rect.width();
        let mid = at((lo + hi) / 2.0);
        if let Some(v) = value {
            let x = at(v);
            // A bipolar range fills from the centre; a unipolar one from the left edge.
            let (a, b) = if lo < 0.0 {
                (mid.min(x), mid.max(x))
            } else {
                (rect.left(), x)
            };
            p.rect_filled(
                egui::Rect::from_min_max(egui::pos2(a, rect.top()), egui::pos2(b, rect.bottom())),
                3.0,
                theme::OK,
            );
        }
        p.line_segment(
            [egui::pos2(mid, rect.top()), egui::pos2(mid, rect.bottom())],
            egui::Stroke::new(1.0, theme::TEXT_DIM),
        );
        let text = value.map_or_else(|| "null".to_string(), |v| format!("{v:+.3}"));
        ui.label(RichText::new(text).monospace().color(if value.is_some() {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_DIM
        }));
    });
}

/// A pressed or released button, as words plus colour.
pub fn lamp(ui: &mut egui::Ui, label: &str, on: bool) {
    let (text, color) = if on {
        (format!("{label} ON"), theme::OK)
    } else {
        (format!("{label} off"), theme::TEXT_DIM)
    };
    ui.label(RichText::new(text).monospace().color(color));
}

/// A name and a value on one row, the value in monospace.
pub fn field(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.label(RichText::new(name).color(theme::TEXT_SECONDARY));
    ui.label(RichText::new(value).monospace());
    ui.end_row();
}
