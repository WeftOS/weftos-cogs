//! JSON-lines handling: the `radio.t8l.cmd` / `t8l.cmd.v1` input and the `t8l.state.v1` and
//! `t8l.event.v1` envelopes. Pure; the same lines travel over stdin/stdout and the cogbus.

use serde_json::{json, Map, Value};

use crate::codec::{ChannelMap, Command, DeviceInfo, EncodeError};

pub const TOPIC_STATE: &str = "radio.t8l.state";
pub const SCHEMA_STATE: &str = "t8l.state.v1";
pub const TOPIC_EVENT: &str = "radio.t8l.event";
pub const SCHEMA_EVENT: &str = "t8l.event.v1";
pub const TOPIC_CMD: &str = "radio.t8l.cmd";
pub const SCHEMA_CMD: &str = "t8l.cmd.v1";
/// The channel stream: `gamepad.frame.v1` frames built from the radio's raw channels.
pub const TOPIC_GAMEPAD: &str = "input.gamepad.frame";
pub const SCHEMA_GAMEPAD: &str = "gamepad.frame.v1";

/// Longest command line accepted on stdin.
pub const MAX_LINE: usize = 16 * 1024;
/// Longest client id echoed back.
const MAX_ID_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    State,
    Event,
    /// `input.gamepad.frame`, published only with `--channels`.
    Gamepad,
}

impl Topic {
    pub fn name(self) -> &'static str {
        match self {
            Self::State => TOPIC_STATE,
            Self::Event => TOPIC_EVENT,
            Self::Gamepad => TOPIC_GAMEPAD,
        }
    }

    pub fn schema(self) -> &'static str {
        match self {
            Self::State => SCHEMA_STATE,
            Self::Event => SCHEMA_EVENT,
            Self::Gamepad => SCHEMA_GAMEPAD,
        }
    }
}

