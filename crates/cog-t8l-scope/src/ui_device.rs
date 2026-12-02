//! The Device tab: the radio's identity and state, the settings form with its diff preview,
//! trim reset, the calibration steps, Bind (shown disabled) and the event log. Every write is
//! held by the confirm bar; reads go straight out.

use eframe::egui::{self, RichText};
use serde_json::Value;

use crate::actions::{Action, BIND_DISABLED_REASON};
use crate::app::App;
use crate::chain::{ChildKind, ChildStatus};
use crate::model::{Badge, Tone};
use crate::settings::{self, SettingsDraft};
use crate::{theme, widgets};

/// A JSON scalar as text; `-` for anything absent.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.to_string(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(", "),
        _ => "-".to_string(),
    }
}

fn pick_u8(ui: &mut egui::Ui, id: &str, value: &mut u8, options: &[u8]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.to_string())
        .width(60.0)
        .show_ui(ui, |ui| {
            for o in options {
                ui.selectable_value(value, *o, o.to_string());
            }
        });
}

impl App {
    pub(crate) fn device_tab(&mut self, ui: &mut egui::Ui) {
        if !self.chain.is_running() {
            widgets::offline(ui, "not connected", "pick a source above and press Start");
            return;
        }
        match self.live.children.get(&ChildKind::T8lLink) {
            None => {
                widgets::empty(
                    ui,
                    "This source has no T8L link. Choose a T8L source above to configure the radio.",
                );
                return;
            }
            Some(s) if *s != ChildStatus::Running => {
                widgets::offline(
                    ui,
                    &format!("cog-t8l-link {s}"),
                    "press Stop, then Start; the cog's messages are in the log below",
                );
                self.log_section(ui);
                return;
            }
            Some(_) => {}
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.cancel();
        }
        self.confirm_bar(ui);
        let Some(state) = self.live.state.clone() else {
            widgets::loading(ui, "Waiting for the radio to answer...");
            return;
        };
        self.identity_section(ui, &state);
        ui.add_space(6.0);
        self.settings_section(ui);
        ui.add_space(6.0);
        self.trim_section(ui, &state);
        ui.add_space(6.0);
        self.calibration_section(ui, &state);
        ui.add_space(6.0);
        self.bind_section(ui);
        ui.add_space(6.0);
        self.events_section(ui);
    }

