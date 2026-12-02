//! The `--channels` stream: the radio's raw channels (response `22`) as `gamepad.frame.v1`
//! frames, the shape `gamepad-in` publishes, so `gamepad-map` and `virtual-pad-out` can use the
//! radio without a Windows input API (Windows Gaming Input delivers only to a focused window).
//!
//! Pure: values in, JSON out. Reading the channels is the vendor page's own 20 ms poll of
//! command `02`; it is a read and never writes.
//!
//! Frame shape, matching `gamepad-in`:
//! - `device`: `{"id":"t8l","name":"RadioMaster T8L","uuid":"t8l"}`. The id is a string here
//!   (`gamepad-in` numbers its devices); the radio has no USB uuid the cog can read, so the id
//!   is repeated rather than inventing one.
//! - `axes`: always [`AXES`] entries, -1.0..1.0, in channel order; `axis_codes` is `0..=9`, so
//!   an axis keeps its position. A channel the radio did not send, or one outside the range
//!   the spec documents, is `null`, never a guess.
//! - `buttons`, `button_codes` and `hats` are empty: the radio reports channels, not buttons.
//! - `health` is `ok` for a live reading; any other value comes with null `axes` and a `hint`.
//! - `provenance` is `live` or `simulated`.

use serde_json::{json, Value};

use crate::wire::SCHEMA_GAMEPAD;

/// Channels in a frame. The spec's `22` layout carries channels 0 to 9.
pub const AXES: usize = 10;
/// The page's min, mid and max for a raw channel, in microseconds
/// (`docs/hardware/t8l-protocol.md`, response `22`). Mid minus min and max minus mid are both
/// 512, so the scale is symmetric.
pub const RAW_MIN: u16 = 988;
pub const RAW_MID: u16 = 1500;
pub const RAW_MAX: u16 = 2012;
/// How far outside min..max a raw value may sit and still be read as a (clamped) axis. Past this
/// the value is not a channel reading (0 or 65535 would otherwise read as full deflection) and
/// the axis is `null`.
pub const RAW_SLACK: u16 = 100;
/// How long without a channel reply before a no-reading frame is published instead, and how
/// often one is repeated.
pub const STALE_MS: u64 = 500;

/// One raw channel as -1.0..1.0, or `None` when it is not a plausible reading.
pub fn normalise(raw: u16) -> Option<f32> {
    if !(RAW_MIN - RAW_SLACK..=RAW_MAX + RAW_SLACK).contains(&raw) {
        return None;
    }
    let v = (f32::from(raw) - f32::from(RAW_MID)) / f32::from(RAW_MAX - RAW_MID);
    Some(v.clamp(-1.0, 1.0))
}

/// Why there is no reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// The radio is connected but is not answering the channel read.
    NoDevice,
    /// The serial link is down.
    NoSource,
}

impl Health {
    fn name(self) -> &'static str {
        match self {
            Self::NoDevice => "no_device",
            Self::NoSource => "no_source",
        }
    }
}

fn device() -> Value {
    json!({"id": "t8l", "name": "RadioMaster T8L", "uuid": "t8l"})
}

fn provenance(simulated: bool) -> &'static str {
    if simulated {
        "simulated"
    } else {
        "live"
    }
}

/// A live frame from the channels the radio sent (at most [`AXES`] are used; fewer leave the
/// rest `null`).
pub fn live_frame(seq: u64, t_ns: u64, simulated: bool, raw: &[u16]) -> Value {
    let axes: Vec<Value> = (0..AXES)
        .map(|i| match raw.get(i).copied().and_then(normalise) {
            Some(v) => json!(v),
            None => Value::Null,
        })
        .collect();
    json!({
        "schema": SCHEMA_GAMEPAD,
        "provenance": provenance(simulated),
        "health": "ok",
        "seq": seq,
        "t_ns": t_ns,
        "device": device(),
        "axes": axes,
        "axis_codes": (0..AXES).collect::<Vec<_>>(),
        "buttons": [],
        "button_codes": [],
        "hats": [],
    })
}

