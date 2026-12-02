//! The editable radio settings, the diff against what the radio reports, and the
//! `write_settings` command built from the diff. `t8l-link`'s own parser has the last word:
//! a draft it would refuse is refused here before anything is sent.

use cog_t8l_link::wire::{Cmd, parse_command_value};
use serde_json::{Map, Value, json};

/// Volume range the radio accepts.
pub const VOLUME: std::ops::RangeInclusive<u8> = 0..=25;
/// Stick modes 1 to 4.
pub const STICK_MODE: std::ops::RangeInclusive<u8> = 1..=4;
/// The values a SA..SE key can take.
pub const KEY_MODES: [u8; 5] = [1, 2, 3, 4, 6];
/// Dynamic-power key: 0 (off) to 6.
pub const DYNAMIC_POWER_KEY: std::ops::RangeInclusive<u8> = 0..=6;
/// The switch names, in `key_modes` order.
pub const KEY_NAMES: [&str; 5] = ["SA", "SB", "SC", "SD", "SE"];

/// The settings `t8l-link` can write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsDraft {
    pub volume: u8,
    /// `None` until the radio's channel map has been read.
    pub stick_mode: Option<u8>,
    pub key_modes: [u8; 5],
    pub rx_loss_warning: bool,
    pub low_power_warning: bool,
    /// 0.1 s units.
    pub power_on_time: u8,
    pub rx_voltage_delay_s: u8,
    pub rx_voltage_offset: i8,
    pub dynamic_power_key: u8,
}

/// One setting that differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub name: &'static str,
    pub from: String,
    pub to: String,
}

fn small(v: &Value) -> Option<u8> {
    v.as_u64().and_then(|n| u8::try_from(n).ok())
}

impl SettingsDraft {
    /// Read the settings out of a `t8l.state.v1` body; `None` while the radio has not
    /// reported its device info.
    #[must_use]
    pub fn from_state(state: &Value) -> Option<Self> {
        let info = state.get("device_info").filter(|v| v.is_object())?;
        let mut key_modes = [0u8; 5];
        for (slot, v) in key_modes.iter_mut().zip(info["key_modes"].as_array()?) {
            *slot = small(v)?;
        }
        Some(Self {
            volume: small(&info["volume"])?,
            stick_mode: small(&state["channel_map"]["stick_mode"]),
            key_modes,
            rx_loss_warning: info["rx_loss_warning"].as_bool()?,
            low_power_warning: info["low_power_warning"].as_bool()?,
            power_on_time: small(&info["power_on_time"])?,
            rx_voltage_delay_s: small(&info["rx_voltage_delay_s"])?,
            // The radio reports the raw byte; the write takes it as signed.
            rx_voltage_offset: i8::from_ne_bytes([small(&info["rx_voltage_offset"])?]),
            dynamic_power_key: small(&info["dynamic_power_key"])?,
        })
    }

    /// Every field of `self` that differs from `base`, in the order the cog writes them.
    #[must_use]
    pub fn diff(&self, base: &Self) -> Vec<Change> {
        let mut out = Vec::new();
        let mut add = |name, from: String, to: String| {
            if from != to {
                out.push(Change { name, from, to });
            }
        };
        add("volume", base.volume.to_string(), self.volume.to_string());
        if let (Some(b), Some(d)) = (base.stick_mode, self.stick_mode) {
            add("stick_mode", b.to_string(), d.to_string());
        }
        add(
            "key_modes",
            format!("{:?}", base.key_modes),
            format!("{:?}", self.key_modes),
        );
        add(
            "rx_loss_warning",
            base.rx_loss_warning.to_string(),
            self.rx_loss_warning.to_string(),
        );
        add(
            "low_power_warning",
            base.low_power_warning.to_string(),
            self.low_power_warning.to_string(),
        );
        add(
            "power_on_time",
            base.power_on_time.to_string(),
            self.power_on_time.to_string(),
        );
        add(
            "rx_voltage_delay_s",
            base.rx_voltage_delay_s.to_string(),
            self.rx_voltage_delay_s.to_string(),
        );
        add(
            "rx_voltage_offset",
            base.rx_voltage_offset.to_string(),
            self.rx_voltage_offset.to_string(),
        );
        add(
            "dynamic_power_key",
            base.dynamic_power_key.to_string(),
            self.dynamic_power_key.to_string(),
        );
        out
    }

    /// The `settings` object of a `write_settings` command holding only what changed.
    #[must_use]
    pub fn changed_settings(&self, base: &Self) -> Map<String, Value> {
        let mut m = Map::new();
        for c in self.diff(base) {
            let v = match c.name {
                "volume" => json!(self.volume),
                "stick_mode" => json!(self.stick_mode),
                "key_modes" => json!(self.key_modes),
                "rx_loss_warning" => json!(self.rx_loss_warning),
                "low_power_warning" => json!(self.low_power_warning),
                "power_on_time" => json!(self.power_on_time),
                "rx_voltage_delay_s" => json!(self.rx_voltage_delay_s),
                "rx_voltage_offset" => json!(self.rx_voltage_offset),
                "dynamic_power_key" => json!(self.dynamic_power_key),
                other => unreachable!("diff produced an unknown setting {other:?}"),
            };
            m.insert(c.name.to_string(), v);
        }
        m
    }

