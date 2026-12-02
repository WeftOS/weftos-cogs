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

/// `null` and an absent key both read as the type's default (an empty list).
fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// The `health` a frame must carry to be mapped. A frame with no `health` (hand-written or
/// from an older sender) counts as ok.
pub const HEALTH_OK: &str = "ok";

/// One input frame. Fields the mapper does not use (such as `device`) are ignored.
///
/// A frame from `gamepad-in` can hold `null` for an axis that is not a number, and `null`
/// for every value when it reports no device. Both parse; the mapper decides what a null
/// means for each profile entry that reads it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Frame {
    /// Optional; when present it must be [`FRAME_SCHEMA`].
    #[serde(default)]
    pub schema: Option<String>,
    /// `gamepad-in`'s health: `ok`, `no_device`, `no_source` or `ambiguous`. Only `ok` (or
    /// absent) frames are mapped.
    #[serde(default)]
    pub health: Option<String>,
    /// Axis values in -1..1; `None` is an axis the device reported as not a number.
    #[serde(default, deserialize_with = "null_as_default")]
    pub axes: Vec<Option<f64>>,
    /// The platform code of each entry of `axes`, same length and order, when the sender
    /// says. A profile entry that names a code reads the entry carrying it.
    #[serde(default)]
    pub axis_codes: Option<Vec<u32>>,
    /// Button states; `None` is a button whose state is unknown.
    #[serde(default, deserialize_with = "null_as_default")]
    pub buttons: Vec<Option<bool>>,
    /// The platform code of each entry of `buttons`, as `axis_codes`.
    #[serde(default)]
    pub button_codes: Option<Vec<u32>>,
    /// Hats as `[x, y]`, each -1, 0 or 1; x is positive to the right and y positive up.
    #[serde(default, deserialize_with = "null_as_default")]
    pub hats: Vec<[i8; 2]>,
    pub t_ns: u64,
    /// Passed through to the mapped frame untouched; `null` when absent.
    #[serde(default)]
    pub provenance: Value,
}

fn has_duplicates(codes: &[u32]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    !codes.iter().all(|c| seen.insert(*c))
}

impl Frame {
    /// Parse and check a frame.
    ///
    /// # Errors
    /// A message naming what is wrong: shape, schema, non-finite axis, hat out of range,
    /// too many inputs, or a code list that does not match its values.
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
        if f.axes.iter().flatten().any(|a| !a.is_finite()) {
            return Err("an axis value is not finite".to_string());
        }
        if f.hats.iter().flatten().any(|h| !(-1..=1).contains(h)) {
            return Err("a hat component is outside -1..1".to_string());
        }
        for (what, codes, len) in [
            ("axis_codes", &f.axis_codes, f.axes.len()),
            ("button_codes", &f.button_codes, f.buttons.len()),
        ] {
            if let Some(c) = codes {
                if c.len() != len {
                    return Err(format!(
                        "{what} has {} entries but the frame has {len} values",
                        c.len()
                    ));
                }
                if has_duplicates(c) {
                    return Err(format!("{what} lists a code twice"));
                }
            }
        }
        Ok(f)
    }

    /// Whether this frame carries a reading. A frame whose `health` is anything but `ok`
    /// says the sender had no device or no input layer; its values are null and are never
    /// mapped.
    ///
    /// # Errors
    /// The `health` text that disqualified the frame.
    pub fn reading(&self) -> Result<(), &str> {
        match self.health.as_deref() {
            None | Some(HEALTH_OK) => Ok(()),
            Some(other) => Err(other),
        }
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
    /// A well-formed message of some other schema (`t8l.state.v1` and the like, which share
    /// a pipe with the frames when `cog-t8l-link --channels` feeds this cog). Not an error
    /// and not ours: skipped and counted apart from malformed lines. Holds the schema id.
    Foreign(String),
}