/// The report for "no reading": the reason is in `health` and `hint`, every value is null.
pub fn null_frame(seq: u64, t_ns: u64, simulated: bool, health: Health, hint: &str) -> Value {
    json!({
        "schema": SCHEMA_GAMEPAD,
        "provenance": provenance(simulated),
        "health": health.name(),
        "seq": seq,
        "t_ns": t_ns,
        "device": Value::Null,
        "axes": Value::Null,
        "axis_codes": Value::Null,
        "buttons": Value::Null,
        "button_codes": Value::Null,
        "hats": Value::Null,
        "hint": hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_min_mid_max_map_to_minus_one_zero_one() {
        assert_eq!(normalise(RAW_MIN), Some(-1.0));
        assert_eq!(normalise(RAW_MID), Some(0.0));
        assert_eq!(normalise(RAW_MAX), Some(1.0));
        assert_eq!(normalise(1244), Some(-0.5));
        assert_eq!(normalise(1756), Some(0.5));
    }

    #[test]
    fn values_just_past_the_range_clamp_and_wild_values_are_null() {
        assert_eq!(normalise(RAW_MIN - RAW_SLACK), Some(-1.0));
        assert_eq!(normalise(RAW_MAX + RAW_SLACK), Some(1.0));
        for wild in [
            0,
            1,
            RAW_MIN - RAW_SLACK - 1,
            RAW_MAX + RAW_SLACK + 1,
            u16::MAX,
        ] {
            assert_eq!(normalise(wild), None, "{wild}");
        }
    }

    #[test]
    fn a_live_frame_has_the_gamepad_in_shape_with_fixed_length_axes() {
        let raw = [988, 1500, 2012, 1244, 1756, 1500, 1500, 1500, 1500, 1500];
        let f = live_frame(7, 123, false, &raw);
        assert_eq!(f["schema"], "gamepad.frame.v1");
        assert_eq!(f["provenance"], "live");
        assert_eq!(f["health"], "ok");
        assert_eq!(
            (f["seq"].as_u64(), f["t_ns"].as_u64()),
            (Some(7), Some(123))
        );
        assert_eq!(f["device"]["id"], "t8l");
        assert_eq!(f["device"]["name"], "RadioMaster T8L");
        assert_eq!(f["axis_codes"], json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]));
        let axes = f["axes"].as_array().unwrap();
        assert_eq!(axes.len(), AXES);
        assert_eq!(
            axes[..5],
            [json!(-1.0), json!(0.0), json!(1.0), json!(-0.5), json!(0.5)]
        );
        assert_eq!(f["buttons"], json!([]));
        assert_eq!(f["button_codes"], json!([]));
        assert_eq!(f["hats"], json!([]));
        assert!(f.get("hint").is_none());
    }

    #[test]
    fn a_short_channel_list_keeps_the_length_and_nulls_the_missing_axes() {
        let f = live_frame(1, 1, true, &[1500; 9]);
        let axes = f["axes"].as_array().unwrap();
        assert_eq!(axes.len(), AXES);
        assert_eq!(axes[8], json!(0.0));
        assert!(axes[9].is_null());
        assert_eq!(f["axis_codes"].as_array().unwrap().len(), AXES);
        assert_eq!(f["provenance"], "simulated");
    }

    #[test]
    fn an_implausible_raw_value_is_a_null_axis_not_full_deflection() {
        let mut raw = [1500u16; AXES];
        raw[2] = 0;
        let f = live_frame(1, 1, false, &raw);
        assert!(f["axes"][2].is_null());
        assert_eq!(f["axes"][1], json!(0.0));
    }

    #[test]
    fn a_null_frame_says_why_and_carries_no_values() {
        for (h, name) in [
            (Health::NoDevice, "no_device"),
            (Health::NoSource, "no_source"),
        ] {
            let f = null_frame(2, 9, false, h, "why");
            assert_eq!(f["health"], name);
            assert_eq!(f["hint"], "why");
            for k in [
                "device",
                "axes",
                "axis_codes",
                "buttons",
                "button_codes",
                "hats",
            ] {
                assert!(f[k].is_null(), "{k}");
            }
            assert_eq!(f["schema"], "gamepad.frame.v1");
        }
    }
}
