//! JSON-lines handling: one input value in, at most one mapped frame out. No I/O.

use serde::Serialize;
use serde_json::Value;

use crate::mapper::{map_frame, MapError};
use crate::profile::{Profile, ProfileError, ProfileName};
use crate::storage::ProfileStorage;
use crate::wire::{classify, Mapped, Message, Op, ProfileMsg};

/// Name reported while no profile is selected.
pub const DEFAULT_PROFILE: &str = "default";

/// Counters since start. Nothing is skipped without being counted here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub mapped: u64,
    /// Lines that were not valid JSON, not a frame or profile message, or had a bad body.
    pub malformed: u64,
    /// Lines longer than the reader's cap.
    pub oversized: u64,
    /// Frames the active profile could not be applied to.
    pub unmappable: u64,
    pub profile_switches: u64,
    pub profile_errors: u64,
}

/// Why an input produced no mapped frame.
#[derive(Debug)]
pub enum Skip {
    Malformed(String),
    Unmappable(MapError),
    Profile(ProfileError),
}

/// What one input did.
#[derive(Debug)]
pub enum Outcome {
    /// A frame was mapped.
    Mapped(Mapped),
    /// The active profile changed to this name.
    ProfileApplied(String),
    /// Nothing was output; the reason is counted in [`Stats`].
    Skipped(Skip),
}

/// The mapper with its active profile and counters.
#[derive(Debug)]
pub struct Engine<S> {
    storage: S,
    name: String,
    profile: Profile,
    stats: Stats,
}

impl<S: ProfileStorage> Engine<S> {
    /// An engine on the built-in [`Profile::standard`] mapping.
    #[must_use]
    pub fn new(storage: S) -> Self {
        Self {
            storage,
            name: DEFAULT_PROFILE.to_string(),
            profile: Profile::standard(),
            stats: Stats::default(),
        }
    }

    /// The active profile's name.
    #[must_use]
    pub fn profile_name(&self) -> &str {
        &self.name
    }

    /// The counters.
    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// The profile storage.
    #[must_use]
    pub fn storage(&self) -> &S {
        &self.storage
    }

    /// The profile storage, mutably.
    pub fn storage_mut(&mut self) -> &mut S {
        &mut self.storage
    }

    /// Count a line the reader dropped for length.
    pub fn count_oversized(&mut self) {
        self.stats.oversized += 1;
    }

    /// Activate a stored profile by name. The active profile is unchanged on error.
    ///
    /// # Errors
    /// A bad name, a missing profile, or an invalid one.
    pub fn select(&mut self, name: &str) -> Result<(), ProfileError> {
        let n = ProfileName::new(name)?;
        let p = self.storage.load(&n)?;
        self.profile = p;
        self.name = n.as_str().to_string();
        self.stats.profile_switches += 1;
        Ok(())
    }

    /// Handle one input line (UTF-8 JSON bytes, no newline).
    pub fn handle_line(&mut self, line: &[u8]) -> Outcome {
        match serde_json::from_slice::<Value>(line) {
            Ok(v) => self.handle_value(v),
            Err(e) => self.malformed(format!("not JSON: {e}")),
        }
    }

    /// Handle one parsed input value.
    pub fn handle_value(&mut self, v: Value) -> Outcome {
        match classify(v) {
            Err(e) => self.malformed(e),
            Ok(Message::Frame(f)) => match map_frame(&self.profile, &self.name, &f) {
                Ok(m) => {
                    self.stats.mapped += 1;
                    Outcome::Mapped(m)
                }
                Err(e) => {
                    self.stats.unmappable += 1;
                    Outcome::Skipped(Skip::Unmappable(e))
                }
            },
            Ok(Message::Profile(m)) => match self.apply_profile(&m) {
                Ok(()) => Outcome::ProfileApplied(self.name.clone()),
                Err(e) => {
                    self.stats.profile_errors += 1;
                    Outcome::Skipped(Skip::Profile(e))
                }
            },
        }
    }

    fn malformed(&mut self, why: String) -> Outcome {
        self.stats.malformed += 1;
        Outcome::Skipped(Skip::Malformed(why))
    }