/// The line printed on stdout for one published body.
pub fn envelope(topic: Topic, source: &str, t_ms: u64, body: &Value) -> Value {
    json!({
        "topic": topic.name(),
        "schema": topic.schema(),
        "source": source,
        "t_ms": t_ms,
        "body": body,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalStep {
    /// Read the four stick centres (`22 04`) with the sticks held at centre.
    Centre,
    /// Start tracking each stick's extremes (polls `04` until `done` or `reset`).
    Sweep,
    /// Write the tracked calibration (`0A`, three sends 500 ms apart).
    Done,
    /// Clear the tracked extremes and stop sweeping. Local; writes nothing.
    Reset,
}

/// The settings `write_settings` can change: the single-value settings the spec establishes.
/// The 0x24, 0x30, 0x36 and 0x0C writes are not offered (see the ADR).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsWrite {
    pub volume: Option<u8>,
    pub stick_mode: Option<u8>,
    pub key_modes: Option<[u8; 5]>,
    pub rx_loss_warning: Option<bool>,
    pub low_power_warning: Option<bool>,
    pub power_on_time: Option<u8>,
    pub rx_voltage_delay_s: Option<u8>,
    pub rx_voltage_offset: Option<i8>,
    pub dynamic_power_key: Option<u8>,
}

impl SettingsWrite {
    /// One frame per field, in a fixed order. Refuses out-of-range values.
    pub(crate) fn commands(&self) -> Result<Vec<Command>, EncodeError> {
        let mut v = Vec::new();
        if let Some(x) = self.volume {
            v.push(Command::SetVolume(x));
        }
        if let Some(x) = self.stick_mode {
            v.push(Command::SetStickMode(x));
        }
        if let Some(x) = self.key_modes {
            v.push(Command::SetKeyModes(x));
        }
        if let Some(x) = self.rx_loss_warning {
            v.push(Command::SetRxLossWarning(x));
        }
        if let Some(x) = self.low_power_warning {
            v.push(Command::SetLowPowerWarning(x));
        }
        if let Some(x) = self.power_on_time {
            v.push(Command::SetPowerOnTime(x));
        }
        if let Some(x) = self.rx_voltage_delay_s {
            v.push(Command::SetRxVoltageWarningDelay(x));
        }
        if let Some(x) = self.rx_voltage_offset {
            v.push(Command::SetRxVoltageOffset(x));
        }
        if let Some(x) = self.dynamic_power_key {
            v.push(Command::SetDynamicPowerKey(x));
        }
        for c in &v {
            c.encode()?;
        }
        Ok(v)
    }

    /// True when the write touches the stick mode, which is read back from `0x44` not `0xFF`.
    pub fn needs_map(&self) -> bool {
        self.stick_mode.is_some()
    }

    /// Compare what the radio reports with what was written. `Err` names each mismatch.
    pub fn verify(&self, info: &DeviceInfo, map: Option<&ChannelMap>) -> Result<(), String> {
        let mut bad = Vec::new();
        let mut check = |name: &str, want: String, got: String| {
            if want != got {
                bad.push(format!("{name}: wrote {want}, radio reports {got}"));
            }
        };
        if let Some(x) = self.volume {
            check("volume", x.to_string(), info.volume.to_string());
        }
        if let Some(x) = self.stick_mode {
            let got = map.map_or("no 0x44 reply".to_string(), |m| m.stick_mode.to_string());
            check("stick_mode", x.to_string(), got);
        }
        if let Some(x) = self.key_modes {
            check(
                "key_modes",
                format!("{x:?}"),
                format!("{:?}", &info.key_modes[..5]),
            );
        }
        if let Some(x) = self.rx_loss_warning {
            check(
                "rx_loss_warning",
                x.to_string(),
                info.rx_loss_warning.to_string(),
            );
        }
        if let Some(x) = self.low_power_warning {
            check(
                "low_power_warning",
                x.to_string(),
                info.low_power_warning.to_string(),
            );
        }
        if let Some(x) = self.power_on_time {
            check(
                "power_on_time",
                x.to_string(),
                info.power_on_time.to_string(),
            );
        }
        if let Some(x) = self.rx_voltage_delay_s {
            check(
                "rx_voltage_delay_s",
                x.to_string(),
                info.rx_voltage_delay_s.to_string(),
            );
        }
        if let Some(x) = self.rx_voltage_offset {
            check(
                "rx_voltage_offset",
                (x as u8).to_string(),
                info.rx_voltage_offset.to_string(),
            );
        }
        if let Some(x) = self.dynamic_power_key {
            check(
                "dynamic_power_key",
                x.to_string(),
                info.dynamic_power_key.to_string(),
            );
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(bad.join("; "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    ReadSettings,
    WriteSettings(SettingsWrite),
    /// Bind the radio to a receiver. It takes no argument: the ELRS parameter it would write
    /// is never chosen by the caller, only read from the radio's own parameter list by name
    /// (spec "Bind"). The spec does not describe that list's format, so the session refuses it
    /// for now; see [`Session`](crate::session::Session).
    Bind,
    TrimReset,
    Calibrate(CalStep),
    Version,
}

impl Cmd {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ReadSettings => "read_settings",
            Self::WriteSettings(_) => "write_settings",
            Self::Bind => "bind",
            Self::TrimReset => "trim_reset",
            Self::Calibrate(_) => "calibrate",
            Self::Version => "version",
        }
    }
}

/// A command line that was refused: the reason is a stable word, the detail is for humans.
/// `id` is echoed when the line carried a usable one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub id: Option<Value>,
    pub reason: &'static str,
    pub detail: String,
}

fn refuse(id: Option<&Value>, reason: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal {
        id: id.cloned(),
        reason,
        detail: detail.into(),
    }
}

/// The refusal for a line that exceeded [`MAX_LINE`] and was discarded unread.
pub fn oversize_refusal() -> Refusal {
    refuse(
        None,
        "bad_command",
        format!("line is longer than {MAX_LINE} bytes"),
    )
}

/// Parse one stdin or bus command. Accepts the envelope (`{"topic":"radio.t8l.cmd",
/// "body":{...}}`) or the bare body (`{"id":..,"cmd":..}`).
pub fn parse_command(line: &str) -> Result<(Value, Cmd), Refusal> {
    if line.len() > MAX_LINE {
        return Err(oversize_refusal());
    }
    let v: Value = serde_json::from_str(line)
        .map_err(|e| refuse(None, "bad_command", format!("not JSON: {e}")))?;
    parse_command_value(&v)
}

pub fn parse_command_value(v: &Value) -> Result<(Value, Cmd), Refusal> {
    let obj = v
        .as_object()
        .ok_or_else(|| refuse(None, "bad_command", "a command is a JSON object"))?;
    let body = match obj.get("topic") {
        Some(t) if t != TOPIC_CMD => {
            return Err(refuse(
                None,
                "wrong_topic",
                format!("expected topic {TOPIC_CMD}"),
            ))
        }
        Some(_) => obj
            .get("body")
            .and_then(Value::as_object)
            .ok_or_else(|| refuse(None, "bad_command", "the envelope has no body object"))?,
        None => obj,
    };
    let id =
        match body.get("id") {
            Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_LEN => body["id"].clone(),
            Some(Value::Number(n)) if n.is_u64() || n.is_i64() => body["id"].clone(),
            _ => return Err(refuse(
                None,
                "missing_id",
                "every command carries an id: a non-empty string (up to 128 bytes) or an integer",
            )),
        };
    let name = body
        .get("cmd")
        .and_then(Value::as_str)
        .ok_or_else(|| refuse(Some(&id), "bad_command", "missing cmd"))?;
    let cmd = match name {
        "read_settings" => Cmd::ReadSettings,
        "version" => Cmd::Version,
        "trim_reset" => Cmd::TrimReset,
        "write_settings" => Cmd::WriteSettings(parse_settings(&id, body.get("settings"))?),
        "calibrate" => Cmd::Calibrate(match body.get("step").and_then(Value::as_str) {
            Some("centre") => CalStep::Centre,
            Some("sweep") => CalStep::Sweep,
            Some("done") => CalStep::Done,
            Some("reset") => CalStep::Reset,
            other => {
                return Err(refuse(
                    Some(&id),
                    "invalid_argument",
                    format!("calibrate step must be centre, sweep, done or reset, got {other:?}"),
                ))
            }
        }),
        "bind" => Cmd::Bind,
        other => {
            return Err(refuse(
                Some(&id),
                "unknown_command",
                format!("no command {other:?}"),
            ))
        }
    };
    for key in body.keys() {
        let ok = matches!(key.as_str(), "id" | "cmd")
            || (key == "settings" && name == "write_settings")
            || (key == "step" && name == "calibrate");
        if !ok {
            return Err(refuse(
                Some(&id),
                "invalid_argument",
                format!("unexpected field {key:?} for {name}"),
            ));
        }
    }
    Ok((id, cmd))
}

fn int(id: &Value, field: &str, v: &Value, min: i64, max: i64) -> Result<i64, Refusal> {
    v.as_i64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| {
            refuse(
                Some(id),
                "invalid_argument",
                format!("{field} must be an integer {min}..={max}"),
            )
        })
}

fn flag(id: &Value, field: &str, v: &Value) -> Result<bool, Refusal> {
    v.as_bool().ok_or_else(|| {
        refuse(
            Some(id),
            "invalid_argument",
            format!("{field} must be true or false"),
        )
    })
}

fn parse_settings(id: &Value, v: Option<&Value>) -> Result<SettingsWrite, Refusal> {
    let obj = v.and_then(Value::as_object).ok_or_else(|| {
        refuse(
            Some(id),
            "invalid_argument",
            "write_settings needs a settings object",
        )
    })?;
    if obj.is_empty() {
        return Err(refuse(
            Some(id),
            "invalid_argument",
            "settings is empty: nothing to write",
        ));
    }
    let mut s = SettingsWrite::default();
    for (k, v) in obj {
        match k.as_str() {
            "volume" => s.volume = Some(int(id, k, v, 0, 25)? as u8),
            "stick_mode" => s.stick_mode = Some(int(id, k, v, 1, 4)? as u8),
            "key_modes" => {
                let a = v.as_array().filter(|a| a.len() == 5).ok_or_else(|| {
                    refuse(
                        Some(id),
                        "invalid_argument",
                        "key_modes is an array of 5 (SA..SE)",
                    )
                })?;
                let mut k5 = [0u8; 5];
                for (slot, x) in k5.iter_mut().zip(a) {
                    *slot = int(id, "key_modes[]", x, 0, 255)? as u8;
                }
                s.key_modes = Some(k5);
            }
            "rx_loss_warning" => s.rx_loss_warning = Some(flag(id, k, v)?),
            "low_power_warning" => s.low_power_warning = Some(flag(id, k, v)?),
            "power_on_time" => s.power_on_time = Some(int(id, k, v, 0, 255)? as u8),
            "rx_voltage_delay_s" => s.rx_voltage_delay_s = Some(int(id, k, v, 0, 255)? as u8),
            "rx_voltage_offset" => s.rx_voltage_offset = Some(int(id, k, v, -128, 127)? as i8),
            "dynamic_power_key" => s.dynamic_power_key = Some(int(id, k, v, 0, 6)? as u8),
            other => {
                return Err(refuse(
                    Some(id),
                    "invalid_argument",
                    format!("setting {other:?} is not writable through this cog"),
                ))
            }
        }
    }
    s.commands()
        .map_err(|e| refuse(Some(id), "invalid_argument", e.to_string()))?;
    Ok(s)
}

/// A `t8l.event.v1` body.
pub fn event_body(
    id: &Value,
    cmd: &str,
    result: Result<Value, (&str, String)>,
    simulated: bool,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), id.clone());
    m.insert("cmd".into(), cmd.into());
    match result {
        Ok(detail) => {
            m.insert("status".into(), "ok".into());
            m.insert("detail".into(), detail);
        }
        Err((reason, detail)) => {
            m.insert("status".into(), "error".into());
            m.insert("reason".into(), reason.into());
            m.insert("detail".into(), detail.into());
        }
    }
    m.insert("simulated".into(), simulated.into());
    Value::Object(m)
}

