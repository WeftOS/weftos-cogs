//! The set of stored profiles. Parsing, validation and saving are `gamepad-map`'s: this
//! module only lists, loads, saves and deletes through its store types.

use std::fmt;

use cog_gamepad_map::profile::{AxisMap, Profile, ProfileError, ProfileName};
use cog_gamepad_map::storage::{MemoryStorage, ProfileStorage};

/// A library operation failed.
#[derive(Debug)]
pub struct LibraryError(ProfileError);

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for LibraryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

impl From<ProfileError> for LibraryError {
    fn from(e: ProfileError) -> Self {
        Self(e)
    }
}

impl LibraryError {
    /// Whether the profile was simply absent.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self.0, ProfileError::NotFound { .. })
    }
}

/// Run `profile` through the mapper's own parser, so a hand-edited struct is held to the
/// same rules as a file (deadzone, curve and calibration ranges included).
///
/// # Errors
/// The parse or validation error naming the broken rule.
pub fn validated(profile: &Profile) -> Result<Profile, ProfileError> {
    Profile::from_json(
        serde_json::to_value(profile).map_err(|e| ProfileError::Invalid(e.to_string()))?,
    )
}

/// A starting profile for the T8L channel stream. The stream has ten axes (channels 0 to 9,
/// codes 0 to 9) and no buttons, so the mapper's built-in profile, which reads buttons and a
/// hat, refuses every T8L frame. This one reads channels by code and nothing else: sticks
/// 0 to 3 on the two XInput sticks, channels 4 and 5 on the triggers. It is a starting point;
/// the stick and switch assignment and the direction of each channel are not established
/// for every radio setup, so edit it on the Controller tab.
#[must_use]
pub fn t8l_starter() -> Profile {
    let mut p = Profile {
        description: Some("T8L channel stream: ch0 right X, ch1 right Y, ch2 left Y, ch3 left X, ch4 and ch5 triggers".into()),
        ..Profile::default()
    };
    p.axes.rx = Some(AxisMap::from_code(0));
    p.axes.ry = Some(AxisMap::from_code(1));
    p.axes.ly = Some(AxisMap::from_code(2));
    p.axes.lx = Some(AxisMap::from_code(3));
    p.axes.lt = Some(AxisMap::from_code(4));
    p.axes.rt = Some(AxisMap::from_code(5));
    p
}

/// Where profiles live.
pub trait ProfileLibrary {
    /// Where the profiles are, for the status line.
    fn location(&self) -> String;

    /// The stored names, sorted. A library with nothing in it is `Ok(vec![])`; a library that
    /// cannot be read is an error, never an empty list.
    ///
    /// # Errors
    /// The store could not be read.
    fn names(&self) -> Result<Vec<String>, LibraryError>;

    /// Load and validate one profile.
    ///
    /// # Errors
    /// A bad name, a missing profile, or an invalid one.
    fn load(&self, name: &str) -> Result<Profile, LibraryError>;

    /// Validate and store a profile, replacing an earlier one.
    ///
    /// # Errors
    /// A bad name, an invalid profile, or a write failure.
    fn save(&mut self, name: &str, profile: &Profile) -> Result<(), LibraryError>;

    /// Delete a profile.
    ///
    /// # Errors
    /// A bad name, a missing profile, or a delete failure.
    fn delete(&mut self, name: &str) -> Result<(), LibraryError>;
}

/// Profiles held in memory; the browser build uses it (the page persists them).
#[derive(Debug, Default)]
pub struct MemLibrary {
    store: MemoryStorage,
}

impl ProfileLibrary for MemLibrary {
    fn location(&self) -> String {
        "this browser tab (not saved between visits)".into()
    }

    fn names(&self) -> Result<Vec<String>, LibraryError> {
        Ok(self
            .store
            .names()
            .iter()
            .map(|n| n.as_str().to_string())
            .collect())
    }

    fn load(&self, name: &str) -> Result<Profile, LibraryError> {
        Ok(self.store.load(&ProfileName::new(name)?)?)
    }

    fn save(&mut self, name: &str, profile: &Profile) -> Result<(), LibraryError> {
        Ok(self.store.save(&ProfileName::new(name)?, profile)?)
    }

    fn delete(&mut self, name: &str) -> Result<(), LibraryError> {
        let n = ProfileName::new(name)?;
        if self.store.remove(&n) {
            Ok(())
        } else {
            Err(ProfileError::NotFound {
                name: name.to_string(),
            }
            .into())
        }
    }
}

/// Profiles in a directory of `<name>.toml` files, `gamepad-map`'s own layout.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct FsLibrary {
    store: cog_gamepad_map::fs_store::FsStore,
}

#[cfg(not(target_arch = "wasm32"))]
impl FsLibrary {
    /// A library over `dir`; the directory is created on the first save.
    #[must_use]
    pub fn new(dir: std::path::PathBuf) -> Self {
        Self {
            store: cog_gamepad_map::fs_store::FsStore::new(dir),
        }
    }

