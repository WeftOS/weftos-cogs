//! wasm-bindgen surface for Android, iOS and browser hosts (ADR-191).
//!
//! The host feeds profile TOML text with `set_profile_toml`, frames and profile messages
//! as JSON lines with `handle_line`, and persists profiles itself. This module holds no
//! logic of its own.

use wasm_bindgen::prelude::*;

use crate::engine::{Engine, Outcome};
use crate::profile::ProfileName;
use crate::storage::MemoryStorage;

/// The gamepad mapper for a wasm host.
#[wasm_bindgen]
pub struct GamepadMap {
    engine: Engine<MemoryStorage>,
}

impl Default for GamepadMap {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl GamepadMap {
    /// A mapper on the built-in profile with no stored profiles.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            engine: Engine::new(MemoryStorage::new()),
        }
    }

    /// Validate and keep profile TOML text under `name`.
    ///
    /// # Errors
    /// Throws when the name is unsafe or the profile is invalid.
    pub fn set_profile_toml(&mut self, name: &str, toml: &str) -> Result<(), JsError> {
        let n = ProfileName::new(name)?;
        self.engine.storage_mut().insert_toml(&n, toml)?;
        Ok(())
    }

    /// Activate a stored profile.
    ///
    /// # Errors
    /// Throws when the name is unsafe, absent or invalid.
    pub fn select_profile(&mut self, name: &str) -> Result<(), JsError> {
        Ok(self.engine.select(name)?)
    }

    /// The stored TOML text for `name`; the host persists this after a `replace` message.
    #[must_use]
    pub fn profile_toml(&self, name: &str) -> Option<String> {
        let n = ProfileName::new(name).ok()?;
        self.engine.storage().toml(&n).map(str::to_string)
    }

    /// Handle one JSON line. Returns the mapped frame as a JSON line, or nothing when the
    /// line was a profile message or was skipped (see `summary`).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        match self.engine.handle_line(line.as_bytes()) {
            Outcome::Mapped(m) => Some(m.to_line()),
            Outcome::ProfileApplied(_) | Outcome::Skipped(_) => None,
        }
    }

    /// The counters as a JSON object.
    #[must_use]
    pub fn summary(&self) -> String {
        serde_json::to_string(self.engine.stats()).expect("stats are plain data")
    }
}
