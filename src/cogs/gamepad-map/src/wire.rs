//! The JSON shapes on the wire: `gamepad.frame.v1`, `gamepad.profile.v1`, `gamepad.mapped.v1`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::profile::{self, Profile};

/// Schema id of an input frame.
pub const FRAME_SCHEMA: &str = "gamepad.frame.v1";
/// Schema id of a mapped frame.
pub const MAPPED_SCHEMA: &str = "gamepad.mapped.v1";

const MAX_AXES: usize = 64;
const MAX_BUTTONS: usize = 256;
const MAX_HATS: usize = 8;

/// One input frame. Fields the mapper does not use (such as `device`) are ignored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Frame {
    /// Optional; when present it must be [`FRAME_SCHEMA`].
    #[serde(default)]
    pub schema: Option<String>,
    /// Axis values in -1..1.
    pub axes: Vec<f64>,
    #[serde(default)]
    pub buttons: Vec<bool>,
    /// Hats as `[x, y]`, each -1, 0 or 1; x is positive to the right and y positive up.
    #[serde(default)]
    pub hats: Vec<[i8; 2]>,
    pub t_ns: u64,
    /// Passed through to the mapped frame untouched; `null` when absent.
    #[serde(default)]
    pub provenance: Value,
}

impl Frame {
    /// Parse and check a frame.
    ///
    /// # Errors
    /// A message naming what is wrong: shape, schema, non-finite axis, hat out of range or
    /// too many inputs.
    pub fn from_value(v: Value) -> Result<Self, String> {
        let f: Self = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if let Some(s) = &f.schema {
            if s != FRAME_SCHEMA {
                return Err(format!("schema must be {FRAME_SCHEMA}, got {s:?}"));
            }
        }
        if f.axes.len() > MAX_AXES || f.buttons.len() > MAX_BUTTONS || f.hats.len() > MAX_HATS {
            return Err("too many axes, buttons or hats".to_string());
        }
        if f.axes.iter().any(|a| !a.is_finite()) {
            return Err("an axis value is not finite".to_string());
        }
        if f.hats.iter().flatten().any(|h| !(-1..=1).contains(h)) {
            return Err("a hat component is outside -1..1".to_string());
        }
        Ok(f)
    }
}

/// An XInput-shaped output frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mapped {
    pub schema: &'static str,
    pub lx: f64,
    pub ly: f64,
    pub rx: f64,
    pub ry: f64,
    pub lt: f64,
    pub rt: f64,
    /// XInput `wButtons` bitmask.
    pub buttons: u16,
    pub profile: String,
    pub t_ns: u64,
    pub provenance: Value,
}

impl Mapped {
    /// The frame as one JSON line without the trailing newline.
    #[must_use]
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("a mapped frame is plain data and serialises")
    }
}

/// What a profile message asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    /// Activate a stored profile.
    Select,
    /// Validate, store and activate the profile in the message.
    Replace,
}

/// A `gamepad.profile.v1` message.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileMsg {
    pub schema: String,
    pub op: Op,
    pub name: String,
    /// Required for `replace`, refused for `select`.
    #[serde(default)]
    pub profile: Option<Value>,
    /// Store a replaced profile (default true).
    #[serde(default)]
    pub persist: Option<bool>,
}

impl ProfileMsg {
    /// Parse and check a profile message.
    ///
    /// # Errors
    /// A message naming what is wrong.
    pub fn from_value(v: Value) -> Result<Self, String> {
        let m: Self = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if m.schema != profile::SCHEMA {
            return Err(format!(
                "schema must be {}, got {:?}",
                profile::SCHEMA,
                m.schema
            ));
        }
        match (m.op, &m.profile) {
            (Op::Replace, None) => Err("replace needs a profile".to_string()),
            (Op::Select, Some(_)) => Err("select takes no profile".to_string()),
            _ => Ok(m),
        }
    }

