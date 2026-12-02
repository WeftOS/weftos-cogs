//! The pure half of the Linux evdev backend: which `/dev/input` devices are joysticks, how
//! an absolute-axis reading becomes -1..1, how a device's UUID is built, and how its
//! declared elements and current state become a [`RawState`] of fixed shape. No I/O, so it
//! is tested on every host; `hid_evdev` (Linux only) feeds it from the kernel.

use crate::frame::RawState;

/// First hat axis (`ABS_HAT0X`). The kernel numbers hats in X, Y pairs up to `ABS_HAT3Y`.
pub const ABS_HAT0X: u16 = 0x10;
/// Last hat axis (`ABS_HAT3Y`).
pub const ABS_HAT3Y: u16 = 0x17;

/// `BTN_JOYSTICK` (`BTN_TRIGGER`): the first joystick button.
const BTN_JOYSTICK: u16 = 0x120;
/// `BTN_THUMBR`: the last button of the joystick and gamepad blocks.
const BTN_GAMEPAD_END: u16 = 0x13e;
/// `BTN_TRIGGER_HAPPY1` to `BTN_TRIGGER_HAPPY40`: extra buttons on large pads and radios.
const BTN_TRIGGER_HAPPY: std::ops::RangeInclusive<u16> = 0x2c0..=0x2e7;
/// `BTN_DIGI` block (pens, fingers, touch): a digitiser or touchpad, not a joystick.
const BTN_DIGI: std::ops::RangeInclusive<u16> = 0x140..=0x14f;
/// Key codes from here up are buttons; below are keyboard keys, which a joystick cog ignores.
const FIRST_BUTTON_CODE: u16 = 0x100;

/// True for an `/dev/input` device that is a joystick or gamepad: it has absolute axes and
/// at least one joystick, gamepad or trigger-happy button, and is not a digitiser. Mice,
/// keyboards, touchpads, tablets and motion sensors fail this.
#[must_use]
pub fn is_joystick(abs_codes: &[u16], key_codes: &[u16]) -> bool {
    !abs_codes.is_empty()
        && key_codes
            .iter()
            .any(|k| (BTN_JOYSTICK..=BTN_GAMEPAD_END).contains(k) || BTN_TRIGGER_HAPPY.contains(k))
        && !key_codes.iter().any(|k| BTN_DIGI.contains(k))
}

/// True when `code` is a button code rather than a keyboard key.
#[must_use]
pub fn is_button_code(code: u16) -> bool {
    code >= FIRST_BUTTON_CODE
}

/// An absolute axis reading with the range the device declared for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsSample {
    pub code: u16,
    pub value: i32,
    pub min: i32,
    pub max: i32,
}

/// `value` scaled from `min..=max` to -1..1. A device that declares an empty range gives NaN
/// (reported as `null`): there is no honest position to report.
#[must_use]
pub fn normalise_abs(value: i32, min: i32, max: i32) -> f32 {
    if max <= min {
        return f32::NAN;
    }
    let span = f64::from(max) - f64::from(min);
    let pos = (f64::from(value) - f64::from(min)) / span;
    (pos * 2.0 - 1.0).clamp(-1.0, 1.0) as f32
}

/// True for the hat axes `ABS_HAT0X..=ABS_HAT3Y`.
#[must_use]
pub fn is_hat_axis(code: u16) -> bool {
    (ABS_HAT0X..=ABS_HAT3Y).contains(&code)
}

/// The device's state as a [`RawState`]. `abs` and `keys` are the device's whole declared
/// element set, not just what has reported, so the shape is the same on every call: axes
/// in the order given, buttons likewise, and one hat per declared hat pair.
#[must_use]
pub fn build_raw(abs: &[AbsSample], keys: &[(u16, bool)]) -> RawState {
    let mut raw = RawState::default();
    let mut hats: [Option<(f32, f32)>; 4] = [None; 4];
    for a in abs {
        if is_hat_axis(a.code) {
            let n = usize::from((a.code - ABS_HAT0X) / 2);
            let v = a.value as f32;
            let slot = hats[n].get_or_insert((0.0, 0.0));
            if (a.code - ABS_HAT0X).is_multiple_of(2) {
                slot.0 = v;
            } else {
                slot.1 = v;
            }
        } else {
            raw.axes
                .push((u32::from(a.code), normalise_abs(a.value, a.min, a.max)));
        }
    }
    raw.hats = hats.into_iter().flatten().collect();
    raw.buttons = keys
        .iter()
        .filter(|(c, _)| is_button_code(*c))
        .map(|(c, down)| (u32::from(*c), *down))
        .collect();
    raw
}

