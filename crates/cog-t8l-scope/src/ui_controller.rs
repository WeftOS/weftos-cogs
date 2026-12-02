//! The Controller tab: the raw `gamepad.frame.v1` axes and buttons beside the
//! `gamepad.mapped.v1` output, health and provenance badges, and the deadzone, curve and
//! calibration of the active profile.

use cog_gamepad_map::profile::{AxisMap, Input};
use eframe::egui::{self, RichText};
use web_time::Instant;

use crate::app::App;
use crate::model::{FrameView, MappedView};
use crate::{theme, widgets};

/// Largest deadzone the mapper accepts is just under 1.
const DEADZONE_MAX: f64 = 0.99;

impl App {
    pub(crate) fn controller_tab(&mut self, ui: &mut egui::Ui) {
        if !self.chain.is_running() {
            widgets::offline(ui, "not connected", "pick a source above and press Start");
            return;
        }
        let now = Instant::now();
        let (source, mapper, provenance) = (
            self.live.source_badge(now),
            self.live.mapper_badge(now),
            self.live.provenance_badge(),
        );
        ui.horizontal_wrapped(|ui| {
            widgets::badge(ui, &source);
            widgets::badge(ui, &provenance);
            widgets::badge(ui, &mapper);
            if self.live.pad_reports > 0 {
                ui.label(
                    RichText::new(format!("virtual pad: {} reports", self.live.pad_reports))
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
            }
        });
        ui.add_space(6.0);
        let (frame, mapped) = (self.live.frame.clone(), self.live.mapped.clone());
        ui.columns(2, |cols| {
            widgets::section(
                &mut cols[0],
                "Raw input (gamepad.frame.v1)",
                |ui| match &frame {
                    Some(f) => raw_panel(ui, f),
                    None => widgets::loading(ui, "Waiting for the first frame..."),
                },
            );
            widgets::section(
                &mut cols[1],
                "Mapped output (gamepad.mapped.v1)",
                |ui| match &mapped {
                    Some(m) => mapped_panel(ui, m),
                    None => widgets::empty(ui, "No mapped frames yet."),
                },
            );
        });
        ui.add_space(6.0);
        self.profile_editor(ui);
    }

    fn profile_editor(&mut self, ui: &mut egui::Ui) {
        let (mut apply, mut save, mut save_as) = (false, false, false);
        let mut working = self.active.clone();
        widgets::section(ui, "Active profile", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&working.name).strong());
                if working.profile != working.applied {
                    ui.label(
                        RichText::new("edited, not applied")
                            .italics()
                            .color(theme::WARN),
                    );
                }
            });
            let axes = &mut working.profile.axes;
            for (name, slot) in [
                ("lx", &mut axes.lx),
                ("ly", &mut axes.ly),
                ("rx", &mut axes.rx),
                ("ry", &mut axes.ry),
                ("lt", &mut axes.lt),
                ("rt", &mut axes.rt),
            ] {
                egui::CollapsingHeader::new(RichText::new(format!("axis {name}")).monospace())
                    .id_salt(format!("axis_{name}"))
                    .default_open(false)
                    .show(ui, |ui| match slot {
                        Some(m) => {
                            axis_editor(ui, name, m);
                            if ui.button("Unmap this axis").clicked() {
                                *slot = None;
                            }
                        }
                        None => {
                            widgets::empty(ui, "Not mapped: this output stays at zero.");
                            if ui.button("Map it").clicked() {
                                *slot = Some(AxisMap::from_code(0));
                            }
                        }
                    });
            }
            ui.horizontal_wrapped(|ui| {
                apply = ui
                    .button("Apply to mapper")
                    .on_hover_text("changes what the running mapper does; nothing is stored")
                    .clicked();
                save = ui
                    .button("Save")
                    .on_hover_text("stores the profile under its name")
                    .clicked();
                ui.add(egui::TextEdit::singleline(&mut working.save_as).desired_width(140.0));
                save_as = ui.button("Save as").clicked();
            });
        });
        self.active = working;
        if apply {
            self.apply_active();
        }
        if save {
            let name = self.active.name.clone();
            self.save_active(&name);
        }
        if save_as {
            let name = self.active.save_as.clone();
            self.save_active(&name);
        }
    }
}

