//! The mapping itself: calibration, invert, deadzone, response curve, button sources.

use std::fmt;

use serde_json::Value;

use crate::profile::{AxisMap, ButtonSource, HatDirection, Profile, When};
use crate::wire::{Frame, Mapped};

/// A frame the active profile cannot be applied to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapError {
    /// The profile reads an input the frame does not have.
    MissingInput {
        kind: &'static str,
        index: usize,
        len: usize,
    },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::MissingInput { kind, index, len } = self;
        write!(f, "profile reads {kind} {index} but the frame has {len}")
    }
}

impl std::error::Error for MapError {}

/// Never negative zero, so output lines stay tidy.
fn tidy(v: f64) -> f64 {
    v + 0.0
}

impl AxisMap {
    /// Raw value to -1..1 with the calibrated centre at 0.
    fn calibrated(&self, raw: f64) -> f64 {
        let c = self.calibration;
        let v = if raw >= c.center {
            (raw - c.center) / (c.max - c.center)
        } else {
            (raw - c.center) / (c.center - c.min)
        };
        v.clamp(-1.0, 1.0)
    }

    /// Stick output in -1..1: calibrate, invert, deadzone, curve.
    #[must_use]
    pub fn apply_stick(&self, raw: f64) -> f64 {
        let v = self.calibrated(raw);
        let v = if self.invert { -v } else { v };
        let m = v.abs();
        if m <= self.deadzone {
            return 0.0;
        }
        let shaped = ((m - self.deadzone) / (1.0 - self.deadzone)).powf(self.curve);
        tidy((shaped * v.signum()).clamp(-1.0, 1.0))
    }

    /// Trigger output in 0..1: calibrate, invert, rescale -1..1 to 0..1, deadzone, curve.
    #[must_use]
    pub fn apply_trigger(&self, raw: f64) -> f64 {
        let v = self.calibrated(raw);
        let v = if self.invert { -v } else { v };
        let t = (v + 1.0) / 2.0;
        if t <= self.deadzone {
            return 0.0;
        }
        tidy((((t - self.deadzone) / (1.0 - self.deadzone)).powf(self.curve)).clamp(0.0, 1.0))
    }
}

fn axis(frame: &Frame, index: usize) -> Result<f64, MapError> {
    frame
        .axes
        .get(index)
        .copied()
        .ok_or(MapError::MissingInput {
            kind: "axis",
            index,
            len: frame.axes.len(),
        })
}

fn pressed(frame: &Frame, source: ButtonSource) -> Result<bool, MapError> {
    Ok(match source {
        ButtonSource::Button(i) => *frame.buttons.get(i).ok_or(MapError::MissingInput {
            kind: "button",
            index: i,
            len: frame.buttons.len(),
        })?,
        ButtonSource::AxisThreshold {
            axis: a,
            threshold,
            when,
        } => {
            let v = axis(frame, a)?;
            match when {
                When::Above => v > threshold,
                When::Below => v < threshold,
            }
        }
        ButtonSource::Hat { hat, direction } => {
            let [x, y] = *frame.hats.get(hat).ok_or(MapError::MissingInput {
                kind: "hat",
                index: hat,
                len: frame.hats.len(),
            })?;
            match direction {
                HatDirection::Up => y > 0,
                HatDirection::Down => y < 0,
                HatDirection::Left => x < 0,
                HatDirection::Right => x > 0,
            }
        }
    })
}

/// Apply `profile` (named `name`) to `frame`.
///
/// # Errors
/// [`MapError::MissingInput`] when the profile reads an axis, button or hat the frame lacks.
/// The frame is refused whole; a missing input is never replaced by a made-up value.
pub fn map_frame(profile: &Profile, name: &str, frame: &Frame) -> Result<Mapped, MapError> {
    let stick = |m: &Option<AxisMap>| -> Result<f64, MapError> {
        m.as_ref()
            .map_or(Ok(0.0), |m| axis(frame, m.source).map(|r| m.apply_stick(r)))
    };
    let trigger = |m: &Option<AxisMap>| -> Result<f64, MapError> {
        m.as_ref().map_or(Ok(0.0), |m| {
            axis(frame, m.source).map(|r| m.apply_trigger(r))
        })
    };
    let a = &profile.axes;
    let mut buttons = 0u16;
    for b in &profile.buttons {
        if pressed(frame, b.source)? {
            buttons |= b.target.bit();
        }
    }
    Ok(Mapped {
        schema: crate::wire::MAPPED_SCHEMA,
        lx: stick(&a.lx)?,
        ly: stick(&a.ly)?,
        rx: stick(&a.rx)?,
        ry: stick(&a.ry)?,
        lt: trigger(&a.lt)?,
        rt: trigger(&a.rt)?,
        buttons,
        profile: name.to_string(),
        t_ns: frame.t_ns,
        provenance: frame.provenance.clone(),
    })
}

