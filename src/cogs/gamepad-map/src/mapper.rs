//! The mapping itself: calibration, invert, deadzone, response curve, button sources.
//!
//! A profile entry reads an input by platform code (looked up in the frame's `axis_codes`
//! or `button_codes`) or, as the fallback, by position. A `null` value in the frame is
//! neutral for the entries that read it (a stick centres, a trigger and a button release)
//! and for no other entry. An input the frame does not have at all refuses the whole frame.

use std::fmt;

use serde_json::Value;

use crate::profile::{AxisMap, ButtonSource, HatDirection, Input, Profile, When};
use crate::wire::{Frame, Mapped};

/// A frame the active profile cannot be applied to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapError {
    /// The profile reads a position the frame does not have.
    MissingInput {
        kind: &'static str,
        index: usize,
        len: usize,
    },
    /// The profile reads a platform code the frame's code list does not contain.
    MissingCode { kind: &'static str, code: u32 },
    /// The profile reads a platform code but the frame carries no code list for it.
    NoCodes { kind: &'static str, code: u32 },
    /// The mapping produced a value that is not a finite number. Never sent on as `null`.
    NonFinite { output: &'static str },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingInput { kind, index, len } => {
                write!(f, "profile reads {kind} {index} but the frame has {len}")
            }
            Self::MissingCode { kind, code } => {
                write!(
                    f,
                    "profile reads {kind} code {code} but the frame has no such {kind}"
                )
            }
            Self::NoCodes { kind, code } => write!(
                f,
                "profile reads {kind} code {code} but the frame lists no {kind} codes"
            ),
            Self::NonFinite { output } => {
                write!(
                    f,
                    "the mapping produced a value that is not finite for {output}"
                )
            }
        }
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

/// The position of `input` among `len` values, going by `codes` for a code.
fn position(
    kind: &'static str,
    input: Input,
    codes: Option<&[u32]>,
    len: usize,
) -> Result<usize, MapError> {
    match input {
        Input::Index(index) if index < len => Ok(index),
        Input::Index(index) => Err(MapError::MissingInput { kind, index, len }),
        Input::Code(code) => {
            let codes = codes.ok_or(MapError::NoCodes { kind, code })?;
            codes
                .iter()
                .position(|c| *c == code)
                .ok_or(MapError::MissingCode { kind, code })
        }
    }
}

/// An axis value: `Ok(None)` when the frame holds `null` for it.
fn axis(frame: &Frame, input: Input) -> Result<Option<f64>, MapError> {
    let i = position("axis", input, frame.axis_codes.as_deref(), frame.axes.len())?;
    Ok(frame.axes[i])
}

/// A button state: `Ok(None)` when the frame holds `null` for it.
fn button(frame: &Frame, input: Input) -> Result<Option<bool>, MapError> {
    let i = position(
        "button",
        input,
        frame.button_codes.as_deref(),
        frame.buttons.len(),
    )?;
    Ok(frame.buttons[i])
}

/// Whether a source presses its button. An unknown (`null`) source is released: it counts
/// as neutral for this entry only.
fn pressed(frame: &Frame, source: ButtonSource) -> Result<bool, MapError> {
    Ok(match source {
        ButtonSource::Button(input) => button(frame, input)?.unwrap_or(false),
        ButtonSource::AxisThreshold {
            axis: a,
            threshold,
            when,
        } => axis(frame, a)?.is_some_and(|v| match when {
            When::Above => v > threshold,
            When::Below => v < threshold,
        }),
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

fn finite(output: &'static str, v: f64) -> Result<f64, MapError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(MapError::NonFinite { output })
    }
}

/// Apply `profile` (named `name`) to `frame`.
///
/// # Errors
/// [`MapError::MissingInput`], [`MapError::MissingCode`] or [`MapError::NoCodes`] when the
/// profile reads an axis, button or hat the frame lacks, and [`MapError::NonFinite`] when
/// the numbers (an extreme raw value against an extreme calibration) give no finite output.
/// The frame is refused whole; a missing input is never replaced by a made-up value. A
/// `null` value is not missing: it reads as neutral for the entries that use it.
pub fn map_frame(profile: &Profile, name: &str, frame: &Frame) -> Result<Mapped, MapError> {
    let stick = |output: &'static str, m: &Option<AxisMap>| -> Result<f64, MapError> {
        match m {
            None => Ok(0.0),
            Some(m) => {
                axis(frame, m.input)?.map_or(Ok(0.0), |raw| finite(output, m.apply_stick(raw)))
            }
        }
    };
    let trigger = |output: &'static str, m: &Option<AxisMap>| -> Result<f64, MapError> {
        match m {
            None => Ok(0.0),
            Some(m) => {
                axis(frame, m.input)?.map_or(Ok(0.0), |raw| finite(output, m.apply_trigger(raw)))
            }
        }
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
        lx: stick("lx", &a.lx)?,
        ly: stick("ly", &a.ly)?,
        rx: stick("rx", &a.rx)?,
        ry: stick("ry", &a.ry)?,
        lt: trigger("lt", &a.lt)?,
        rt: trigger("rt", &a.rt)?,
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
        health: None,
        axes: axes.into_iter().map(Some).collect(),
        axis_codes: None,
        buttons: buttons.into_iter().map(Some).collect(),
        button_codes: None,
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
                axis: Input::Index(1),
                threshold: 0.5,
                when: When::Above,
            },
        });
        p.buttons.push(ButtonMap {
            target: Button::B,
            source: ButtonSource::AxisThreshold {
                axis: Input::Index(0),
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
                source: ButtonSource::Button(Input::Index(i)),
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

    /// A frame as `gamepad-in` sends it: values with their platform codes.
    fn coded(axes: &[(u32, Option<f64>)], buttons: &[(u32, Option<bool>)]) -> Frame {
        let mut f = frame_of(vec![], vec![], vec![], 1);
        f.axes = axes.iter().map(|(_, v)| *v).collect();
        f.axis_codes = Some(axes.iter().map(|(c, _)| *c).collect());
        f.buttons = buttons.iter().map(|(_, v)| *v).collect();
        f.button_codes = Some(buttons.iter().map(|(c, _)| *c).collect());
        f
    }

    fn code_profile() -> Profile {
        let mut p = Profile::default();
        p.axes.lx = Some(AxisMap::from_code(3));
        p.axes.rt = Some(AxisMap::from_code(5));
        p.buttons.push(ButtonMap {
            target: Button::A,
            source: ButtonSource::Button(Input::Code(289)),
        });
        p.buttons.push(ButtonMap {
            target: Button::B,
            source: ButtonSource::AxisThreshold {
                axis: Input::Code(7),
                threshold: 0.5,
                when: When::Above,
            },
        });
        p
    }

    /// The reason axis positions must not be used: the same controller, before and after a
    /// new axis first reports, lists its axes at different positions. By code the mapping
    /// reads the same control both times.
    #[test]
    fn a_code_reads_the_same_control_when_positions_shift() {
        let p = code_profile();
        let before = coded(
            &[(3, Some(0.5)), (5, Some(1.0)), (7, Some(0.0))],
            &[(288, Some(false)), (289, Some(true))],
        );
        // Axis 1 reported for the first time: every later axis moves one place along.
        let after = coded(
            &[
                (1, Some(-0.9)),
                (3, Some(0.5)),
                (5, Some(1.0)),
                (7, Some(0.0)),
            ],
            &[(288, Some(false)), (289, Some(true))],
        );
        let a = map_frame(&p, "p", &before).unwrap();
        let b = map_frame(&p, "p", &after).unwrap();
        assert_eq!((a.lx, a.rt, a.buttons), (0.5, 1.0, Button::A.bit()));
        assert_eq!((b.lx, b.rt, b.buttons), (a.lx, a.rt, a.buttons));

        // The same profile by index drifts onto a different control.
        let mut idx = Profile::default();
        idx.axes.lx = Some(AxisMap::from_source(1));
        let drift_a = map_frame(&idx, "i", &before).unwrap().lx;
        let drift_b = map_frame(&idx, "i", &after).unwrap().lx;
        assert_ne!(drift_a, drift_b, "index mapping is only a fallback");
    }

    #[test]
    fn a_code_the_frame_lacks_or_a_frame_without_codes_is_refused() {
        let p = code_profile();
        let no_axis_5 = coded(&[(3, Some(0.5)), (7, Some(0.0))], &[(289, Some(true))]);
        assert_eq!(
            map_frame(&p, "p", &no_axis_5),
            Err(MapError::MissingCode {
                kind: "axis",
                code: 5
            })
        );
        let no_button = coded(
            &[(3, Some(0.5)), (5, Some(0.0)), (7, Some(0.0))],
            &[(288, Some(true))],
        );
        assert_eq!(
            map_frame(&p, "p", &no_button),
            Err(MapError::MissingCode {
                kind: "button",
                code: 289
            })
        );
        let plain = frame_of(vec![0.0; 8], vec![true; 300], vec![], 0);
        assert_eq!(
            map_frame(&p, "p", &plain),
            Err(MapError::NoCodes {
                kind: "button",
                code: 289
            }),
            "a code cannot be resolved without the code list, and is not guessed by position"
        );
    }

    /// One NaN axis must silence only the entries that read it.
    #[test]
    fn a_null_value_is_neutral_only_for_the_entries_that_read_it() {
        let mut p = Profile::default();
        p.axes.lx = Some(AxisMap::from_code(0)); // reads the null axis
        p.axes.ly = Some(AxisMap::from_code(1));
        p.axes.rt = Some(AxisMap::from_code(2)); // a trigger reading the null axis
        p.buttons.push(ButtonMap {
            target: Button::A,
            source: ButtonSource::Button(Input::Code(10)), // null button
        });
        p.buttons.push(ButtonMap {
            target: Button::B,
            source: ButtonSource::Button(Input::Code(11)),
        });
        p.buttons.push(ButtonMap {
            target: Button::X,
            source: ButtonSource::AxisThreshold {
                axis: Input::Code(0), // null axis as a switch
                threshold: -0.5,
                when: When::Below,
            },
        });
        let f = coded(
            &[(0, None), (1, Some(0.75)), (2, None)],
            &[(10, None), (11, Some(true))],
        );
        let out = map_frame(&p, "p", &f).unwrap();
        assert_eq!((out.lx, out.rt), (0.0, 0.0), "null reads neutral");
        assert_eq!(out.ly, 0.75, "the other axis is untouched");
        assert_eq!(
            out.buttons,
            Button::B.bit(),
            "only the known button presses"
        );
    }

    #[test]
    fn a_non_finite_result_is_refused_not_sent_as_null() {
        // An extreme calibration against an extreme raw value divides infinity by infinity.
        let mut p = Profile::default();
        p.axes.lx = Some(AxisMap {
            calibration: Calibration {
                min: -1.7e308,
                center: -1.0e308,
                max: 1.0e308,
            },
            ..AxisMap::from_source(0)
        });
        p.validate().unwrap();
        let f = frame_of(vec![1.0e308], vec![], vec![], 3);
        assert_eq!(
            map_frame(&p, "p", &f),
            Err(MapError::NonFinite { output: "lx" })
        );
        // A tame value through the same profile is fine, so the refusal is about the result.
        assert!(map_frame(&p, "p", &frame_of(vec![0.0], vec![], vec![], 3)).is_ok());
    }

    #[test]
    fn provenance_is_passed_through() {
        let mut f = frame_of(vec![0.0; 6], vec![false; 10], vec![[0, 0]], 7);
        f.provenance = serde_json::json!({"kind": "hid", "device": "x"});
        let out = map_frame(&Profile::standard(), "default", &f).unwrap();
        assert_eq!(out.provenance, f.provenance);
    }
}
