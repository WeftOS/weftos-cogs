//! The `gamepad.frame.v1` frame and its pure construction. No hardware, no clock, no I/O:
//! everything here is a function of its arguments so it is unit-tested without a device.

use serde::Serialize;

pub const SCHEMA: &str = "gamepad.frame.v1";

/// Where a frame's values came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provenance {
    Live,
    Simulated,
}

/// What the cog could establish. Anything but `Ok` carries null axes, buttons and hats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// A device was found and read.
    Ok,
    /// The input layer works but no (matching) device is connected.
    NoDevice,
    /// The input layer could not be opened at all.
    NoSource,
    /// `--device` matched more than one connected device.
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Device {
    pub id: u64,
    pub name: String,
    pub uuid: String,
}

/// One device's state as the input layer reports it, before normalisation. Each element
/// carries the platform code it was reported under so a consumer can tell elements apart
/// across frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawState {
    pub axes: Vec<(u32, f32)>,
    pub buttons: Vec<(u32, bool)>,
    /// Hat switches as an (x, y) pair each.
    pub hats: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Frame {
    pub schema: &'static str,
    pub provenance: Provenance,
    pub health: Health,
    pub seq: u64,
    pub t_ns: u64,
    pub device: Option<Device>,
    /// -1.0..1.0 each, in ascending `axis_codes` order. A value the device reported as
    /// not-a-number is `null`, never a guess.
    pub axes: Option<Vec<Option<f32>>>,
    pub axis_codes: Option<Vec<u32>>,
    pub buttons: Option<Vec<bool>>,
    pub button_codes: Option<Vec<u32>>,
    /// Each hat as `[x, y]`, every component -1, 0 or 1.
    pub hats: Option<Vec<[i8; 2]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Frame {
    /// True when `other` carries the same reading, ignoring when it was taken.
    pub fn same_reading(&self, other: &Frame) -> bool {
        let mut o = other.clone();
        o.seq = self.seq;
        o.t_ns = self.t_ns;
        *self == o
    }
}

/// An axis value kept inside -1.0..1.0; `None` for NaN or infinity.
pub fn normalise_axis(v: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(-1.0, 1.0))
}

/// A hat component as -1, 0 or 1. Components inside the dead band (|v| < 0.5) read 0; a
/// non-finite component also reads 0 because a hat has no way to say "unknown" here and
/// 0 is its rest position, which is also what a released hat reports.
pub fn quantise_hat(v: f32) -> i8 {
    if !v.is_finite() || v.abs() < 0.5 {
        0
    } else if v > 0.0 {
        1
    } else {
        -1
    }
}

/// Build the frame for a connected device. Elements are ordered by ascending platform code
/// so the position of an element is stable from frame to frame.
pub fn build_frame(
    device: &Device,
    raw: &RawState,
    seq: u64,
    t_ns: u64,
    provenance: Provenance,
) -> Frame {
    let mut axes = raw.axes.clone();
    axes.sort_by_key(|(c, _)| *c);
    let mut buttons = raw.buttons.clone();
    buttons.sort_by_key(|(c, _)| *c);
    Frame {
        schema: SCHEMA,
        provenance,
        health: Health::Ok,
        seq,
        t_ns,
        device: Some(device.clone()),
        axis_codes: Some(axes.iter().map(|(c, _)| *c).collect()),
        axes: Some(axes.iter().map(|(_, v)| normalise_axis(*v)).collect()),
        button_codes: Some(buttons.iter().map(|(c, _)| *c).collect()),
        buttons: Some(buttons.iter().map(|(_, b)| *b).collect()),
        hats: Some(
            raw.hats
                .iter()
                .map(|(x, y)| [quantise_hat(*x), quantise_hat(*y)])
                .collect(),
        ),
        hint: None,
    }
}

/// The report for "no reading": every value is null, the reason is in `health` and `hint`.
pub fn null_frame(
    health: Health,
    hint: String,
    seq: u64,
    t_ns: u64,
    provenance: Provenance,
) -> Frame {
    debug_assert!(health != Health::Ok, "an Ok frame needs a device");
    Frame {
        schema: SCHEMA,
        provenance,
        health,
        seq,
        t_ns,
        device: None,
        axes: None,
        axis_codes: None,
        buttons: None,
        button_codes: None,
        hats: None,
        hint: Some(hint),
    }
}

