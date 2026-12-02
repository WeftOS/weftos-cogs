//! The scope's state and the operations the three tabs call. The operations are plain
//! methods (no egui), so the rules they carry (a write is held for a confirm click, a refused
//! command is reported, a started chain gets the right profile) are unit-tested; the tabs
//! only draw and call them.

use std::time::Duration;

use cog_gamepad_map::profile::Profile;
use eframe::egui::{self, RichText};
use serde_json::Value;
use web_time::Instant;

use crate::actions::{Action, Gate, Ids, calibrate_command, read_command};
use crate::chain::{Chain, ChainConfig, ChainEvent, ChildStatus, FrameSource, VirtualOut};
pub use crate::connect::{Caps, Connect, Mode};
use crate::library::{ProfileLibrary, t8l_starter, validated};
use crate::model::{Badge, Live, Tone};
use crate::settings::SettingsDraft;
use crate::{theme, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Device,
    Controller,
    Games,
}

/// A line for the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub tone: Tone,
    pub text: String,
}

/// The mapper's active profile, with the edits not yet applied.
#[derive(Debug, Clone)]
pub struct ActiveProfile {
    pub name: String,
    /// The working copy the Controller tab edits.
    pub profile: Profile,
    /// What the mapper was last told.
    pub applied: Profile,
    /// The user picked it (so starting a chain does not swap it for a source default).
    pub chosen: bool,
    /// Name typed for Save as.
    pub save_as: String,
}

impl ActiveProfile {
    fn of(name: &str, profile: Profile, chosen: bool) -> Self {
        Self {
            name: name.to_string(),
            applied: profile.clone(),
            profile,
            chosen,
            save_as: name.to_string(),
        }
    }

    /// A stored profile the user picked.
    #[must_use]
    pub fn chosen(name: &str, profile: Profile) -> Self {
        Self::of(name, profile, true)
    }

    /// The mapper's built-in profile.
    #[must_use]
    pub fn builtin() -> Self {
        Self::of("default", Profile::standard(), false)
    }

    /// Whether the working copy differs from what the mapper has.
    #[must_use]
    pub fn edited(&self) -> bool {
        self.profile != self.applied
    }
}

/// Device-tab state.
#[derive(Debug, Default)]
pub struct DeviceState {
    pub base: Option<SettingsDraft>,
    pub draft: Option<SettingsDraft>,
    pub gate: Gate,
    pub ids: Ids,
    /// Ids of commands sent and not yet answered.
    pub pending: Vec<String>,
}

/// The scope.
pub struct App {
    pub(crate) chain: Box<dyn Chain>,
    pub(crate) library: Box<dyn ProfileLibrary>,
    pub(crate) caps: Caps,
    pub(crate) live: Live,
    pub(crate) tab: Tab,
    pub(crate) connect: Connect,
    pub(crate) ports: Vec<String>,
    pub(crate) note: Option<Note>,
    pub(crate) device: DeviceState,
    pub(crate) active: ActiveProfile,
    pub(crate) games: crate::ui_games::GamesState,
}

impl App {
    /// An app over `chain` and `library`.
    #[must_use]
    pub fn new(chain: Box<dyn Chain>, library: Box<dyn ProfileLibrary>, caps: Caps) -> Self {
        let mut app = Self {
            chain,
            library,
            caps,
            live: Live::default(),
            tab: Tab::Device,
            connect: Connect {
                mode: Mode::Simulate,
                port: String::new(),
                channels: true,
                virtual_out: VirtualOut::Off,
            },
            ports: Vec::new(),
            note: None,
            device: DeviceState::default(),
            active: ActiveProfile::builtin(),
            games: crate::ui_games::GamesState::default(),
        };
        app.refresh_ports();
        app.refresh_profiles();
        app
    }

    pub(crate) fn say(&mut self, tone: Tone, text: impl Into<String>) {
        self.note = Some(Note {
            tone,
            text: text.into(),
        });
    }

    /// Re-read the serial ports.
    pub fn refresh_ports(&mut self) {
        match crate::ports::list() {
            Ok(p) => self.ports = p,
            Err(e) => {
                self.ports.clear();
                self.say(Tone::Warn, format!("serial ports could not be listed: {e}"));
            }
        }
    }

    /// Start the chain on the current selection.
    pub fn start(&mut self) {
        let cfg = match self.connect.to_config() {
            Ok(c) => c,
            Err(e) => return self.say(Tone::Crit, e),
        };
        self.start_with(&cfg);
    }