impl Refusal {
    pub fn to_event(&self, simulated: bool) -> Value {
        event_body(
            self.id.as_ref().unwrap_or(&Value::Null),
            "command",
            Err((self.reason, self.detail.clone())),
            simulated,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> (Value, Cmd) {
        parse_command(line).unwrap()
    }

    fn refused(line: &str) -> Refusal {
        parse_command(line).unwrap_err()
    }

    #[test]
    fn bare_and_enveloped_commands_parse_and_echo_the_id() {
        let (id, cmd) = ok(r#"{"id":"a1","cmd":"read_settings"}"#);
        assert_eq!((id, cmd), (json!("a1"), Cmd::ReadSettings));
        let (id, cmd) = ok(
            r#"{"topic":"radio.t8l.cmd","schema":"t8l.cmd.v1","body":{"id":7,"cmd":"version"}}"#,
        );
        assert_eq!((id, cmd), (json!(7), Cmd::Version));
        assert_eq!(ok(r#"{"id":"x","cmd":"trim_reset"}"#).1, Cmd::TrimReset);
    }

    #[test]
    fn write_settings_parses_every_field() {
        let (_, cmd) = ok(
            r#"{"id":"w","cmd":"write_settings","settings":{"volume":10,"stick_mode":2,
            "key_modes":[1,2,3,4,6],"rx_loss_warning":true,"low_power_warning":false,
            "power_on_time":20,"rx_voltage_delay_s":3,"rx_voltage_offset":-5,"dynamic_power_key":6}}"#,
        );
        let Cmd::WriteSettings(s) = cmd else { panic!() };
        assert_eq!(s.volume, Some(10));
        assert_eq!(s.key_modes, Some([1, 2, 3, 4, 6]));
        assert_eq!(s.rx_voltage_offset, Some(-5));
        assert_eq!(s.commands().unwrap().len(), 9);
    }

    #[test]
    fn calibrate_steps_and_bind_parse() {
        assert_eq!(
            ok(r#"{"id":1,"cmd":"calibrate","step":"centre"}"#).1,
            Cmd::Calibrate(CalStep::Centre)
        );
        assert_eq!(
            ok(r#"{"id":1,"cmd":"calibrate","step":"done"}"#).1,
            Cmd::Calibrate(CalStep::Done)
        );
        assert_eq!(ok(r#"{"id":1,"cmd":"bind"}"#).1, Cmd::Bind);
    }

    #[test]
    fn refusals_carry_reason_and_echo_the_id_when_there_is_one() {
        let r = refused("not json");
        assert_eq!((r.reason, r.id), ("bad_command", None));
        let r = refused(r#"{"cmd":"version"}"#);
        assert_eq!((r.reason, r.id), ("missing_id", None));
        let r = refused(r#"{"id":"","cmd":"version"}"#);
        assert_eq!(r.reason, "missing_id");
        let r = refused(r#"{"id":"q","cmd":"factory_reset"}"#);
        assert_eq!((r.reason, r.id), ("unknown_command", Some(json!("q"))));
        let r = refused(r#"{"topic":"radio.t8l.state","body":{}}"#);
        assert_eq!(r.reason, "wrong_topic");
        let r = refused(r#"{"id":"q","cmd":"calibrate","step":"nope"}"#);
        assert_eq!(r.reason, "invalid_argument");
        // The caller can no longer name the ELRS parameter bind writes.
        for n in [0, 4, 5, 9, 255] {
            let line = format!(r#"{{"id":"q","cmd":"bind","param_num":{n}}}"#);
            let r = refused(&line);
            assert_eq!(
                (r.reason, r.id, r.detail.contains("param_num")),
                ("invalid_argument", Some(json!("q")), true),
                "{line}"
            );
        }
        let r = refused(r#"{"id":"q","cmd":"version","extra":1}"#);
        assert_eq!(
            (r.reason, r.detail.contains("extra")),
            ("invalid_argument", true)
        );
    }

    #[test]
    fn write_settings_refuses_bad_values_and_unwritable_settings() {
        for bad in [
            r#"{"id":"w","cmd":"write_settings"}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"volume":26}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"volume":"loud"}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"stick_mode":5}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"key_modes":[1,2,3]}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"key_modes":[1,2,3,4,5]}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"dynamic_power_key":7}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"rx_loss_warning":1}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"slide_mid":2000}}"#,
            r#"{"id":"w","cmd":"write_settings","settings":{"factory_reset":true}}"#,
        ] {
            let r = refused(bad);
            assert_eq!(
                (r.reason, r.id),
                ("invalid_argument", Some(json!("w"))),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_oversize_line_is_refused() {
        let line = format!(
            r#"{{"id":"a","cmd":"version","pad":"{}"}}"#,
            "x".repeat(MAX_LINE)
        );
        assert_eq!(refused(&line).reason, "bad_command");
    }

    #[test]
    fn envelope_and_event_shapes() {
        let e = event_body(
            &json!("a"),
            "version",
            Err(("timeout", "no reply".into())),
            true,
        );
        assert_eq!(e["status"], "error");
        assert_eq!(e["reason"], "timeout");
        assert_eq!(e["simulated"], true);
        let line = envelope(Topic::Event, "t8l0", 5, &e);
        assert_eq!(line["topic"], "radio.t8l.event");
        assert_eq!(line["schema"], "t8l.event.v1");
        assert_eq!(line["body"]["id"], "a");
    }
}
