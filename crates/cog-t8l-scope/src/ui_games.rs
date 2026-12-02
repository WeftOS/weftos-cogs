//! The Games tab: list, create, edit and delete profiles in `gamepad-map`'s TOML format,
//! choose the active one, and launch a game's program. Parsing, validation and saving are
//! the mapper's; this file only holds the text being edited.

use cog_gamepad_map::profile::Profile;
use eframe::egui::{self, RichText};

use crate::app::{ActiveProfile, App};
use crate::launch::LaunchPlan;
use crate::library::t8l_starter;
use crate::model::{Badge, Tone};
use crate::{theme, widgets};

/// What the Games tab is holding.
#[derive(Debug, Default)]
pub struct GamesState {
    pub names: Vec<String>,
    pub list_error: Option<String>,
    pub selected: Option<String>,
    /// The TOML being edited.
    pub text: String,
    /// The TOML as last loaded or saved, to tell whether `text` was edited.
    pub loaded: String,
    pub new_name: String,
    pub confirm_delete: bool,
}

impl GamesState {
    /// Whether the editor holds edits that are not saved.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.text != self.loaded
    }
}

impl App {
    /// Re-read the profile names.
    pub fn refresh_profiles(&mut self) {
        match self.library.names() {
            Ok(n) => {
                self.games.names = n;
                self.games.list_error = None;
            }
            Err(e) => {
                self.games.names.clear();
                self.games.list_error = Some(e.to_string());
            }
        }
    }

    /// Open `name` in the editor, discarding unsaved edits.
    pub fn select_game(&mut self, name: &str) {
        let loaded = self
            .library
            .load(name)
            .and_then(|p| p.to_toml().map_err(Into::into));
        match loaded {
            Ok(text) => {
                self.games.selected = Some(name.to_string());
                self.games.loaded = text.clone();
                self.games.text = text;
                self.games.confirm_delete = false;
            }
            Err(e) => self.say(Tone::Crit, format!("profile {name} not opened: {e}")),
        }
    }

    /// Store the edited text under the selected name. The text goes through the mapper's own
    /// parser and writer, so the stored file is the mapper's normalised form (comments are
    /// not kept).
    pub fn save_game(&mut self) {
        let Some(name) = self.games.selected.clone() else {
            return;
        };
        let profile = match Profile::from_toml(&self.games.text) {
            Ok(p) => p,
            Err(e) => return self.say(Tone::Crit, format!("not saved: {e}")),
        };
        match self.library.save(&name, &profile) {
            Ok(()) => {
                self.say(Tone::Ok, format!("profile {name} saved"));
                self.select_game(&name);
            }
            Err(e) => self.say(Tone::Crit, format!("not saved: {e}")),
        }
    }

    /// Create `name` from `template`. An existing profile is never overwritten.
    pub fn create_game(&mut self, name: &str, template: &Profile) {
        match self.library.load(name) {
            Ok(_) => return self.say(Tone::Warn, format!("a profile named {name} already exists")),
            Err(e) if e.is_not_found() => {}
            Err(e) => return self.say(Tone::Crit, format!("profile not created: {e}")),
        }
        match self.library.save(name, template) {
            Ok(()) => {
                self.games.new_name.clear();
                self.refresh_profiles();
                self.select_game(name);
                self.say(Tone::Ok, format!("profile {name} created"));
            }
            Err(e) => self.say(Tone::Crit, format!("profile not created: {e}")),
        }
    }

    /// Delete the selected profile.
    pub fn delete_game(&mut self) {
        let Some(name) = self.games.selected.clone() else {
            return;
        };
        match self.library.delete(&name) {
            Ok(()) => {
                self.games.selected = None;
                self.games.text.clear();
                self.games.loaded.clear();
                self.games.confirm_delete = false;
                self.refresh_profiles();
                self.say(Tone::Ok, format!("profile {name} deleted"));
            }
            Err(e) => self.say(Tone::Crit, format!("not deleted: {e}")),
        }
    }

    /// Make the stored profile `name` the mapper's active profile.
    pub fn activate_game(&mut self, name: &str) {
        let p = match self.library.load(name) {
            Ok(p) => p,
            Err(e) => return self.say(Tone::Crit, format!("profile {name} not activated: {e}")),
        };
        if self.chain.is_running()
            && let Err(e) = self.chain.send_profile(name, &p)
        {
            return self.say(Tone::Crit, format!("profile {name} not activated: {e}"));
        }
        self.active = ActiveProfile::chosen(name, p);
        self.say(Tone::Ok, format!("profile {name} is active"));
    }