/// Lower-case hex of a 16-byte device UUID.
pub fn uuid_hex(bytes: [u8; 16]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Decides which frames to print: one whenever the reading changes, and a heartbeat at
/// least every `heartbeat_ns` so a quiet stick is told apart from a dead cog.
#[derive(Debug)]
pub struct Throttle {
    heartbeat_ns: u64,
    last: Option<Frame>,
    last_emit_ns: u64,
}

impl Throttle {
    pub fn new(heartbeat_ns: u64) -> Self {
        Self {
            heartbeat_ns,
            last: None,
            last_emit_ns: 0,
        }
    }

    pub fn should_emit(&mut self, f: &Frame) -> bool {
        let due = match &self.last {
            None => true,
            Some(prev) => {
                !prev.same_reading(f)
                    || f.t_ns.saturating_sub(self.last_emit_ns) >= self.heartbeat_ns
            }
        };
        if due {
            self.last = Some(f.clone());
            self.last_emit_ns = f.t_ns;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev() -> Device {
        Device {
            id: 3,
            name: "Test Pad".into(),
            uuid: "00112233445566778899aabbccddeeff".into(),
        }
    }

    #[test]
    fn axis_is_clamped_and_non_finite_is_null() {
        assert_eq!(normalise_axis(0.25), Some(0.25));
        assert_eq!(normalise_axis(7.0), Some(1.0));
        assert_eq!(normalise_axis(-7.0), Some(-1.0));
        assert_eq!(normalise_axis(f32::NAN), None);
        assert_eq!(normalise_axis(f32::INFINITY), None);
        assert_eq!(normalise_axis(f32::NEG_INFINITY), None);
    }

    #[test]
    fn hat_components_quantise_with_a_dead_band() {
        assert_eq!(quantise_hat(0.49), 0);
        assert_eq!(quantise_hat(0.5), 1);
        assert_eq!(quantise_hat(-0.5), -1);
        assert_eq!(quantise_hat(-1.0), -1);
        assert_eq!(quantise_hat(1.0), 1);
        assert_eq!(quantise_hat(f32::NAN), 0);
    }

    #[test]
    fn build_frame_orders_by_code_and_carries_the_device() {
        let raw = RawState {
            axes: vec![(5, 0.5), (1, -2.0), (3, f32::NAN)],
            buttons: vec![(9, true), (2, false)],
            hats: vec![(1.0, -0.2), (-1.0, 1.0)],
        };
        let f = build_frame(&dev(), &raw, 7, 99, Provenance::Live);
        assert_eq!(f.schema, "gamepad.frame.v1");
        assert_eq!(f.health, Health::Ok);
        assert_eq!(f.seq, 7);
        assert_eq!(f.t_ns, 99);
        assert_eq!(f.device, Some(dev()));
        assert_eq!(f.axis_codes, Some(vec![1, 3, 5]));
        assert_eq!(f.axes, Some(vec![Some(-1.0), None, Some(0.5)]));
        assert_eq!(f.button_codes, Some(vec![2, 9]));
        assert_eq!(f.buttons, Some(vec![false, true]));
        assert_eq!(f.hats, Some(vec![[1, 0], [-1, 1]]));
        assert_eq!(f.hint, None);
    }

    #[test]
    fn frame_serialises_to_the_contract_shape() {
        let raw = RawState {
            axes: vec![(0, 0.5)],
            buttons: vec![(0, true)],
            hats: vec![(0.0, 1.0)],
        };
        let v =
            serde_json::to_value(build_frame(&dev(), &raw, 1, 2, Provenance::Simulated)).unwrap();
        assert_eq!(v["schema"], "gamepad.frame.v1");
        assert_eq!(v["provenance"], "simulated");
        assert_eq!(v["health"], "ok");
        assert_eq!(v["device"]["id"], 3);
        assert_eq!(v["device"]["name"], "Test Pad");
        assert_eq!(v["device"]["uuid"], "00112233445566778899aabbccddeeff");
        assert_eq!(v["axes"], serde_json::json!([0.5]));
        assert_eq!(v["buttons"], serde_json::json!([true]));
        assert_eq!(v["hats"], serde_json::json!([[0, 1]]));
        assert_eq!(v["t_ns"], 2);
        assert!(v.get("hint").is_none());
    }

    #[test]
    fn null_frame_has_no_values_and_says_why() {
        let f = null_frame(
            Health::NoDevice,
            "plug one in".into(),
            4,
            5,
            Provenance::Live,
        );
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["health"], "no_device");
        assert_eq!(v["provenance"], "live");
        for k in [
            "device",
            "axes",
            "axis_codes",
            "buttons",
            "button_codes",
            "hats",
        ] {
            assert!(v[k].is_null(), "{k} must be null");
        }
        assert_eq!(v["hint"], "plug one in");
    }

    #[test]
    fn health_names_are_stable() {
        for (h, s) in [
            (Health::Ok, "ok"),
            (Health::NoDevice, "no_device"),
            (Health::NoSource, "no_source"),
            (Health::Ambiguous, "ambiguous"),
        ] {
            assert_eq!(serde_json::to_value(h).unwrap(), s);
        }
    }

    #[test]
    fn uuid_hex_is_32_lowercase_digits() {
        let mut b = [0u8; 16];
        b[0] = 0xab;
        b[15] = 0x01;
        assert_eq!(uuid_hex(b), "ab000000000000000000000000000001");
    }

    #[test]
    fn same_reading_ignores_time_but_not_values() {
        let raw = RawState {
            axes: vec![(0, 0.0)],
            ..RawState::default()
        };
        let a = build_frame(&dev(), &raw, 1, 10, Provenance::Live);
        let b = build_frame(&dev(), &raw, 2, 20, Provenance::Live);
        assert!(a.same_reading(&b));
        let moved = RawState {
            axes: vec![(0, 0.1)],
            ..RawState::default()
        };
        let c = build_frame(&dev(), &moved, 3, 30, Provenance::Live);
        assert!(!a.same_reading(&c));
    }

    #[test]
    fn throttle_emits_on_change_and_on_heartbeat_only() {
        let raw = RawState {
            axes: vec![(0, 0.0)],
            ..RawState::default()
        };
        let mut t = Throttle::new(1_000);
        let f = |seq, t_ns, raw: &RawState| build_frame(&dev(), raw, seq, t_ns, Provenance::Live);
        assert!(t.should_emit(&f(1, 0, &raw)), "first frame is always due");
        assert!(
            !t.should_emit(&f(2, 500, &raw)),
            "unchanged and not yet due"
        );
        assert!(t.should_emit(&f(3, 1_000, &raw)), "heartbeat is due");
        assert!(!t.should_emit(&f(4, 1_500, &raw)));
        let moved = RawState {
            axes: vec![(0, 0.5)],
            ..RawState::default()
        };
        assert!(
            t.should_emit(&f(5, 1_600, &moved)),
            "a change is due at once"
        );
    }
}