    /// `<config dir>/weftos/gamepad-profiles`, or `None` when the platform has no config dir.
    #[must_use]
    pub fn default_dir() -> Option<std::path::PathBuf> {
        cog_gamepad_map::fs_store::FsStore::default_dir()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ProfileLibrary for FsLibrary {
    fn location(&self) -> String {
        self.store.dir().display().to_string()
    }

    fn names(&self) -> Result<Vec<String>, LibraryError> {
        Ok(self
            .store
            .list()?
            .iter()
            .map(|n| n.as_str().to_string())
            .collect())
    }

    fn load(&self, name: &str) -> Result<Profile, LibraryError> {
        Ok(self.store.load(&ProfileName::new(name)?)?)
    }

    fn save(&mut self, name: &str, profile: &Profile) -> Result<(), LibraryError> {
        Ok(self.store.save(&ProfileName::new(name)?, profile)?)
    }

    fn delete(&mut self, name: &str) -> Result<(), LibraryError> {
        Ok(self.store.remove(&ProfileName::new(name)?)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_gamepad_map::mapper::map_frame;
    use cog_gamepad_map::wire::Frame;

    fn exercise(lib: &mut dyn ProfileLibrary) {
        assert!(lib.names().expect("readable").is_empty());
        let mut p = Profile::standard();
        p.description = Some("flight".into());
        lib.save("sim b", &p).expect("saves");
        lib.save("sim a", &Profile::standard()).expect("saves");
        assert_eq!(lib.names().expect("readable"), ["sim a", "sim b"]);
        assert_eq!(lib.load("sim b").expect("loads"), p);
        lib.delete("sim a").expect("deletes");
        assert_eq!(lib.names().expect("readable"), ["sim b"]);
        assert!(lib.delete("sim a").expect_err("gone").is_not_found());
        assert!(lib.load("sim a").expect_err("gone").is_not_found());
    }

    fn refuses_bad_names(lib: &mut dyn ProfileLibrary) {
        for bad in ["", "../x", "a/b", ".hidden", "CON", "x\\y"] {
            assert!(lib.save(bad, &Profile::standard()).is_err(), "save {bad:?}");
            assert!(lib.load(bad).is_err(), "load {bad:?}");
            assert!(lib.delete(bad).is_err(), "delete {bad:?}");
        }
        assert!(
            lib.names().expect("readable").is_empty(),
            "nothing leaked in"
        );
    }

    #[test]
    fn memory_library_lists_saves_loads_and_deletes() {
        exercise(&mut MemLibrary::default());
        refuses_bad_names(&mut MemLibrary::default());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fs_library_lists_saves_loads_and_deletes_in_the_mappers_layout() {
        let dir = tempfile::tempdir().expect("temp dir");
        exercise(&mut FsLibrary::new(dir.path().join("profiles")));
        let dir2 = tempfile::tempdir().expect("temp dir");
        refuses_bad_names(&mut FsLibrary::new(dir2.path().join("profiles")));
        // The file is the mapper's own format: the mapper's store reads it.
        let mut lib = FsLibrary::new(dir.path().join("profiles"));
        lib.save("g", &Profile::standard()).expect("saves");
        let text =
            std::fs::read_to_string(dir.path().join("profiles").join("g.toml")).expect("file");
        assert_eq!(
            Profile::from_toml(&text).expect("valid toml"),
            Profile::standard()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_unreadable_library_is_an_error_not_an_empty_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("a-file");
        std::fs::write(&file, "x").expect("writes");
        assert!(FsLibrary::new(file).names().is_err());
    }

    #[test]
    fn the_starter_is_valid_and_maps_a_t8l_frame_that_the_standard_profile_refuses() {
        let starter = t8l_starter();
        assert!(validated(&starter).is_ok());
        let value = cog_t8l_link::gamepad::live_frame(
            1,
            1_000_000,
            true,
            &[1500, 2012, 988, 1500, 1500, 1500, 1500, 1500, 1500, 1500],
        );
        let frame = Frame::from_value(value).expect("the cog's own frame parses");
        let m = map_frame(&starter, "t8l-starter", &frame).expect("maps");
        assert!(
            (m.ry - 1.0).abs() < 1e-9,
            "ch1 at 2012 is full deflection: {}",
            m.ry
        );
        assert!(
            map_frame(&Profile::standard(), "default", &frame).is_err(),
            "the built-in profile reads buttons the radio stream does not carry"
        );
    }

    #[test]
    fn validated_holds_a_hand_edited_profile_to_the_file_rules() {
        let mut p = Profile::standard();
        assert!(validated(&p).is_ok());
        p.axes.lx = Some(AxisMap {
            deadzone: 1.5,
            ..AxisMap::from_source(0)
        });
        assert!(matches!(validated(&p), Err(ProfileError::Invalid(_))));
        p.axes.lx = Some(AxisMap {
            curve: 0.0,
            ..AxisMap::from_source(0)
        });
        assert!(validated(&p).is_err());
    }
}