    /// The profile body of a `replace`, validated.
    ///
    /// # Errors
    /// The profile parse and validation errors.
    pub fn parsed_profile(&self) -> Result<Option<Profile>, profile::ProfileError> {
        self.profile.clone().map(Profile::from_json).transpose()
    }
}

/// What an input line is.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Frame(Frame),
    Profile(ProfileMsg),
}

/// Sort a JSON value into a frame or a profile message.
///
/// A value with no `schema` is taken as a frame when it has `axes`.
///
/// # Errors
/// A message when the value is neither, or is one with a bad body.
pub fn classify(v: Value) -> Result<Message, String> {
    let schema = v.get("schema").and_then(Value::as_str).map(str::to_string);
    match schema.as_deref() {
        Some(FRAME_SCHEMA) => Frame::from_value(v).map(Message::Frame),
        Some(profile::SCHEMA) => ProfileMsg::from_value(v).map(Message::Profile),
        Some(other) => Err(format!("unknown schema {other:?}")),
        None if v.get("axes").is_some() => Frame::from_value(v).map(Message::Frame),
        None => Err("neither a frame nor a profile message".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frame_parses_with_and_without_schema_and_ignores_device() {
        let a = classify(json!({"axes": [0.5], "t_ns": 1})).unwrap();
        let b = classify(json!({"schema": FRAME_SCHEMA, "device": {"id": 1, "name": "x", "uuid": "u"}, "axes": [0.5], "buttons": [true], "hats": [[1, 0]], "t_ns": 1, "provenance": {"k": 1}})).unwrap();
        assert!(matches!(a, Message::Frame(_)));
        let Message::Frame(f) = b else {
            panic!("not a frame")
        };
        assert_eq!(f.hats, vec![[1, 0]]);
        assert_eq!(f.provenance, json!({"k": 1}));
    }

    #[test]
    fn bad_frames_are_refused_with_a_reason() {
        for v in [
            json!({"axes": [0.5]}),
            json!({"axes": "x", "t_ns": 1}),
            json!({"axes": [0.5], "t_ns": -1}),
            json!({"schema": "other.v1", "axes": [], "t_ns": 1}),
            json!({"axes": [0.0], "hats": [[2, 0]], "t_ns": 1}),
            json!({"axes": vec![0.0; 65], "t_ns": 1}),
            json!({"hello": 1}),
            json!(5),
            json!([]),
        ] {
            assert!(classify(v.clone()).is_err(), "{v}");
        }
    }

    #[test]
    fn profile_messages_are_checked() {
        let sel = json!({"schema": profile::SCHEMA, "op": "select", "name": "x"});
        assert!(matches!(classify(sel).unwrap(), Message::Profile(_)));
        for v in [
            json!({"schema": profile::SCHEMA, "op": "replace", "name": "x"}),
            json!({"schema": profile::SCHEMA, "op": "select", "name": "x", "profile": {}}),
            json!({"schema": profile::SCHEMA, "op": "delete", "name": "x"}),
            json!({"schema": profile::SCHEMA, "op": "select", "name": "x", "extra": 1}),
            json!({"schema": profile::SCHEMA, "op": "select"}),
        ] {
            assert!(classify(v.clone()).is_err(), "{v}");
        }
    }

    #[test]
    fn mapped_line_carries_the_contract_fields() {
        let m = Mapped {
            schema: MAPPED_SCHEMA,
            lx: 0.5,
            ly: 0.0,
            rx: 0.0,
            ry: 0.0,
            lt: 0.0,
            rt: 1.0,
            buttons: 0x1000,
            profile: "p".into(),
            t_ns: 9,
            provenance: json!({"k": 1}),
        };
        let v: Value = serde_json::from_str(&m.to_line()).unwrap();
        assert_eq!(v["schema"], MAPPED_SCHEMA);
        assert_eq!(v["buttons"], 4096);
        assert_eq!(v["profile"], "p");
        assert_eq!(v["t_ns"], 9);
        assert_eq!(v["provenance"], json!({"k": 1}));
    }
}
