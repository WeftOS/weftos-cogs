//! Where profiles come from and go to, without naming a file system.

use std::collections::BTreeMap;

use crate::profile::{Profile, ProfileError, ProfileName};

/// A place that holds named profiles.
pub trait ProfileStorage {
    /// Fetch and validate the named profile.
    ///
    /// # Errors
    /// [`ProfileError::NotFound`] when absent, or the parse and validation errors.
    fn load(&self, name: &ProfileName) -> Result<Profile, ProfileError>;

    /// Validate and store a profile under `name`, replacing any earlier one.
    ///
    /// # Errors
    /// [`ProfileError::Invalid`] for a broken profile, or a storage failure.
    fn save(&mut self, name: &ProfileName, profile: &Profile) -> Result<(), ProfileError>;
}

/// Profiles held as TOML text in memory. The host of a wasm build fills it with
/// [`MemoryStorage::insert_toml`] and reads changed profiles back with
/// [`MemoryStorage::toml`] to persist them on its own side.
#[derive(Debug, Default, Clone)]
pub struct MemoryStorage {
    files: BTreeMap<String, String>,
}

impl MemoryStorage {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Validate `text` as a profile and keep it under `name`.
    ///
    /// # Errors
    /// The parse and validation errors of [`Profile::from_toml`]; nothing is stored then.
    pub fn insert_toml(&mut self, name: &ProfileName, text: &str) -> Result<(), ProfileError> {
        Profile::from_toml(text)?;
        self.files
            .insert(name.as_str().to_string(), text.to_string());
        Ok(())
    }

    /// The names held, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<ProfileName> {
        // Keys were validated as names when they went in.
        self.files
            .keys()
            .filter_map(|k| ProfileName::new(k).ok())
            .collect()
    }

    /// Forget `name`; true when it was held.
    pub fn remove(&mut self, name: &ProfileName) -> bool {
        self.files.remove(name.as_str()).is_some()
    }

    /// The stored TOML text for `name`, if any.
    #[must_use]
    pub fn toml(&self, name: &ProfileName) -> Option<&str> {
        self.files.get(name.as_str()).map(String::as_str)
    }
}

impl ProfileStorage for MemoryStorage {
    fn load(&self, name: &ProfileName) -> Result<Profile, ProfileError> {
        match self.files.get(name.as_str()) {
            Some(text) => Profile::from_toml(text),
            None => Err(ProfileError::NotFound {
                name: name.as_str().to_string(),
            }),
        }
    }

    fn save(&mut self, name: &ProfileName, profile: &Profile) -> Result<(), ProfileError> {
        let text = profile.to_toml()?;
        self.files.insert(name.as_str().to_string(), text);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> ProfileName {
        ProfileName::new(s).expect("valid name")
    }

    #[test]
    fn save_then_load_round_trips() {
        let mut m = MemoryStorage::new();
        let p = Profile::standard();
        m.save(&name("a"), &p).unwrap();
        assert_eq!(m.load(&name("a")).unwrap(), p);
        assert!(m.toml(&name("a")).is_some());
    }

    #[test]
    fn names_are_sorted_and_remove_forgets_one() {
        let mut m = MemoryStorage::new();
        m.save(&name("b"), &Profile::standard()).unwrap();
        m.save(&name("a"), &Profile::standard()).unwrap();
        let got: Vec<String> = m.names().iter().map(|n| n.as_str().to_string()).collect();
        assert_eq!(got, ["a", "b"]);
        assert!(m.remove(&name("a")));
        assert!(!m.remove(&name("a")), "second remove finds nothing");
        assert_eq!(m.names().len(), 1);
    }

    #[test]
    fn invalid_text_is_refused_and_not_stored() {
        let mut m = MemoryStorage::new();
        assert!(matches!(
            m.insert_toml(&name("a"), "bogus = 1"),
            Err(ProfileError::Parse(_))
        ));
        assert!(matches!(
            m.load(&name("a")),
            Err(ProfileError::NotFound { .. })
        ));
    }
}
