//! The Linux backend: joysticks and gamepads read straight from `/dev/input/event*` with
//! the pure-Rust `evdev` crate (no libudev, no C build). This is the only file that names
//! the crate; the decisions it makes (what is a joystick, how a value is scaled, which
//! elements a frame lists) are in the pure `evmap` module.
//!
//! Each device's whole declared axis and button set is listed in every frame, so a frame
//! has one length and one order for as long as the device is connected. New devices are
//! found by rescanning the directory about once a second, which also covers hotplug.
//! A device that fails to read is dropped and re-opened on a later scan if it is still
//! there. Not covered: devices the user cannot open (no read permission on the node) are
//! skipped silently, so a permissions problem looks like "no device"; the guide says so.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use evdev::KeyCode;

use crate::evmap::{self, AbsSample};
use crate::frame::{uuid_hex, Device, Provenance, RawState};
use crate::pad::PadSource;

/// Where the kernel exposes input devices.
pub const INPUT_DIR: &str = "/dev/input";

/// How often the directory is rescanned for new devices.
const SCAN_EVERY: Duration = Duration::from_secs(1);

/// Reads of one device per pump, so a device that never stops talking cannot hold the loop.
const MAX_READS_PER_PUMP: usize = 64;

struct Pad {
    dev: evdev::Device,
    info: Device,
    abs_codes: Vec<u16>,
    key_codes: Vec<u16>,
}

pub struct EvdevPads {
    dir: PathBuf,
    pads: BTreeMap<u64, Pad>,
    /// Event nodes already looked at and found not to be joysticks.
    skipped: BTreeSet<u64>,
    last_scan: Option<Instant>,
}

impl EvdevPads {
    /// Open the input layer on `/dev/input`.
    ///
    /// # Errors
    /// When the directory cannot be listed (no input subsystem here).
    pub fn open() -> Result<Self, String> {
        Self::with_dir(INPUT_DIR)
    }

    /// As [`EvdevPads::open`] on another directory; for tests.
    ///
    /// # Errors
    /// When `dir` cannot be listed.
    pub fn with_dir(dir: impl AsRef<Path>) -> Result<Self, String> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::read_dir(&dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let mut me = Self {
            dir,
            pads: BTreeMap::new(),
            skipped: BTreeSet::new(),
            last_scan: None,
        };
        me.rescan();
        Ok(me)
    }

    fn scan_due(&self) -> bool {
        self.last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY)
    }

    /// Open event nodes not seen yet and forget nodes that are gone.
    fn rescan(&mut self) {
        self.last_scan = Some(Instant::now());
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            // The directory vanished: nothing is connected.
            self.pads.clear();
            self.skipped.clear();
            return;
        };
        let nodes: BTreeMap<u64, PathBuf> = rd
            .filter_map(Result::ok)
            .filter_map(|e| {
                let n = evmap::event_number(e.file_name().to_str()?)?;
                Some((n, e.path()))
            })
            .collect();
        self.pads.retain(|n, _| nodes.contains_key(n));
        self.skipped.retain(|n| nodes.contains_key(n));
        for (n, path) in nodes {
            if self.pads.contains_key(&n) || self.skipped.contains(&n) {
                continue;
            }
            match Self::try_open(n, &path) {
                Opened::Pad(p) => {
                    self.pads.insert(n, *p);
                }
                Opened::NotAJoystick => {
                    self.skipped.insert(n);
                }
                // Unreadable now (permissions, a node going away): try again next scan.
                Opened::Unreadable => {}
            }
        }
    }

    fn try_open(number: u64, path: &Path) -> Opened {
        let Ok(dev) = evdev::Device::open(path) else {
            return Opened::Unreadable;
        };
        let abs_codes: Vec<u16> = dev
            .supported_absolute_axes()
            .map(|s| s.iter().map(|a| a.0).collect())
            .unwrap_or_default();
        let key_codes: Vec<u16> = dev
            .supported_keys()
            .map(|s| {
                s.iter()
                    .map(|k| k.0)
                    .filter(|c| evmap::is_button_code(*c))
                    .collect()
            })
            .unwrap_or_default();
        if !evmap::is_joystick(&abs_codes, &key_codes) {
            return Opened::NotAJoystick;
        }
        // The cog polls; a blocking read would hang it on a quiet stick.
        if dev.set_nonblocking(true).is_err() {
            return Opened::Unreadable;
        }
        let id = dev.input_id();
        let info = Device {
            id: number,
            name: dev.name().unwrap_or("unknown joystick").to_string(),
            uuid: uuid_hex(evmap::device_uuid(
                id.bus_type().0,
                id.vendor(),
                id.product(),
                id.version(),
            )),
        };
        Opened::Pad(Box::new(Pad {
            dev,
            info,
            abs_codes,
            key_codes,
        }))
    }
}