/// A frame the way the radio cog and the bus carry it: `{"topic": ..., "schema":
/// "gamepad.frame.v1", "source": ..., "body": {<frame>}}`. Returns the body; any other value
/// is returned as it came.
fn unwrap_frame_envelope(v: Value) -> Result<Value, String> {
    if v.get("schema").and_then(Value::as_str) != Some(FRAME_SCHEMA) || v.get("body").is_none() {
        return Ok(v);
    }
    match v {
        Value::Object(mut m) => match m.remove("body") {
            Some(b @ Value::Object(_)) => Ok(b),
            _ => Err("a frame envelope's body is not an object".to_string()),
        },
        other => Ok(other),
    }
}

/// Sort a JSON value into a frame, a profile message, or another schema's message.
///
/// A value with no `schema` is taken as a frame when it has `axes`. A frame inside an
/// envelope (`body`) is unwrapped. A value with a string `schema` that is neither the frame
/// nor the profile schema is [`Message::Foreign`].
///
/// # Errors
/// A message when the value is none of these, or is a frame or profile with a bad body.
pub fn classify(v: Value) -> Result<Message, String> {
    let v = unwrap_frame_envelope(v)?;
    match v.get("schema") {
        Some(Value::String(s)) if s == FRAME_SCHEMA => Frame::from_value(v).map(Message::Frame),
        Some(Value::String(s)) if s == profile::SCHEMA => {
            ProfileMsg::from_value(v).map(Message::Profile)
        }
        Some(Value::String(other)) if v.is_object() => Ok(Message::Foreign(other.clone())),
        Some(other) => Err(format!("schema is not a string: {other}")),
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
        assert_eq!(f.axes, vec![Some(0.5)]);
        assert_eq!(f.buttons, vec![Some(true)]);
        assert_eq!(f.hats, vec![[1, 0]]);
        assert_eq!(f.provenance, json!({"k": 1}));
    }

    #[test]
    fn bad_frames_are_refused_with_a_reason() {
        for v in [
            json!({"axes": [0.5]}),
            json!({"axes": "x", "t_ns": 1}),
            json!({"axes": [0.5], "t_ns": -1}),
            json!({"schema": 5, "axes": [], "t_ns": 1}),
            json!({"schema": FRAME_SCHEMA, "body": 5, "t_ns": 1}),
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
    fn null_axes_and_buttons_parse_and_a_no_device_frame_parses_with_its_health() {
        let f = Frame::from_value(json!({
            "schema": FRAME_SCHEMA, "health": "ok", "axes": [0.5, null], "axis_codes": [0, 1],
            "buttons": [true, null], "button_codes": [288, 289], "hats": [], "t_ns": 1
        }))
        .unwrap();
        assert_eq!(f.axes, vec![Some(0.5), None]);
        assert_eq!(f.buttons, vec![Some(true), None]);
        assert!(f.reading().is_ok());

        // What gamepad-in sends with nothing plugged in: every value null.
        let none = Frame::from_value(json!({
            "schema": FRAME_SCHEMA, "health": "no_device", "device": null, "axes": null,
            "axis_codes": null, "buttons": null, "button_codes": null, "hats": null,
            "t_ns": 2, "hint": "plug one in"
        }))
        .unwrap();
        assert!(none.axes.is_empty() && none.buttons.is_empty() && none.hats.is_empty());
        assert_eq!(none.reading(), Err("no_device"));
        assert!(Frame::from_value(json!({"axes": [], "t_ns": 1}))
            .unwrap()
            .reading()
            .is_ok());
    }

    #[test]
    fn code_lists_must_match_their_values() {
        for v in [
            json!({"axes": [0.1, 0.2], "axis_codes": [0], "t_ns": 1}),
            json!({"axes": [0.1, 0.2], "axis_codes": [4, 4], "t_ns": 1}),
            json!({"axes": [], "buttons": [true], "button_codes": [], "t_ns": 1}),
            json!({"axes": [], "buttons": [true, true], "button_codes": [7, 7], "t_ns": 1}),
        ] {
            assert!(Frame::from_value(v.clone()).is_err(), "{v}");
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