    /// Start the chain on `cfg`.
    pub fn start_with(&mut self, cfg: &ChainConfig) {
        if let Err(e) = self.chain.start(cfg) {
            return self.say(Tone::Crit, e.to_string());
        }
        self.live.reset();
        self.device = DeviceState::default();
        if cfg.frames == FrameSource::T8lChannels && !self.active.chosen {
            self.active = ActiveProfile::of("t8l-starter", t8l_starter(), false);
        } else if cfg.frames != FrameSource::T8lChannels && !self.active.chosen {
            self.active = ActiveProfile::builtin();
        }
        if cfg.frames != FrameSource::None {
            let (name, profile) = (self.active.name.clone(), self.active.profile.clone());
            if let Err(e) = self.chain.send_profile(&name, &profile) {
                return self.say(Tone::Crit, format!("profile {name} not applied: {e}"));
            }
            self.active.applied = profile;
        }
        let via = self.chain.describe();
        self.say(Tone::Ok, format!("chain started ({via})"));
    }

    /// Stop the chain.
    pub fn stop(&mut self) {
        self.chain.stop();
        self.say(Tone::Dim, "chain stopped");
    }

    /// Fold in what the chain reported.
    pub fn pump(&mut self, now: Instant) {
        for ev in self.chain.poll() {
            match &ev {
                ChainEvent::State(s) => self.sync_draft(s),
                ChainEvent::Event(e) => self.on_event(e),
                _ => {}
            }
            self.live.apply(ev, now);
        }
    }

    fn sync_draft(&mut self, state: &Value) {
        let next = SettingsDraft::from_state(state);
        if next == self.device.base {
            return;
        }
        // Follow the radio unless the user has edits in the form.
        let untouched = self.device.draft == self.device.base;
        self.device.base = next.clone();
        if untouched || self.device.draft.is_none() {
            self.device.draft = next;
        }
    }

    fn on_event(&mut self, e: &Value) {
        let id = e["id"].as_str().unwrap_or("");
        let mine = self.device.pending.iter().position(|p| p == id);
        let Some(i) = mine else { return };
        self.device.pending.remove(i);
        let cmd = e["cmd"].as_str().unwrap_or("command");
        if e["status"] == "ok" {
            self.say(Tone::Ok, format!("{cmd}: ok"));
        } else {
            let reason = e["reason"].as_str().unwrap_or("error");
            let detail = e["detail"].as_str().unwrap_or("");
            self.say(
                Tone::Crit,
                format!("{cmd} refused or failed: {reason} {detail}"),
            );
        }
    }

    fn send(&mut self, cmd: &Value) {
        let id = cmd["id"].as_str().unwrap_or("").to_string();
        match self.chain.send_command(cmd) {
            Ok(()) => self.device.pending.push(id),
            Err(e) => self.say(Tone::Crit, format!("not sent: {e}")),
        }
    }

    /// `read_settings` or `version`: reads, sent at once.
    pub fn send_read(&mut self, cmd: &'static str) {
        let id = self.device.ids.next_id();
        self.send(&read_command(&id, cmd));
    }

    /// A calibration step that does not write.
    pub fn send_calibrate(&mut self, step: &'static str) {
        let id = self.device.ids.next_id();
        self.send(&calibrate_command(&id, step));
    }

    /// Hold a write for the confirm click. Nothing is sent.
    pub fn request(&mut self, action: Action) {
        self.device.gate.request(action);
    }

    /// Hold the settings edits as a write, or say why they cannot be written.
    pub fn request_settings_write(&mut self) {
        let (Some(base), Some(draft)) = (&self.device.base, &self.device.draft) else {
            return self.say(Tone::Warn, "the radio has not reported its settings yet");
        };
        match Action::write_settings(base, draft) {
            Ok(a) => self.device.gate.request(a),
            Err(e) => self.say(Tone::Warn, e),
        }
    }

    /// The confirm click: send the held write.
    pub fn confirm(&mut self) {
        if let Some(action) = self.device.gate.confirm() {
            let id = self.device.ids.next_id();
            self.send(&action.command(&id));
        }
    }

    /// The cancel click (or Esc).
    pub fn cancel(&mut self) {
        self.device.gate.cancel();
    }

    /// Put the form back to what the radio reports.
    pub fn revert_settings(&mut self) {
        self.device.draft = self.device.base.clone();
    }

    /// Send the working profile to the mapper without storing it.
    pub fn apply_active(&mut self) {
        let p = match validated(&self.active.profile) {
            Ok(p) => p,
            Err(e) => return self.say(Tone::Crit, format!("profile not applied: {e}")),
        };
        let name = self.active.name.clone();
        match self.chain.send_profile(&name, &p) {
            Ok(()) => {
                self.active.applied = p;
                self.say(Tone::Ok, format!("profile {name} applied to the mapper"));
            }
            Err(e) => self.say(Tone::Crit, format!("profile {name} not applied: {e}")),
        }
    }