fn raw_panel(ui: &mut egui::Ui, f: &FrameView) {
    if f.axes.is_empty() && f.buttons.is_empty() && f.hats.is_empty() {
        let why = f.hint.as_deref().unwrap_or("the source sent no values");
        widgets::empty(ui, &format!("{}: {why}", f.health));
        return;
    }
    if !f.device.is_empty() {
        ui.label(
            RichText::new(&f.device)
                .small()
                .color(theme::TEXT_SECONDARY),
        );
    }
    for (i, v) in f.axes.iter().enumerate() {
        let code = f
            .axis_codes
            .get(i)
            .copied()
            .map_or(i.to_string(), |c| c.to_string());
        widgets::bar(ui, &format!("axis {code}"), *v, -1.0, 1.0);
    }
    if !f.buttons.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, on) in f.buttons.iter().enumerate() {
                let code = f
                    .button_codes
                    .get(i)
                    .copied()
                    .map_or(i.to_string(), |c| c.to_string());
                widgets::lamp(ui, &format!("b{code}"), *on);
            }
        });
    }
    for (i, [x, y]) in f.hats.iter().enumerate() {
        ui.label(RichText::new(format!("hat {i}: x {x:+}, y {y:+}")).monospace());
    }
}

fn mapped_panel(ui: &mut egui::Ui, m: &MappedView) {
    ui.label(
        RichText::new(format!("profile {}  ({})", m.profile, m.provenance))
            .small()
            .color(theme::TEXT_SECONDARY),
    );
    for (n, v) in [("lx", m.lx), ("ly", m.ly), ("rx", m.rx), ("ry", m.ry)] {
        widgets::bar(ui, n, Some(v), -1.0, 1.0);
    }
    for (n, v) in [("lt", m.lt), ("rt", m.rt)] {
        widgets::bar(ui, n, Some(v), 0.0, 1.0);
    }
    ui.horizontal_wrapped(|ui| {
        for (b, label) in widgets::XINPUT_BUTTONS {
            widgets::lamp(ui, label, m.buttons & b.bit() != 0);
        }
    });
}

fn axis_editor(ui: &mut egui::Ui, name: &str, m: &mut AxisMap) {
    ui.horizontal(|ui| {
        let (mut by_code, mut n) = match m.input {
            Input::Code(c) => (true, u64::from(c)),
            Input::Index(i) => (false, i as u64),
        };
        ui.selectable_value(&mut by_code, true, "code")
            .on_hover_text("the platform code in the frame's axis_codes (preferred)");
        ui.selectable_value(&mut by_code, false, "index")
            .on_hover_text("position in the frame's axes (fallback)");
        ui.add(egui::DragValue::new(&mut n).range(0..=255));
        m.input = if by_code {
            Input::Code(u32::try_from(n).unwrap_or(0))
        } else {
            Input::Index(usize::try_from(n).unwrap_or(0))
        };
        ui.checkbox(&mut m.invert, "invert");
    });
    egui::Grid::new(format!("axis_grid_{name}"))
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("deadzone");
            ui.add(egui::Slider::new(&mut m.deadzone, 0.0..=DEADZONE_MAX).fixed_decimals(2));
            ui.end_row();
            ui.label("curve");
            ui.add(
                egui::Slider::new(&mut m.curve, 0.1..=10.0)
                    .logarithmic(true)
                    .fixed_decimals(2),
            );
            ui.end_row();
            ui.label("calibration min");
            ui.add(
                egui::DragValue::new(&mut m.calibration.min)
                    .speed(0.005)
                    .range(-2.0..=2.0)
                    .fixed_decimals(3),
            );
            ui.end_row();
            ui.label("calibration centre");
            ui.add(
                egui::DragValue::new(&mut m.calibration.center)
                    .speed(0.005)
                    .range(-2.0..=2.0)
                    .fixed_decimals(3),
            );
            ui.end_row();
            ui.label("calibration max");
            ui.add(
                egui::DragValue::new(&mut m.calibration.max)
                    .speed(0.005)
                    .range(-2.0..=2.0)
                    .fixed_decimals(3),
            );
            ui.end_row();
        });
    ui.label(
        RichText::new("The calibration needs min < centre < max; Apply refuses anything else.")
            .small()
            .color(theme::TEXT_DIM),
    );
}
