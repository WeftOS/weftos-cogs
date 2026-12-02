//! Native profile persistence: `<dir>/<name>.toml`, written atomically (ADR-191).
//!
//! Not built for wasm: there the host supplies and stores profile TOML text through
//! [`crate::storage::MemoryStorage`].

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::profile::{Profile, ProfileError, ProfileName};
use crate::storage::ProfileStorage;

/// The directory that holds `<name>.toml` profiles.
#[derive(Debug, Clone)]
pub struct FsStore {
    dir: PathBuf,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl FsStore {
    /// A store over `dir`; the directory is created on the first save.
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `<user config dir>/weftos/gamepad-profiles`, or `None` when the platform has no config dir.
    #[must_use]
    pub fn default_dir() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("weftos").join("gamepad-profiles"))
    }

    /// The directory this store reads and writes.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_of(&self, name: &ProfileName) -> PathBuf {
        self.dir.join(format!("{}.toml", name.as_str()))
    }

    /// Read and validate `<name>.toml`.
    ///
    /// # Errors
    /// [`ProfileError::NotFound`], [`ProfileError::Io`], or the parse and validation errors.
    pub fn load(&self, name: &ProfileName) -> Result<Profile, ProfileError> {
        let path = self.path_of(name);
        let file = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ProfileError::NotFound {
                    name: name.as_str().to_string(),
                })
            }
            Err(source) => return Err(ProfileError::Io { path, source }),
        };
        let mut text = String::new();
        let n = file
            .take(crate::profile::MAX_PROFILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|source| ProfileError::Io {
                path: path.clone(),
                source,
            })?;
        if n as u64 > crate::profile::MAX_PROFILE_BYTES {
            let max = crate::profile::MAX_PROFILE_BYTES;
            return Err(ProfileError::Invalid(format!(
                "file is larger than {max} bytes"
            )));
        }
        Profile::from_toml(&text)
    }

    /// Validate and write `<name>.toml` atomically: a temp file in the same directory is
    /// synced, then renamed over the target, so a reader sees the old or the new file.
    ///
    /// # Errors
    /// [`ProfileError::Invalid`] before anything is written; [`ProfileError::Io`] otherwise.
    pub fn save(&self, name: &ProfileName, profile: &Profile) -> Result<(), ProfileError> {
        let text = profile.to_toml()?;
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| ProfileError::Io { path, source }
        };
        fs::create_dir_all(&self.dir).map_err(io(&self.dir))?;
        let target = self.path_of(name);
        let tmp = self.dir.join(format!(
            ".{}.tmp-{}-{}",
            name.as_str(),
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &target)
        })();
        if let Err(source) = result {
            let _ = fs::remove_file(&tmp);
            return Err(ProfileError::Io {
                path: target,
                source,
            });
        }
        #[cfg(unix)]
        if let Ok(d) = fs::File::open(&self.dir) {
            let _ = d.sync_all(); // best effort: make the rename durable
        }
        Ok(())
    }

    /// The names of the stored profiles, sorted. A directory that does not exist yet holds
    /// no profiles and gives an empty list; any other failure to read it is an error. A file
    /// that is not `<valid name>.toml` (a temp file, a note) is not a profile and is skipped.
    ///
    /// # Errors
    /// [`ProfileError::Io`] when the directory exists but cannot be read.
    pub fn list(&self) -> Result<Vec<ProfileName>, ProfileError> {
        let io = |source| ProfileError::Io {
            path: self.dir.clone(),
            source,
        };
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io(e)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let file = entry.map_err(io)?.file_name();
            let Some(stem) = file.to_str().and_then(|f| f.strip_suffix(".toml")) else {
                continue;
            };
            if let Ok(n) = ProfileName::new(stem) {
                names.push(n);
            }
        }
        names.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        Ok(names)
    }

    /// Delete `<name>.toml`.
    ///
    /// # Errors
    /// [`ProfileError::NotFound`] when there is no such profile, else [`ProfileError::Io`].
    pub fn remove(&self, name: &ProfileName) -> Result<(), ProfileError> {
        let path = self.path_of(name);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ProfileError::NotFound {
                name: name.as_str().to_string(),
            }),
            Err(source) => Err(ProfileError::Io { path, source }),
        }
    }
}

impl ProfileStorage for FsStore {
    fn load(&self, name: &ProfileName) -> Result<Profile, ProfileError> {
        FsStore::load(self, name)
    }

    fn save(&mut self, name: &ProfileName, profile: &Profile) -> Result<(), ProfileError> {
        FsStore::save(self, name, profile)
    }
}

#[cfg(test)]
mod testutil {
    use std::path::PathBuf;