    /// Store the working profile under `name` and make that its name.
    pub fn save_active(&mut self, name: &str) {
        let p = match validated(&self.active.profile) {
            Ok(p) => p,
            Err(e) => return self.say(Tone::Crit, format!("profile not saved: {e}")),
        };
        match self.library.save(name, &p) {
            Ok(()) => {
                self.active.name = name.to_string();
                self.active.chosen = true;
                self.say(Tone::Ok, format!("profile {name} saved"));
                self.refresh_profiles();
            }
            Err(e) => self.say(Tone::Crit, format!("profile not saved: {e}")),
        }
    }

    // ---- drawing ----

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("T8L scope");
            ui.separator();
            egui::ComboBox::from_id_salt("mode")
                .selected_text(self.connect.mode.label())
                .show_ui(ui, |ui| {
                    for m in Mode::available(self.caps) {
                        ui.selectable_value(&mut self.connect.mode, m, m.label());
                    }
                });
            if self.connect.mode == Mode::T8lPort {
                egui::ComboBox::from_id_salt("port")
                    .selected_text(if self.connect.port.is_empty() {
                        "port"
                    } else {
                        self.connect.port.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for p in &self.ports {
                            ui.selectable_value(&mut self.connect.port, p.clone(), p);
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut self.connect.port)
                        .desired_width(150.0)
                        .hint_text("or type a port"),
                );
                if ui.button("Refresh").clicked() {
                    self.refresh_ports();
                }
            }
            if matches!(self.connect.mode, Mode::Simulate | Mode::T8lPort) {
                ui.checkbox(&mut self.connect.channels, "stream channels")
                    .on_hover_text("t8l-link --channels: feeds the Controller tab");
            }
            if self.caps.virtual_pad {
                egui::ComboBox::from_id_salt("vpad")
                    .selected_text(match self.connect.virtual_out {
                        VirtualOut::Off => "virtual pad: off",
                        VirtualOut::DryRun => "virtual pad: dry run",
                        VirtualOut::Live => "virtual pad: live",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.connect.virtual_out, VirtualOut::Off, "off");
                        ui.selectable_value(
                            &mut self.connect.virtual_out,
                            VirtualOut::DryRun,
                            "dry run (print reports, send nothing)",
                        );
                        if self.caps.live_pad() {
                            ui.selectable_value(
                                &mut self.connect.virtual_out,
                                VirtualOut::Live,
                                "live (a virtual controller)",
                            );
                        }
                    });
            }
            if self.chain.is_running() {
                if ui.button("Stop").clicked() {
                    self.stop();
                }
            } else if ui.button("Start").clicked() {
                self.start();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if self.live.children.is_empty() {
                widgets::empty(ui, "No cogs running.");
            }
            for (kind, status) in &self.live.children {
                let tone = if *status == ChildStatus::Running {
                    Tone::Ok
                } else {
                    Tone::Crit
                };
                widgets::badge(
                    ui,
                    &Badge {
                        tone,
                        label: format!("{}: {status}", kind.cog()),
                    },
                );
            }
        });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            match &self.note {
                Some(n) => ui.label(RichText::new(&n.text).color(widgets::tone_color(n.tone))),
                None => ui.label(RichText::new("Ready.").italics().color(theme::TEXT_DIM)),
            };
            ui.separator();
            ui.label(
                RichText::new(format!("transport: {}", self.chain.describe()))
                    .small()
                    .color(theme::TEXT_DIM),
            );
            ui.label(
                RichText::new(format!("profiles: {}", self.library.location()))
                    .small()
                    .color(theme::TEXT_DIM),
            );
        });
    }
}

impl App {
    /// One frame of the whole window. Separate from `eframe::App::ui` so tests can draw it
    /// without a window.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.pump(Instant::now());
        let running = self.chain.is_running();
        ctx.request_repaint_after(Duration::from_millis(if running { 16 } else { 250 }));
        egui::Panel::top("t8l_bar").show_inside(ui, |ui| self.connection_bar(ui));
        egui::Panel::bottom("t8l_status").show_inside(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Device, "Device");
                ui.selectable_value(&mut self.tab, Tab::Controller, "Controller");
                ui.selectable_value(&mut self.tab, Tab::Games, "Games");
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match self.tab {
                    Tab::Device => self.device_tab(ui),
                    Tab::Controller => self.controller_tab(ui),
                    Tab::Games => self.games_tab(ui),
                });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Children are killed here and, as a backstop, when the chain drops.
        self.chain.stop();
    }
}
