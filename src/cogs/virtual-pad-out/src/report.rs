//! The pure conversion from a `gamepad.mapped.v1` frame to an XUSB (Xbox 360) report.
//!
//! No I/O and no platform code, so it is unit-tested on every platform. A malformed frame
//! is refused with a reason; a well-formed frame with out-of-range axis values is clamped,
//! and a NaN axis reads as centred.

use serde_json::Value;
use std::fmt;

/// The schema id a frame may carry in its optional `schema` field.
pub const SCHEMA: &str = "gamepad.mapped.v1";

/// XInput button bits the Xbox 360 report defines. Bit 0x0800 is undefined in XInput and
/// is never sent.
pub const BUTTON_MASK: u16 = 0xF7FF;

/// One mapped frame, as `gamepad-map` publishes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mapped {
    pub lx: f64,
    pub ly: f64,
    pub rx: f64,
    pub ry: f64,
    pub lt: f64,
    pub rt: f64,
    pub buttons: u16,
    pub profile: Option<String>,
    pub t_ns: Option<u64>,
}

/// Why a frame was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    NotAnObject,
    WrongSchema(String),
    Missing(&'static str),
    NotANumber(&'static str),
    BadButtons(String),
    BadField(&'static str),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => write!(f, "frame is not a JSON object"),
            Self::WrongSchema(s) => write!(f, "schema {s:?} is not {SCHEMA}"),
            Self::Missing(k) => write!(f, "field {k} is missing"),
            Self::NotANumber(k) => write!(f, "field {k} is not a number"),
            Self::BadButtons(why) => write!(f, "buttons: {why}"),
            Self::BadField(k) => write!(f, "field {k} has the wrong type"),
        }
    }
}

impl std::error::Error for FrameError {}

/// An XUSB report: what the virtual Xbox 360 pad is told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XusbReport {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl XusbReport {
    /// Sticks centred, triggers released, no button held.
    pub const NEUTRAL: Self = Self {
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        thumb_lx: 0,
        thumb_ly: 0,
        thumb_rx: 0,
        thumb_ry: 0,
    };

    pub fn to_json(self) -> Value {
        serde_json::json!({
            "buttons": self.buttons,
            "lt": self.left_trigger,
            "rt": self.right_trigger,
            "lx": self.thumb_lx,
            "ly": self.thumb_ly,
            "rx": self.thumb_rx,
            "ry": self.thumb_ry,
        })
    }
}

fn number(v: &Value, key: &'static str) -> Result<f64, FrameError> {
    match v.get(key) {
        None => Err(FrameError::Missing(key)),
        Some(n) => n.as_f64().ok_or(FrameError::NotANumber(key)),
    }
}

fn buttons(v: &Value) -> Result<u16, FrameError> {
    let n = v.get("buttons").ok_or(FrameError::Missing("buttons"))?;
    let raw = n
        .as_u64()
        .ok_or_else(|| FrameError::BadButtons(format!("{n} is not an unsigned integer")))?;
    u16::try_from(raw).map_err(|_| FrameError::BadButtons(format!("{raw} does not fit 16 bits")))
}

impl Mapped {
    /// Parse one frame. A missing or mistyped required field refuses the frame; it never
    /// yields a default pad state.
    pub fn from_json(v: &Value) -> Result<Self, FrameError> {
        if !v.is_object() {
            return Err(FrameError::NotAnObject);
        }
        match v.get("schema") {
            None => {}
            Some(Value::String(s)) if s == SCHEMA => {}
            Some(Value::String(s)) => return Err(FrameError::WrongSchema(s.clone())),
            Some(other) => return Err(FrameError::WrongSchema(other.to_string())),
        }
        let profile = match v.get("profile") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err(FrameError::BadField("profile")),
        };
        let t_ns = match v.get("t_ns") {
            None | Some(Value::Null) => None,
            Some(n) => Some(n.as_u64().ok_or(FrameError::BadField("t_ns"))?),
        };
        Ok(Self {
            lx: number(v, "lx")?,
            ly: number(v, "ly")?,
            rx: number(v, "rx")?,
            ry: number(v, "ry")?,
            lt: number(v, "lt")?,
            rt: number(v, "rt")?,
            buttons: buttons(v)?,
            profile,
            t_ns,
        })
    }

    pub fn to_report(&self) -> XusbReport {
        XusbReport {
            buttons: self.buttons & BUTTON_MASK,
            left_trigger: trigger(self.lt),
            right_trigger: trigger(self.rt),
            thumb_lx: stick(self.lx),
            thumb_ly: stick(self.ly),
            thumb_rx: stick(self.rx),
            thumb_ry: stick(self.ry),
        }
    }
}