    fn confirm_bar(&mut self, ui: &mut egui::Ui) {
        let Some(action) = self.device.gate.pending().cloned() else {
            return;
        };
        egui::Frame::new()
            .fill(theme::BG_ACTIVE)
            .stroke(egui::Stroke::new(1.0, theme::ACCENT))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new(action.title()).strong());
                if let Action::WriteSettings { changes, .. } = &action {
                    for c in changes {
                        ui.label(
                            RichText::new(format!("{}: {} -> {}", c.name, c.from, c.to))
                                .monospace(),
                        );
                    }
                }
                ui.label(
                    RichText::new("This writes to the radio. Esc cancels.")
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    if ui.button("Confirm write").clicked() {
                        self.confirm();
                    }
                    if ui.button("Cancel").clicked() {
                        self.cancel();
                    }
                });
            });
        ui.add_space(6.0);
    }

    fn identity_section(&self, ui: &mut egui::Ui, state: &Value) {
        let info = &state["device_info"];
        let st = &state["status"];
        widgets::section(ui, "Radio", |ui| {
            if let Some(e) = state["error"].as_str() {
                widgets::badge(
                    ui,
                    &Badge {
                        tone: Tone::Crit,
                        label: format!("link error: {e}"),
                    },
                );
            }
            if state["simulated"] == true {
                widgets::badge(
                    ui,
                    &Badge {
                        tone: Tone::Warn,
                        label: "simulated radio, not hardware".into(),
                    },
                );
            }
            egui::Grid::new("t8l_identity")
                .num_columns(2)
                .show(ui, |ui| {
                    widgets::field(ui, "connected", &text(&state["connected"]));
                    widgets::field(ui, "port", &text(&state["device"]));
                    widgets::field(ui, "baud", &text(&state["baud"]));
                    widgets::field(ui, "device", &text(&info["device_name"]));
                    widgets::field(ui, "company", &text(&info["company"]));
                    widgets::field(ui, "firmware", &text(&info["firmware_version"]));
                    widgets::field(ui, "ELRS firmware", &text(&info["elrs_firmware"]));
                    widgets::field(ui, "serial", &text(&info["serial"]));
                    widgets::field(ui, "bound", &text(&st["bound"]));
                    widgets::field(
                        ui,
                        "TX battery",
                        &format!("{} %", text(&st["tx_battery_percent"])),
                    );
                    widgets::field(
                        ui,
                        "RSSI down / up (raw)",
                        &format!(
                            "{} / {}",
                            text(&st["downlink_rssi_raw"]),
                            text(&st["uplink_rssi_raw"])
                        ),
                    );
                });
        });
    }

    fn settings_section(&mut self, ui: &mut egui::Ui) {
        let (base, draft) = (self.device.base.clone(), self.device.draft.clone());
        let (mut read, mut revert, mut apply) = (false, false, false);
        let mut edited = draft.clone();
        widgets::section(ui, "Settings", |ui| {
            let (Some(base), Some(draft)) = (&base, edited.as_mut()) else {
                widgets::empty(
                    ui,
                    "The radio has not reported its settings yet. Press Read settings.",
                );
                read = ui.button("Read settings").clicked();
                return;
            };
            Self::settings_form(ui, draft);
            let changes = draft.diff(base);
            if changes.is_empty() {
                widgets::empty(ui, "No edits: the form matches the radio.");
            } else {
                ui.label(
                    RichText::new("Preview of what Apply would write").color(theme::TEXT_SECONDARY),
                );
                egui::Grid::new("t8l_diff")
                    .num_columns(3)
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(RichText::new("setting").small());
                        ui.label(RichText::new("radio").small());
                        ui.label(RichText::new("new").small());
                        ui.end_row();
                        for c in &changes {
                            ui.label(RichText::new(c.name).monospace());
                            ui.label(RichText::new(&c.from).monospace());
                            ui.label(RichText::new(&c.to).monospace().color(theme::ACCENT));
                            ui.end_row();
                        }
                    });
            }
            ui.horizontal(|ui| {
                read = ui.button("Read settings").clicked();
                revert = ui
                    .add_enabled(!changes.is_empty(), egui::Button::new("Revert edits"))
                    .clicked();
                apply = ui
                    .add_enabled(!changes.is_empty(), egui::Button::new("Apply..."))
                    .on_hover_text("asks for a confirm click before anything is written")
                    .clicked();
            });
        });
        self.device.draft = edited;
        if read {
            self.send_read("read_settings");
        }
        if revert {
            self.revert_settings();
        }
        if apply {
            self.request_settings_write();
        }
    }

    fn settings_form(ui: &mut egui::Ui, d: &mut SettingsDraft) {
        egui::Grid::new("t8l_settings")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("volume (0 to 25)");
                ui.add(egui::DragValue::new(&mut d.volume).range(settings::VOLUME));
                ui.end_row();
                if let Some(m) = d.stick_mode.as_mut() {
                    ui.label("stick mode (1 to 4)");
                    pick_u8(ui, "stick_mode", m, &[1, 2, 3, 4]);
                    ui.end_row();
                }
                for (i, name) in settings::KEY_NAMES.iter().enumerate() {
                    ui.label(format!("key {name} mode"));
                    pick_u8(
                        ui,
                        &format!("key_{i}"),
                        &mut d.key_modes[i],
                        &settings::KEY_MODES,
                    );
                    ui.end_row();
                }
                ui.label("RX loss warning");
                ui.checkbox(&mut d.rx_loss_warning, "");
                ui.end_row();
                ui.label("low power warning");
                ui.checkbox(&mut d.low_power_warning, "");
                ui.end_row();
                ui.label("power-on time (0.1 s)");
                ui.add(egui::DragValue::new(&mut d.power_on_time).range(0..=255));
                ui.end_row();
                ui.label("RX voltage delay (s)");
                ui.add(egui::DragValue::new(&mut d.rx_voltage_delay_s).range(0..=255));
                ui.end_row();
                ui.label("RX voltage offset");
                ui.add(egui::DragValue::new(&mut d.rx_voltage_offset).range(-128..=127));
                ui.end_row();
                ui.label("dynamic power key (0 to 6)");
                pick_u8(
                    ui,
                    "dyn_power",
                    &mut d.dynamic_power_key,
                    &[0, 1, 2, 3, 4, 5, 6],
                );
                ui.end_row();
            });
    }

    fn trim_section(&mut self, ui: &mut egui::Ui, state: &Value) {
        let t = &state["trim_centre"];
        let mut reset = false;
        widgets::section(ui, "Trims", |ui| {
            if t.is_object() {
                egui::Grid::new("t8l_trim").num_columns(2).show(ui, |ui| {
                    widgets::field(ui, "stick centres", &text(&t["centre"]));
                    widgets::field(ui, "trims", &text(&t["trim"]));
                });
            } else {
                widgets::empty(ui, "The radio has not reported its trims.");
            }
            reset = ui
                .button("Trim reset...")
                .on_hover_text("asks for a confirm click")
                .clicked();
        });
        if reset {
            self.request(Action::TrimReset);
        }
    }

    fn calibration_section(&mut self, ui: &mut egui::Ui, state: &Value) {
        let c = &state["calibration"];
        let ready = c["ready"] == true;
        let sweeping = c["sweeping"] == true;
        let (mut centre, mut sweep, mut done, mut reset) = (false, false, false, false);
        widgets::section(ui, "Stick calibration", |ui| {
            ui.label(RichText::new("1. Hold both sticks at centre and read the centres.  2. Start the sweep and move every stick through its full travel.  3. Write the result.").small().color(theme::TEXT_SECONDARY));
            egui::Grid::new("t8l_cal").num_columns(2).show(ui, |ui| {
                widgets::field(ui, "centres", &text(&c["centres"]));
                widgets::field(ui, "sweeping", &text(&c["sweeping"]));
                widgets::field(ui, "ready to write", &text(&c["ready"]));
            });
            ui.horizontal_wrapped(|ui| {
                centre = ui.button("1  Read centres").clicked();
                sweep = ui
                    .add_enabled(!sweeping, egui::Button::new("2  Start sweep"))
                    .clicked();
                done = ui
                    .add_enabled(ready, egui::Button::new("3  Write calibration..."))
                    .on_hover_text("asks for a confirm click")
                    .clicked();
                reset = ui.button("Reset sweep").clicked();
            });
        });
        if centre {
            self.send_calibrate("centre");
        }
        if sweep {
            self.send_calibrate("sweep");
        }
        if done {
            self.request(Action::CalibrateDone);
        }
        if reset {
            self.send_calibrate("reset");
        }
    }

    fn bind_section(&self, ui: &mut egui::Ui) {
        widgets::section(ui, "Bind", |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled(false, egui::Button::new("Bind"));
                ui.label(
                    RichText::new(format!("not available: {BIND_DISABLED_REASON}"))
                        .italics()
                        .color(theme::TEXT_DIM),
                );
            });
        });
    }

    fn events_section(&self, ui: &mut egui::Ui) {
        widgets::section(ui, "Command results (t8l.event.v1)", |ui| {
            if self.live.events.is_empty() {
                widgets::empty(ui, "No commands sent yet.");
                return;
            }
            egui::Grid::new("t8l_events")
                .num_columns(5)
                .striped(true)
                .show(ui, |ui| {
                    for e in self.live.events.iter().rev().take(12) {
                        let ok = e["status"] == "ok";
                        let tone = if ok { Tone::Ok } else { Tone::Crit };
                        ui.label(
                            RichText::new(if ok { "OK" } else { "ERROR" })
                                .color(widgets::tone_color(tone)),
                        );
                        ui.label(RichText::new(text(&e["cmd"])).monospace());
                        ui.label(
                            RichText::new(text(&e["id"]))
                                .monospace()
                                .color(theme::TEXT_DIM),
                        );
                        ui.label(RichText::new(text(&e["reason"])).monospace());
                        let detail = match &e["detail"] {
                            Value::String(s) => s.clone(),
                            Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        ui.label(
                            RichText::new(detail.chars().take(120).collect::<String>())
                                .small()
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.end_row();
                    }
                });
        });
    }

    pub(crate) fn log_section(&self, ui: &mut egui::Ui) {
        widgets::section(ui, "Cog messages (stderr)", |ui| {
            if self.live.log.is_empty() {
                widgets::empty(ui, "Nothing yet.");
            }
            for (kind, line) in self.live.log.iter().rev().take(20) {
                ui.label(
                    RichText::new(format!("{}: {line}", kind.cog()))
                        .monospace()
                        .small(),
                );
            }
        });
    }
}
