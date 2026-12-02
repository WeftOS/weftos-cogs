//! Device commands the UI can send, and the confirm gate every write passes through.
//!
//! Reads (`read_settings`, `version`, calibration `centre`, `sweep`, `reset`) go straight
//! out. A write (`write_settings`, `trim_reset`, calibration `done`) is first held by a
//! [`Gate`]; it is sent only when the user confirms it. There is no variant for `bind`: the
//! cog refuses it, and the UI shows it disabled with [`BIND_DISABLED_REASON`].

use serde_json::{Map, Value, json};

use crate::settings::{Change, SettingsDraft};

/// Why Bind is not offered. `t8l-link` refuses `bind` for the same reason.
pub const BIND_DISABLED_REASON: &str = "parameter list format not decoded yet";

/// A command that writes to the radio and so needs a confirm click.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    WriteSettings {
        settings: Map<String, Value>,
        changes: Vec<Change>,
    },
    TrimReset,
    CalibrateDone,
}

impl Action {
    /// A settings write for the difference between `draft` and `base`.
    ///
    /// # Errors
    /// What [`SettingsDraft::check_write`] refuses.
    pub fn write_settings(base: &SettingsDraft, draft: &SettingsDraft) -> Result<Self, String> {
        let settings = draft.check_write(base)?;
        Ok(Self::WriteSettings {
            settings,
            changes: draft.diff(base),
        })
    }

    /// What the confirm bar says.
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::WriteSettings { changes, .. } => {
                format!("Write {} setting(s) to the radio", changes.len())
            }
            Self::TrimReset => "Reset the trims on the radio".to_string(),
            Self::CalibrateDone => "Write the tracked stick calibration to the radio".to_string(),
        }
    }

    /// The `t8l.cmd.v1` body, with the client `id` the event will echo.
    #[must_use]
    pub fn command(&self, id: &str) -> Value {
        match self {
            Self::WriteSettings { settings, .. } => {
                json!({"id": id, "cmd": "write_settings", "settings": settings})
            }
            Self::TrimReset => json!({"id": id, "cmd": "trim_reset"}),
            Self::CalibrateDone => json!({"id": id, "cmd": "calibrate", "step": "done"}),
        }
    }
}

/// `read_settings` or `version`.
#[must_use]
pub fn read_command(id: &str, cmd: &'static str) -> Value {
    debug_assert!(
        matches!(cmd, "read_settings" | "version"),
        "not a read: {cmd}"
    );
    json!({"id": id, "cmd": cmd})
}

/// A calibration step that does not write: `centre`, `sweep` or `reset`.
///
/// # Panics
/// On `done`, which writes and must go through [`Action::CalibrateDone`].
#[must_use]
pub fn calibrate_command(id: &str, step: &'static str) -> Value {
    assert!(
        matches!(step, "centre" | "sweep" | "reset"),
        "calibrate step {step:?} is not a read; use Action::CalibrateDone for done"
    );
    json!({"id": id, "cmd": "calibrate", "step": step})
}

/// Holds at most one write until the user confirms or cancels it.
#[derive(Debug, Default)]
pub struct Gate {
    pending: Option<Action>,
}

impl Gate {
    /// Hold `action`, replacing any earlier one. Nothing is sent.
    pub fn request(&mut self, action: Action) {
        self.pending = Some(action);
    }

    /// The held action, for the confirm bar.
    #[must_use]
    pub fn pending(&self) -> Option<&Action> {
        self.pending.as_ref()
    }

    /// Release the held action to be sent. `None` when nothing is held.
    pub fn confirm(&mut self) -> Option<Action> {
        self.pending.take()
    }

    /// Drop the held action.
    pub fn cancel(&mut self) {
        self.pending = None;
    }
}

/// Hands out command ids the events echo.
#[derive(Debug, Default)]
pub struct Ids(u64);

impl Ids {
    /// The next id, `scope-1`, `scope-2`, ...
    pub fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("scope-{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::sample_state;
    use cog_t8l_link::wire::{CalStep, Cmd, parse_command_value};

    #[test]
    fn a_write_is_held_until_confirmed_and_confirm_releases_it_once() {
        let mut g = Gate::default();
        assert_eq!(g.confirm(), None, "confirm with nothing held sends nothing");
        g.request(Action::TrimReset);
        assert_eq!(g.pending(), Some(&Action::TrimReset));
        assert_eq!(g.confirm(), Some(Action::TrimReset));
        assert_eq!(g.confirm(), None, "a confirmed action is not sent twice");
        g.request(Action::CalibrateDone);
        g.cancel();
        assert_eq!(g.confirm(), None, "a cancelled action is gone");
    }

    #[test]
    fn every_built_command_is_accepted_by_the_cogs_own_parser() {
        let base = SettingsDraft::from_state(&sample_state()).expect("state");
        let mut d = base.clone();
        d.volume = 11;
        let w = Action::write_settings(&base, &d).expect("valid");
        for (cmd, want) in [
            (w.command("a"), "write_settings"),
            (Action::TrimReset.command("b"), "trim_reset"),
            (Action::CalibrateDone.command("c"), "calibrate"),
            (read_command("d", "read_settings"), "read_settings"),
            (read_command("e", "version"), "version"),
            (calibrate_command("f", "centre"), "calibrate"),
        ] {
            let (_, parsed) = parse_command_value(&cmd).unwrap_or_else(|r| panic!("{cmd}: {r:?}"));
            assert_eq!(parsed.name(), want, "{cmd}");
        }
        let (_, parsed) = parse_command_value(&Action::CalibrateDone.command("x")).expect("parses");
        assert_eq!(parsed, Cmd::Calibrate(CalStep::Done));
    }

    #[test]
    fn no_action_can_produce_bind() {
        // The only builders are the ones above; none names `bind`.
        let base = SettingsDraft::from_state(&sample_state()).expect("state");
        let mut d = base.clone();
        d.volume = 1;
        let cmds = [
            Action::write_settings(&base, &d)
                .expect("valid")
                .command("1"),
            Action::TrimReset.command("2"),
            Action::CalibrateDone.command("3"),
            read_command("4", "version"),
            calibrate_command("5", "sweep"),
        ];
        assert!(cmds.iter().all(|c| c["cmd"] != "bind"));
        assert!(BIND_DISABLED_REASON.contains("not decoded"));
    }

    #[test]
    #[should_panic(expected = "not a read")]
    fn calibrate_done_cannot_skip_the_gate() {
        let _ = calibrate_command("x", "done");
    }

    #[test]
    fn ids_are_unique_and_accepted_as_command_ids() {
        let mut ids = Ids::default();
        let (a, b) = (ids.next_id(), ids.next_id());
        assert_ne!(a, b);
        assert!(parse_command_value(&read_command(&a, "version")).is_ok());
    }
}