    /// A scratch directory removed on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!(
                "gamepad-map-{label}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).expect("scratch dir is creatable");
            Self(p)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::Scratch;
    use super::*;
    use crate::profile::{
        AxisMap, Button, ButtonMap, ButtonSource, Calibration, Input, Launch, When,
    };

    fn name(s: &str) -> ProfileName {
        ProfileName::new(s).expect("valid name")
    }
    fn rich() -> Profile {
        let mut p = Profile::standard();
        p.description = Some("flight sim".into());
        p.launch = Some(Launch {
            program: "C:/Sims/sim.exe".into(),
            args: vec!["--fullscreen".into(), "a b".into()],
        });
        p.axes.ly = Some(AxisMap {
            input: Input::Code(2),
            invert: true,
            deadzone: 0.05,
            curve: 1.7,
            calibration: Calibration {
                min: -0.93,
                center: 0.02,
                max: 0.88,
            },
        });
        p.buttons.push(ButtonMap {
            target: Button::Y,
            source: ButtonSource::AxisThreshold {
                axis: Input::Index(6),
                threshold: -0.25,
                when: When::Below,
            },
        });
        p
    }

    #[test]
    fn persist_then_reload_is_identical() {
        let s = Scratch::new("roundtrip");
        let store = FsStore::new(s.0.join("nested").join("profiles"));
        let p = rich();
        store.save(&name("flight sim"), &p).unwrap();
        assert_eq!(store.load(&name("flight sim")).unwrap(), p);
        // Overwrite replaces, and leaves no temp file behind.
        let mut q = p.clone();
        q.description = Some("changed".into());
        store.save(&name("flight sim"), &q).unwrap();
        assert_eq!(store.load(&name("flight sim")).unwrap(), q);
        let left: Vec<_> = fs::read_dir(store.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn standard_profile_round_trips_and_is_valid() {
        let s = Scratch::new("standard");
        let store = FsStore::new(s.0.clone());
        store.save(&name("std"), &Profile::standard()).unwrap();
        assert_eq!(store.load(&name("std")).unwrap(), Profile::standard());
    }

    #[test]
    fn missing_profile_is_not_found() {
        let s = Scratch::new("missing");
        let err = FsStore::new(s.0.clone()).load(&name("nope")).unwrap_err();
        assert!(matches!(err, ProfileError::NotFound { .. }), "{err}");
    }

    #[test]
    fn a_broken_profile_is_never_written() {
        let s = Scratch::new("noWrite");
        let store = FsStore::new(s.0.join("p"));
        let mut p = Profile::standard();
        p.axes.lx = Some(AxisMap {
            deadzone: 5.0,
            ..AxisMap::from_source(0)
        });
        assert!(matches!(
            store.save(&name("bad"), &p),
            Err(ProfileError::Invalid(_))
        ));
        assert!(!store.dir().exists());
    }

    #[test]
    fn list_is_sorted_skips_non_profiles_and_a_missing_dir_is_empty() {
        let s = Scratch::new("list");
        let store = FsStore::new(s.0.join("p"));
        assert!(store.list().unwrap().is_empty(), "no directory yet");
        store.save(&name("b game"), &Profile::standard()).unwrap();
        store.save(&name("a"), &Profile::standard()).unwrap();
        fs::write(store.dir().join("notes.txt"), "x").unwrap();
        fs::write(store.dir().join("..bad.toml"), "x").unwrap();
        fs::write(store.dir().join(".hidden.toml"), "x").unwrap();
        let got: Vec<String> = store
            .list()
            .unwrap()
            .iter()
            .map(|n| n.as_str().to_string())
            .collect();
        assert_eq!(got, ["a", "b game"]);
    }

    #[test]
    fn list_of_a_path_that_is_a_file_is_an_error_not_empty() {
        let s = Scratch::new("listfile");
        let file = s.0.join("not-a-dir");
        fs::write(&file, "x").unwrap();
        assert!(matches!(
            FsStore::new(file).list(),
            Err(ProfileError::Io { .. })
        ));
    }

    #[test]
    fn remove_deletes_the_file_and_refuses_a_missing_one() {
        let s = Scratch::new("remove");
        let store = FsStore::new(s.0.clone());
        store.save(&name("x"), &Profile::standard()).unwrap();
        store.remove(&name("x")).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(matches!(
            store.remove(&name("x")),
            Err(ProfileError::NotFound { .. })
        ));
    }

    #[test]
    fn oversized_profile_file_is_refused() {
        let s = Scratch::new("big");
        let store = FsStore::new(s.0.clone());
        fs::write(
            s.0.join("big.toml"),
            format!("description = \"{}\"", "x".repeat(70_000)),
        )
        .unwrap();
        assert!(matches!(
            store.load(&name("big")),
            Err(ProfileError::Invalid(_))
        ));
    }
}