enum Opened {
    Pad(Box<Pad>),
    NotAJoystick,
    Unreadable,
}

impl Pad {
    /// Apply what the kernel has queued to the cached state. `false` when the device is gone
    /// or unreadable.
    fn drain(&mut self) -> bool {
        for _ in 0..MAX_READS_PER_PUMP {
            match self.dev.fetch_events() {
                // Consuming the iterator is what applies the events to the cached state.
                Ok(events) => events.for_each(drop),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
        true
    }

    fn state(&self) -> RawState {
        let st = self.dev.cached_state();
        let abs: Vec<AbsSample> = st
            .abs_vals()
            .map(|vals| {
                self.abs_codes
                    .iter()
                    .filter_map(|c| {
                        let a = vals.get(usize::from(*c))?;
                        Some(AbsSample {
                            code: *c,
                            value: a.value,
                            min: a.minimum,
                            max: a.maximum,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let keys: Vec<(u16, bool)> = self
            .key_codes
            .iter()
            .map(|c| {
                let down = st.key_vals().is_some_and(|k| k.contains(KeyCode(*c)));
                (*c, down)
            })
            .collect();
        evmap::build_raw(&abs, &keys)
    }
}

impl PadSource for EvdevPads {
    fn pump(&mut self) {
        if self.scan_due() {
            self.rescan();
        }
        self.pads.retain(|_, p| p.drain());
    }

    fn devices(&self) -> Vec<Device> {
        self.pads.values().map(|p| p.info.clone()).collect()
    }

    fn read(&self, id: u64) -> Option<RawState> {
        self.pads.get(&id).map(Pad::state)
    }

    fn provenance(&self) -> Provenance {
        Provenance::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("gamepad-in-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_missing_input_directory_is_refused_not_an_empty_list() {
        let err = EvdevPads::with_dir("/nonexistent/gamepad-in-input")
            .err()
            .expect("must refuse");
        assert!(err.contains("cannot list"), "{err}");
    }

    #[test]
    fn an_empty_directory_has_no_devices() {
        let dir = scratch("empty");
        let mut p = EvdevPads::with_dir(&dir).unwrap();
        p.pump();
        assert!(p.devices().is_empty());
        assert!(p.read(0).is_none());
    }

    #[test]
    fn nodes_that_are_not_devices_are_ignored_and_never_crash_the_scan() {
        let dir = scratch("junk");
        // A regular file named like an event node cannot answer the evdev ioctls, and files
        // that are not event nodes are not even tried.
        std::fs::write(dir.join("event3"), b"not a device").unwrap();
        std::fs::write(dir.join("js0"), b"").unwrap();
        std::fs::write(dir.join("mice"), b"").unwrap();
        let mut p = EvdevPads::with_dir(&dir).unwrap();
        p.pump();
        assert!(p.devices().is_empty());
    }

    #[test]
    fn a_vanished_directory_drops_every_device() {
        let dir = scratch("gone");
        let mut p = EvdevPads::with_dir(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        p.last_scan = None;
        p.pump();
        assert!(p.devices().is_empty());
    }
}