/// A frame with the given inputs and no provenance; for tests and the simulator.
#[must_use]
pub fn frame_of(axes: Vec<f64>, buttons: Vec<bool>, hats: Vec<[i8; 2]>, t_ns: u64) -> Frame {
    Frame {
        schema: None,
        axes,
        buttons,
        hats,
        t_ns,
        provenance: Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Button, ButtonMap, Calibration};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn identity_map_is_linear() {
        let m = AxisMap::from_source(0);
        for v in [-1.0, -0.5, 0.0, 0.25, 1.0] {
            close(m.apply_stick(v), v);
        }
        close(m.apply_trigger(-1.0), 0.0);
        close(m.apply_trigger(0.0), 0.5);
        close(m.apply_trigger(1.0), 1.0);
    }

    #[test]
    fn deadzone_zeroes_inside_and_rescales_outside() {
        let m = AxisMap {
            deadzone: 0.2,
            ..AxisMap::from_source(0)
        };
        close(m.apply_stick(0.2), 0.0);
        close(m.apply_stick(-0.1), 0.0);
        close(m.apply_stick(1.0), 1.0);
        close(m.apply_stick(-1.0), -1.0);
        close(m.apply_stick(0.6), 0.5);
    }

    #[test]
    fn curve_shapes_magnitude_and_keeps_sign() {
        let m = AxisMap {
            curve: 2.0,
            ..AxisMap::from_source(0)
        };
        close(m.apply_stick(0.5), 0.25);
        close(m.apply_stick(-0.5), -0.25);
        close(m.apply_stick(1.0), 1.0);
    }

    #[test]
    fn calibration_maps_measured_extremes_to_full_travel() {
        let m = AxisMap {
            calibration: Calibration {
                min: -0.8,
                center: 0.1,
                max: 0.6,
            },
            ..AxisMap::from_source(0)
        };
        close(m.apply_stick(-0.8), -1.0);
        close(m.apply_stick(0.1), 0.0);
        close(m.apply_stick(0.6), 1.0);
        close(m.apply_stick(0.35), 0.5);
        close(m.apply_stick(-0.35), -0.5);
        // beyond the measured range clamps
        close(m.apply_stick(5.0), 1.0);
        close(m.apply_stick(-5.0), -1.0);
    }

    #[test]
    fn invert_flips_before_deadzone_and_triggers() {
        let m = AxisMap {
            invert: true,
            ..AxisMap::from_source(0)
        };
        close(m.apply_stick(0.5), -0.5);
        close(m.apply_trigger(1.0), 0.0);
        assert!(!m.apply_stick(0.0).is_sign_negative(), "no negative zero");
    }

    #[test]
    fn unmapped_axes_output_zero_and_standard_profile_maps_a_frame() {
        let f = frame_of(
            vec![0.5, -0.5, 0.0, 1.0, -1.0, 1.0],
            vec![
                true, false, false, true, false, false, false, false, false, false,
            ],
            vec![[0, 1]],
            42,
        );
        let out = map_frame(&Profile::standard(), "default", &f).unwrap();
        close(out.lx, 0.5);
        close(out.ly, -0.5);
        close(out.ry, 1.0);
        close(out.lt, 0.0);
        close(out.rt, 1.0);
        assert_eq!(
            out.buttons,
            Button::A.bit() | Button::Y.bit() | Button::DpadUp.bit()
        );
        assert_eq!((out.t_ns, out.profile.as_str()), (42, "default"));

        let empty = map_frame(&Profile::default(), "none", &f).unwrap();
        assert_eq!((empty.lx, empty.lt, empty.buttons), (0.0, 0.0, 0));
    }

    #[test]
    fn axis_threshold_presses_a_button_for_a_radio_switch() {
        let mut p = Profile::default();
        p.buttons.push(ButtonMap {
            target: Button::A,
            source: ButtonSource::AxisThreshold {
                axis: 1,
                threshold: 0.5,
                when: When::Above,
            },
        });
        p.buttons.push(ButtonMap {
            target: Button::B,
            source: ButtonSource::AxisThreshold {
                axis: 0,
                threshold: -0.9,
                when: When::Below,
            },
        });
        let f = |a0, a1| frame_of(vec![a0, a1], vec![], vec![], 0);
        assert_eq!(
            map_frame(&p, "p", &f(0.0, 1.0)).unwrap().buttons,
            Button::A.bit()
        );
        assert_eq!(
            map_frame(&p, "p", &f(0.0, 0.5)).unwrap().buttons,
            0,
            "equal is not above"
        );
        assert_eq!(
            map_frame(&p, "p", &f(-1.0, -1.0)).unwrap().buttons,
            Button::B.bit()
        );
    }

    #[test]
    fn two_sources_for_one_target_are_ored() {
        let mut p = Profile::default();
        for i in [0, 1] {
            p.buttons.push(ButtonMap {
                target: Button::X,
                source: ButtonSource::Button(i),
            });
        }
        let out = map_frame(&p, "p", &frame_of(vec![], vec![false, true], vec![], 0)).unwrap();
        assert_eq!(out.buttons, 0x4000);
    }

    #[test]
    fn a_frame_missing_a_mapped_input_is_refused() {
        let short = frame_of(vec![0.0; 4], vec![true; 10], vec![[0, 0]], 0);
        assert_eq!(
            map_frame(&Profile::standard(), "default", &short),
            Err(MapError::MissingInput {
                kind: "axis",
                index: 4,
                len: 4
            })
        );
        let no_buttons = frame_of(vec![0.0; 6], vec![true; 2], vec![[0, 0]], 0);
        assert!(matches!(
            map_frame(&Profile::standard(), "default", &no_buttons),
            Err(MapError::MissingInput { kind: "button", .. })
        ));
        let no_hat = frame_of(vec![0.0; 6], vec![true; 10], vec![], 0);
        assert!(matches!(
            map_frame(&Profile::standard(), "default", &no_hat),
            Err(MapError::MissingInput { kind: "hat", .. })
        ));
    }

    #[test]
    fn provenance_is_passed_through() {
        let mut f = frame_of(vec![0.0; 6], vec![false; 10], vec![[0, 0]], 7);
        f.provenance = serde_json::json!({"kind": "hid", "device": "x"});
        let out = map_frame(&Profile::standard(), "default", &f).unwrap();
        assert_eq!(out.provenance, f.provenance);
    }
}