    fn apply_profile(&mut self, m: &ProfileMsg) -> Result<(), ProfileError> {
        let name = ProfileName::new(&m.name)?;
        match m.op {
            Op::Select => self.select(name.as_str()),
            Op::Replace => {
                let p = m
                    .parsed_profile()?
                    .ok_or_else(|| ProfileError::Invalid("replace needs a profile".into()))?;
                if m.persist.unwrap_or(true) {
                    self.storage.save(&name, &p)?;
                }
                self.profile = p;
                self.name = name.as_str().to_string();
                self.stats.profile_switches += 1;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MemoryStorage;
    use serde_json::json;

    fn engine() -> Engine<MemoryStorage> {
        Engine::new(MemoryStorage::new())
    }

    const GOOD: &str = r#"{"axes":[0.5,0,0,0,-1,-1],"buttons":[true,false,false,false,false,false,false,false,false,false],"hats":[[0,0]],"t_ns":5}"#;

    #[test]
    fn malformed_lines_are_counted_and_skipped_never_fatal() {
        let mut e = engine();
        for bad in [
            &b"{"[..],
            b"",
            b"\xff\xfe",
            b"[1,2]",
            b"{\"hello\":1}",
            b"null",
            b"{\"axes\":[1],\"t_ns\":\"x\"}",
        ] {
            assert!(
                matches!(e.handle_line(bad), Outcome::Skipped(Skip::Malformed(_))),
                "{bad:?}"
            );
        }
        assert_eq!(e.stats().malformed, 7);
        // still working afterwards
        assert!(matches!(e.handle_line(GOOD.as_bytes()), Outcome::Mapped(_)));
        assert_eq!(e.stats().mapped, 1);
    }

    #[test]
    fn unmappable_frame_is_counted_apart_from_malformed() {
        let mut e = engine();
        let r = e.handle_line(br#"{"axes":[0.0],"t_ns":1}"#);
        assert!(matches!(r, Outcome::Skipped(Skip::Unmappable(_))));
        assert_eq!(
            (e.stats().unmappable, e.stats().malformed, e.stats().mapped),
            (1, 0, 0)
        );
    }

    #[test]
    fn replace_persists_selects_and_a_later_select_finds_it() {
        let mut e = engine();
        let body = json!({"axes": {"lx": {"source": 0, "invert": true}}});
        let msg = json!({"schema": "gamepad.profile.v1", "op": "replace", "name": "sim", "profile": body});
        assert!(matches!(e.handle_value(msg), Outcome::ProfileApplied(n) if n == "sim"));
        let Outcome::Mapped(m) = e.handle_line(GOOD.as_bytes()) else {
            panic!("not mapped")
        };
        assert_eq!((m.lx, m.profile.as_str()), (-0.5, "sim"));
        // go back to a different profile, then select "sim" from storage
        e.storage_mut()
            .save(&ProfileName::new("other").unwrap(), &Profile::standard())
            .unwrap();
        e.select("other").unwrap();
        let sel = json!({"schema": "gamepad.profile.v1", "op": "select", "name": "sim"});
        assert!(matches!(e.handle_value(sel), Outcome::ProfileApplied(_)));
        assert_eq!(e.profile_name(), "sim");
    }

    #[test]
    fn replace_with_persist_false_does_not_store() {
        let mut e = engine();
        let msg = json!({"schema": "gamepad.profile.v1", "op": "replace", "name": "tmp", "persist": false, "profile": {}});
        assert!(matches!(e.handle_value(msg), Outcome::ProfileApplied(_)));
        assert!(e
            .storage()
            .toml(&ProfileName::new("tmp").unwrap())
            .is_none());
    }

    #[test]
    fn profile_refusals_keep_the_active_profile_and_are_counted() {
        let mut e = engine();
        for msg in [
            json!({"schema": "gamepad.profile.v1", "op": "select", "name": "../etc/passwd"}),
            json!({"schema": "gamepad.profile.v1", "op": "select", "name": "missing"}),
            json!({"schema": "gamepad.profile.v1", "op": "replace", "name": "x", "profile": {"axes": {"lx": {"source": 0, "deadzone": 9.0}}}}),
            json!({"schema": "gamepad.profile.v1", "op": "replace", "name": "x/y", "profile": {}}),
            json!({"schema": "gamepad.profile.v1", "op": "replace", "name": "x", "profile": {"unknown": 1}}),
        ] {
            assert!(
                matches!(
                    e.handle_value(msg.clone()),
                    Outcome::Skipped(Skip::Profile(_))
                ),
                "{msg}"
            );
        }
        assert_eq!(e.stats().profile_errors, 5);
        assert_eq!(e.profile_name(), DEFAULT_PROFILE);
    }
}