    /// Check that `t8l-link` would accept writing the changes from `base` to `self`.
    ///
    /// # Errors
    /// A sentence when nothing changed, or the cog's own refusal (reason and detail) for a
    /// value it would not write.
    pub fn check_write(&self, base: &Self) -> Result<Map<String, Value>, String> {
        let settings = self.changed_settings(base);
        if settings.is_empty() {
            return Err("nothing to write: the settings match the radio".into());
        }
        let probe = json!({"id": "check", "cmd": "write_settings", "settings": settings});
        match parse_command_value(&probe) {
            Ok((_, Cmd::WriteSettings(_))) => Ok(settings),
            Ok((_, other)) => Err(format!(
                "parsed as {} instead of write_settings",
                other.name()
            )),
            Err(r) => Err(format!("{}: {}", r.reason, r.detail)),
        }
    }
}

#[cfg(test)]
pub(crate) fn sample_state() -> Value {
    json!({
        "connected": true, "simulated": true, "device": "simulator", "baud": 460_800, "error": null,
        "device_info": {
            "volume": 10, "serial": "S1", "elrs_firmware": "3.4", "firmware_version": "1.2",
            "device_name": "RadioMaster T8L", "key_modes": [1,2,3,4,6,0],
            "rx_loss_warning": true, "low_power_warning": false, "power_on_time": 20,
            "rx_voltage_delay_s": 3, "rx_voltage_offset": 251, "dynamic_power_key": 2
        },
        "channel_map": {"stick_mode": 2},
        "status": {"bound": true, "downlink_rssi_raw": 40, "uplink_rssi_raw": 41, "tx_battery_percent": 80},
        "trim_centre": {"centre": [2048, 2048, 2048, 2048], "trim": [0, 0, 0, 0]},
        "calibration": {"sweeping": false, "centres": [2048, 2048, 2048, 2048], "ready": true}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> SettingsDraft {
        SettingsDraft::from_state(&sample_state()).expect("sample state has device info")
    }

    #[test]
    fn reads_the_state_including_the_signed_offset() {
        let b = base();
        assert_eq!(
            (b.volume, b.stick_mode, b.key_modes),
            (10, Some(2), [1, 2, 3, 4, 6])
        );
        assert_eq!(b.rx_voltage_offset, -5, "raw 251 is -5 as a signed byte");
    }

    #[test]
    fn no_device_info_is_none_not_a_default() {
        assert!(
            SettingsDraft::from_state(&json!({"connected": false, "device_info": null})).is_none()
        );
        assert!(SettingsDraft::from_state(&json!({})).is_none());
    }

    #[test]
    fn an_unchanged_draft_has_an_empty_diff_and_refuses_to_write() {
        let b = base();
        assert!(b.diff(&b).is_empty());
        assert!(b.check_write(&b).unwrap_err().contains("nothing to write"));
    }

    #[test]
    fn the_diff_names_every_change_and_the_command_carries_only_those() {
        let b = base();
        let mut d = b.clone();
        d.volume = 12;
        d.key_modes[4] = 3;
        d.rx_voltage_offset = -6;
        let names: Vec<_> = d.diff(&b).iter().map(|c| c.name).collect();
        assert_eq!(names, ["volume", "key_modes", "rx_voltage_offset"]);
        let v = d.check_write(&b).expect("valid");
        assert_eq!(v.len(), 3);
        assert_eq!(v["volume"], 12);
        assert_eq!(v["key_modes"], json!([1, 2, 3, 4, 3]));
        assert_eq!(v["rx_voltage_offset"], -6);
        assert!(!v.contains_key("stick_mode"));
    }

    #[test]
    fn values_the_cog_would_refuse_are_refused_here_with_its_reason() {
        let b = base();
        let refused = |what: &str, edit: &dyn Fn(&mut SettingsDraft)| {
            let mut d = b.clone();
            edit(&mut d);
            let e = d.check_write(&b).expect_err(what);
            assert!(e.starts_with("invalid_argument"), "{what}: {e}");
        };
        refused("volume", &|d| d.volume = 26);
        refused("stick", &|d| d.stick_mode = Some(5));
        refused("key mode 5", &|d| d.key_modes[0] = 5);
        refused("dynamic key", &|d| d.dynamic_power_key = 7);
    }

    #[test]
    fn an_unknown_stick_mode_is_never_diffed() {
        let mut b = base();
        b.stick_mode = None;
        let mut d = b.clone();
        d.stick_mode = Some(3);
        assert!(
            d.diff(&b).is_empty(),
            "no baseline means no change to preview"
        );
    }
}
