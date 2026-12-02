//! JSON-lines output shared by every platform: the line for a frame and the `--list`
//! report. Pure; the caller owns the I/O.

use serde_json::{json, Value};

use crate::frame::Frame;
use crate::pad::PadSource;

/// One frame as a JSON line, without the trailing newline.
pub fn frame_line(f: &Frame) -> Result<String, String> {
    serde_json::to_string(f).map_err(|e| e.to_string())
}

/// The `gamepad.list.v1` report for the source's devices as of now. Call `pump` first if
/// events may be pending.
pub fn list_report(src: &dyn PadSource, t_ns: u64) -> Value {
    let devices = src.devices();
    let (health, hint) = if let Some(why) = src.unavailable() {
        (
            "no_source",
            Some(format!("the input layer could not be opened: {why}")),
        )
    } else if devices.is_empty() {
        (
            "no_device",
            Some("no joystick or gamepad connected".to_string()),
        )
    } else {
        ("ok", None)
    };
    let mut v = json!({
        "schema": "gamepad.list.v1",
        "provenance": src.provenance(),
        "health": health,
        "count": devices.len(),
        "devices": devices,
        "t_ns": t_ns,
    });
    if let Some(h) = hint {
        v["hint"] = h.into();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Device, RawState};
    use crate::pad::fake::Fake;
    use crate::pad::Unavailable;

    fn pad() -> (Device, RawState) {
        (
            Device {
                id: 1,
                name: "Pad".into(),
                uuid: "ab".into(),
            },
            RawState::default(),
        )
    }

    #[test]
    fn list_with_devices_is_ok() {
        let v = list_report(&Fake::new(vec![pad()]), 5);
        assert_eq!(v["schema"], "gamepad.list.v1");
        assert_eq!(v["health"], "ok");
        assert_eq!(v["count"], 1);
        assert_eq!(v["devices"][0]["name"], "Pad");
        assert!(v.get("hint").is_none());
        assert_eq!(v["t_ns"], 5);
    }

    #[test]
    fn list_with_none_says_no_device_not_ok() {
        let v = list_report(&Fake::new(vec![]), 5);
        assert_eq!(v["health"], "no_device");
        assert_eq!(v["count"], 0);
        assert_eq!(v["devices"], json!([]));
        assert!(v["hint"].is_string());
    }

    #[test]
    fn list_with_a_dead_input_layer_says_no_source() {
        let v = list_report(&Unavailable("boom".into()), 5);
        assert_eq!(v["health"], "no_source");
        assert!(v["hint"].as_str().unwrap().contains("boom"));
    }

    #[test]
    fn frame_line_is_single_line_json() {
        let mut f = Fake::new(vec![pad()]);
        let fr = crate::pad::poll_frame(&mut f, None, 1, 2);
        let line = frame_line(&fr).unwrap();
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["schema"], "gamepad.frame.v1");
    }
}