/// -1..1 to i16, symmetric (-32767..=32767) so a centred input is exactly 0. NaN is 0;
/// values outside the range clamp.
pub fn stick(v: f64) -> i16 {
    if v.is_nan() {
        return 0;
    }
    // The clamp bounds the product to +-32767, which fits i16.
    (v.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16
}

/// 0..1 to u8. NaN is 0 (released); values outside the range clamp.
pub fn trigger(v: f64) -> u8 {
    if v.is_nan() {
        return 0;
    }
    // The clamp bounds the product to 0..=255, which fits u8.
    (v.clamp(0.0, 1.0) * f64::from(u8::MAX)).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame() -> Value {
        json!({"lx":0.0,"ly":0.0,"rx":0.0,"ry":0.0,"lt":0.0,"rt":0.0,"buttons":0,
               "profile":"p","t_ns":5,"provenance":{"from":"x"}})
    }

    #[test]
    fn centred_frame_is_the_neutral_report() {
        let m = Mapped::from_json(&frame()).unwrap();
        assert_eq!(m.to_report(), XusbReport::NEUTRAL);
        assert_eq!(m.profile.as_deref(), Some("p"));
        assert_eq!(m.t_ns, Some(5));
    }

    #[test]
    fn stick_scales_symmetrically_and_clamps() {
        assert_eq!(stick(0.0), 0);
        assert_eq!(stick(1.0), 32767);
        assert_eq!(stick(-1.0), -32767);
        assert_eq!(stick(0.5), 16384);
        assert_eq!(stick(7.5), 32767);
        assert_eq!(stick(-7.5), -32767);
        assert_eq!(stick(f64::INFINITY), 32767);
        assert_eq!(stick(f64::NEG_INFINITY), -32767);
    }

    #[test]
    fn nan_reads_as_centred_and_released() {
        assert_eq!(stick(f64::NAN), 0);
        assert_eq!(trigger(f64::NAN), 0);
        let mut m = Mapped::from_json(&frame()).unwrap();
        m.lx = f64::NAN;
        m.rt = f64::NAN;
        assert_eq!(m.to_report(), XusbReport::NEUTRAL);
    }

    #[test]
    fn trigger_scales_and_clamps() {
        assert_eq!(trigger(0.0), 0);
        assert_eq!(trigger(1.0), 255);
        assert_eq!(trigger(0.5), 128);
        assert_eq!(trigger(-0.3), 0);
        assert_eq!(trigger(9.0), 255);
        assert_eq!(trigger(f64::INFINITY), 255);
        assert_eq!(trigger(f64::NEG_INFINITY), 0);
    }

    #[test]
    fn buttons_keep_defined_xinput_bits_and_drop_the_undefined_one() {
        let mut f = frame();
        f["buttons"] = json!(0xFFFF);
        let r = Mapped::from_json(&f).unwrap().to_report();
        assert_eq!(r.buttons, 0xF7FF);
        f["buttons"] = json!(0x1001);
        assert_eq!(Mapped::from_json(&f).unwrap().to_report().buttons, 0x1001);
    }

    #[test]
    fn axes_map_to_their_own_fields() {
        let m = Mapped::from_json(
            &json!({"lx":1.0,"ly":-1.0,"rx":0.5,"ry":-0.5,"lt":1.0,"rt":0.0,"buttons":0x0100}),
        )
        .unwrap();
        let r = m.to_report();
        assert_eq!(
            (r.thumb_lx, r.thumb_ly, r.thumb_rx, r.thumb_ry),
            (32767, -32767, 16384, -16384)
        );
        assert_eq!(
            (r.left_trigger, r.right_trigger, r.buttons),
            (255, 0, 0x0100)
        );
    }

    #[test]
    fn missing_required_field_is_refused_by_name() {
        for key in ["lx", "ly", "rx", "ry", "lt", "rt", "buttons"] {
            let mut f = frame();
            f.as_object_mut().unwrap().remove(key);
            let e = Mapped::from_json(&f).unwrap_err();
            assert_eq!(
                e,
                FrameError::Missing(match key {
                    "lx" => "lx",
                    "ly" => "ly",
                    "rx" => "rx",
                    "ry" => "ry",
                    "lt" => "lt",
                    "rt" => "rt",
                    _ => "buttons",
                })
            );
        }
    }

    #[test]
    fn non_numeric_axis_is_refused() {
        let mut f = frame();
        f["ly"] = json!("up");
        assert_eq!(
            Mapped::from_json(&f).unwrap_err(),
            FrameError::NotANumber("ly")
        );
        f["ly"] = Value::Null;
        assert_eq!(
            Mapped::from_json(&f).unwrap_err(),
            FrameError::NotANumber("ly")
        );
    }

    #[test]
    fn bad_buttons_are_refused_not_truncated() {
        for bad in [json!(65536), json!(-1), json!(1.5), json!("1"), json!(true)] {
            let mut f = frame();
            f["buttons"] = bad;
            assert!(matches!(
                Mapped::from_json(&f),
                Err(FrameError::BadButtons(_))
            ));
        }
    }

    #[test]
    fn non_object_and_wrong_schema_are_refused() {
        assert_eq!(
            Mapped::from_json(&json!([1, 2])).unwrap_err(),
            FrameError::NotAnObject
        );
        assert_eq!(
            Mapped::from_json(&json!(null)).unwrap_err(),
            FrameError::NotAnObject
        );
        let mut f = frame();
        f["schema"] = json!("gamepad.frame.v1");
        assert!(matches!(
            Mapped::from_json(&f),
            Err(FrameError::WrongSchema(_))
        ));
        f["schema"] = json!(SCHEMA);
        assert!(Mapped::from_json(&f).is_ok());
    }

    #[test]
    fn mistyped_optional_fields_are_refused() {
        let mut f = frame();
        f["profile"] = json!(3);
        assert_eq!(
            Mapped::from_json(&f).unwrap_err(),
            FrameError::BadField("profile")
        );
        let mut f = frame();
        f["t_ns"] = json!(-4);
        assert_eq!(
            Mapped::from_json(&f).unwrap_err(),
            FrameError::BadField("t_ns")
        );
    }

    #[test]
    fn optional_fields_may_be_absent() {
        let m = Mapped::from_json(&json!({"lx":0,"ly":0,"rx":0,"ry":0,"lt":0,"rt":0,"buttons":0}))
            .unwrap();
        assert_eq!((m.profile, m.t_ns), (None, None));
    }
}