    /// Run the saved profile's launch command. Only called from the Launch button.
    pub fn launch_game(&mut self) {
        let Some(name) = self.games.selected.clone() else {
            return;
        };
        if !self.caps.launch {
            return self.say(
                Tone::Warn,
                "launching programs is not possible from a browser",
            );
        }
        let plan = self
            .library
            .load(&name)
            .map_err(|e| e.to_string())
            .and_then(|p| LaunchPlan::of(&p).map_err(|e| e.to_string()));
        match plan.and_then(|p| {
            p.run()
                .map(|pid| (p.display(), pid))
                .map_err(|e| e.to_string())
        }) {
            Ok((cmd, pid)) => self.say(Tone::Ok, format!("launched {cmd} (pid {pid})")),
            Err(e) => self.say(Tone::Crit, format!("not launched: {e}")),
        }
    }

    pub(crate) fn games_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(230.0);
                self.games_list(ui);
            });
            ui.separator();
            ui.vertical(|ui| self.games_editor(ui));
        });
    }

    fn games_list(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Profiles")
                .strong()
                .color(theme::TEXT_SECONDARY),
        );
        if let Some(e) = &self.games.list_error {
            widgets::offline(ui, "profiles unreadable", e);
        } else if self.games.names.is_empty() {
            widgets::empty(ui, "No profiles yet. Create one below.");
        }
        let mut open = None;
        for n in &self.games.names {
            let label = if *n == self.active.name {
                format!("{n}  (active)")
            } else {
                n.clone()
            };
            if ui
                .selectable_label(self.games.selected.as_deref() == Some(n.as_str()), label)
                .clicked()
            {
                open = Some(n.clone());
            }
        }
        if let Some(n) = open {
            self.select_game(&n);
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut self.games.new_name)
                .hint_text("new profile name")
                .desired_width(210.0),
        );
        let name = self.games.new_name.trim().to_string();
        let can = !name.is_empty();
        if ui
            .add_enabled(can, egui::Button::new("New from T8L starter"))
            .clicked()
        {
            self.create_game(&name, &t8l_starter());
        }
        if ui
            .add_enabled(can, egui::Button::new("New from standard pad"))
            .clicked()
        {
            self.create_game(&name, &Profile::standard());
        }
        if ui.button("Refresh list").clicked() {
            self.refresh_profiles();
        }
        ui.label(
            RichText::new(format!("in {}", self.library.location()))
                .small()
                .color(theme::TEXT_DIM),
        );
    }

    fn games_editor(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.games.selected.clone() else {
            widgets::empty(ui, "Select a profile to edit it, or create one.");
            return;
        };
        ui.label(RichText::new(&name).heading());
        let parsed = Profile::from_toml(&self.games.text);
        match &parsed {
            Ok(_) => widgets::badge(
                ui,
                &Badge {
                    tone: Tone::Ok,
                    label: "valid".into(),
                },
            ),
            Err(e) => widgets::badge(
                ui,
                &Badge {
                    tone: Tone::Crit,
                    label: e.to_string(),
                },
            ),
        }
        ui.add(
            egui::TextEdit::multiline(&mut self.games.text)
                .code_editor()
                .desired_rows(22)
                .desired_width(f32::INFINITY),
        );
        let dirty = self.games.dirty();
        let valid = parsed.is_ok();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(valid && dirty, egui::Button::new("Save"))
                .clicked()
            {
                self.save_game();
            }
            if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                self.select_game(&name);
            }
            if ui
                .add_enabled(!dirty, egui::Button::new("Make active"))
                .on_disabled_hover_text("save or revert first")
                .clicked()
            {
                self.activate_game(&name);
            }
            if self.games.confirm_delete {
                ui.label(RichText::new("Delete this profile?").color(theme::WARN));
                if ui.button("Yes, delete").clicked() {
                    self.delete_game();
                }
                if ui.button("Keep").clicked() {
                    self.games.confirm_delete = false;
                }
            } else if ui.button("Delete...").clicked() {
                self.games.confirm_delete = true;
            }
        });
        if dirty {
            widgets::empty(
                ui,
                "Unsaved edits. Save, or Revert, before Make active or Launch.",
            );
        }
        self.launch_row(ui, dirty);
    }

    fn launch_row(&mut self, ui: &mut egui::Ui, dirty: bool) {
        let saved = Profile::from_toml(&self.games.loaded).ok();
        let plan = saved.as_ref().map(LaunchPlan::of);
        widgets::section(ui, "Launch", |ui| match &plan {
            Some(Ok(p)) => {
                ui.label(RichText::new(p.display()).monospace());
                ui.label(RichText::new("Runs this program with these arguments, directly, never through a shell. Only when you press Launch.").small().color(theme::TEXT_SECONDARY));
            }
            Some(Err(e)) => widgets::empty(ui, &e.to_string()),
            None => widgets::empty(ui, "The saved profile could not be read."),
        });
        let can = self.caps.launch && !dirty && matches!(plan, Some(Ok(_)));
        let mut go = false;
        ui.horizontal(|ui| {
            go = ui.add_enabled(can, egui::Button::new("Launch")).clicked();
            if !self.caps.launch {
                widgets::empty(ui, "Launching programs is not possible from a browser.");
            }
        });
        if go {
            self.launch_game();
        }
    }
}