/// A 16-byte device UUID in the SDL layout gilrs uses on Linux: bus, vendor, product and
/// version as little-endian `u16`s at offsets 0, 4, 8 and 12, the other bytes zero.
#[must_use]
pub fn device_uuid(bus: u16, vendor: u16, product: u16, version: u16) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (slot, v) in [(0, bus), (4, vendor), (8, product), (12, version)] {
        out[slot..slot + 2].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// The number in a `/dev/input` node name: `event7` is 7. Anything else (`js0`, `mice`,
/// `event`, `event7x`) is not an event node.
#[must_use]
pub fn event_number(file_name: &str) -> Option<u64> {
    let digits = file_name.strip_prefix("event")?;
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joysticks_pass_and_other_input_devices_do_not() {
        let abs = [0u16, 1, 2, 5];
        assert!(is_joystick(&abs, &[0x120, 0x121]), "BTN_TRIGGER block");
        assert!(is_joystick(&abs, &[0x130, 0x131]), "gamepad block");
        assert!(is_joystick(&abs, &[0x2c0]), "trigger-happy buttons only");
        assert!(!is_joystick(&[], &[0x120]), "no axes");
        assert!(!is_joystick(&abs, &[30, 31]), "keyboard keys only");
        assert!(!is_joystick(&abs, &[0x110, 0x111]), "a mouse");
        assert!(
            !is_joystick(&abs, &[0x120, 0x14a]),
            "a touch digitiser is not a joystick even with a stray button"
        );
        assert!(!is_joystick(&abs, &[]));
    }

    #[test]
    fn abs_scales_to_minus_one_one_and_an_empty_range_is_not_a_number() {
        assert_eq!(normalise_abs(0, 0, 255), -1.0);
        assert_eq!(normalise_abs(255, 0, 255), 1.0);
        assert!((normalise_abs(1024, 0, 2048)).abs() < 1e-6);
        assert_eq!(normalise_abs(-32768, -32768, 32767), -1.0);
        assert_eq!(normalise_abs(9999, 0, 255), 1.0, "out of range clamps");
        assert!(normalise_abs(5, 7, 7).is_nan());
        assert!(normalise_abs(5, 9, 7).is_nan());
    }

    fn abs(code: u16, value: i32) -> AbsSample {
        AbsSample {
            code,
            value,
            min: -100,
            max: 100,
        }
    }

    #[test]
    fn raw_state_has_the_declared_shape_whatever_the_values() {
        let declared = [0u16, 1, 5, 0x10, 0x11];
        let keys = [0x120u16, 0x121, 0x2c0];
        let shape = |vals: [i32; 5], down: [bool; 3]| {
            let samples: Vec<AbsSample> =
                declared.iter().zip(vals).map(|(c, v)| abs(*c, v)).collect();
            let k: Vec<(u16, bool)> = keys.iter().copied().zip(down).collect();
            let raw = build_raw(&samples, &k);
            (
                raw.axes.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
                raw.buttons.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
                raw.hats.len(),
            )
        };
        let rest = shape([0, 0, 0, 0, 0], [false; 3]);
        let busy = shape([100, -100, 50, 1, -1], [true; 3]);
        assert_eq!(rest, busy, "shape must not depend on what has moved");
        assert_eq!(rest, (vec![0, 1, 5], vec![0x120, 0x121, 0x2c0], 1));
    }

    #[test]
    fn hat_pairs_fold_into_one_hat_and_keep_their_sign() {
        let raw = build_raw(&[abs(0x10, 1), abs(0x11, -1), abs(0x12, 0)], &[]);
        assert!(raw.axes.is_empty(), "hat axes are not plain axes");
        assert_eq!(raw.hats, vec![(1.0, -1.0), (0.0, 0.0)]);
    }

    #[test]
    fn keyboard_keys_are_not_buttons() {
        let raw = build_raw(&[], &[(30, true), (0x120, true)]);
        assert_eq!(raw.buttons, vec![(0x120, true)]);
        assert!(!is_button_code(0xff));
        assert!(is_button_code(0x100));
    }

    #[test]
    fn uuid_uses_the_sdl_slots() {
        let u = device_uuid(0x0003, 0x1209, 0x4f54, 0x0110);
        assert_eq!(&u[0..2], &[0x03, 0x00]);
        assert_eq!(&u[4..6], &[0x09, 0x12]);
        assert_eq!(&u[8..10], &[0x54, 0x4f]);
        assert_eq!(&u[12..14], &[0x10, 0x01]);
        assert_eq!(&u[14..], &[0, 0]);
    }

    #[test]
    fn only_event_nodes_have_a_number() {
        assert_eq!(event_number("event0"), Some(0));
        assert_eq!(event_number("event17"), Some(17));
        for bad in [
            "js0",
            "mice",
            "event",
            "event7x",
            "Event7",
            "event-1",
            "event1234567890",
        ] {
            assert_eq!(event_number(bad), None, "{bad}");
        }
    }
}
