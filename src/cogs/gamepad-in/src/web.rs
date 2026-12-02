//! wasm32: the browser Gamepad API through `web-sys` instead of gilrs. The host (a page or
//! the native Android and iOS shells) calls `GamepadIn::poll` and `list` and gets the same
//! JSON the native binary prints.
//!
//! The browser reports no UUID and no hat switches: `uuid` is the empty string, the
//! device name is the browser's `id` string (which usually carries vendor and product),
//! and a hat on a non-standard pad arrives as an axis. Standard-mapping pads report their
//! d-pad as buttons 12 to 15. Element codes are the index into the browser's arrays.
//! Browsers expose a pad only after a button press while the page is focused, so an idle
//! pad can read as absent.

use js_sys::Array;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::clock::wall_ns;
use crate::frame::{Device, Provenance, RawState};
use crate::pad::{poll_frame, PadSource, Unavailable};
use crate::report::{frame_line, list_report};

pub struct WebPads;

impl WebPads {
    fn pads() -> Result<Vec<web_sys::Gamepad>, String> {
        let nav = web_sys::window()
            .ok_or("no window: the Gamepad API needs a browser page")?
            .navigator();
        let list: Array = nav
            .get_gamepads()
            .map_err(|e| format!("navigator.getGamepads failed: {e:?}"))?;
        Ok(list
            .iter()
            // Empty slots are null; keep only real, connected pads.
            .filter_map(|v| v.dyn_into::<web_sys::Gamepad>().ok())
            .filter(|g| g.connected())
            .collect())
    }
}

impl PadSource for WebPads {
    fn pump(&mut self) {}

    fn devices(&self) -> Vec<Device> {
        Self::pads()
            .unwrap_or_default()
            .iter()
            .map(|g| Device {
                id: u64::from(g.index()),
                name: g.id(),
                uuid: String::new(),
            })
            .collect()
    }

    fn read(&self, id: u64) -> Option<RawState> {
        let g = Self::pads()
            .ok()?
            .into_iter()
            .find(|g| u64::from(g.index()) == id)?;
        let mut raw = RawState::default();
        for (i, v) in g.axes().iter().enumerate() {
            // A value that is not a number stays NaN and is reported as null downstream.
            raw.axes
                .push((i as u32, v.as_f64().map_or(f32::NAN, |x| x as f32)));
        }
        for (i, b) in g.buttons().iter().enumerate() {
            let pressed = b
                .dyn_into::<web_sys::GamepadButton>()
                .map(|b| b.pressed())
                .unwrap_or(false);
            raw.buttons.push((i as u32, pressed));
        }
        Some(raw)
    }

    fn provenance(&self) -> Provenance {
        Provenance::Live
    }
}

/// The handle the host page holds.
#[wasm_bindgen]
pub struct GamepadIn {
    src: Box<dyn PadSource>,
    seq: u64,
}

#[wasm_bindgen]
impl GamepadIn {
    #[wasm_bindgen(constructor)]
    pub fn new() -> GamepadIn {
        let src: Box<dyn PadSource> = if web_sys::window().is_some() {
            Box::new(WebPads)
        } else {
            Box::new(Unavailable(
                "no window: the Gamepad API needs a browser page".into(),
            ))
        };
        GamepadIn { src, seq: 0 }
    }

    /// One `gamepad.frame.v1` JSON line. `filter` is the `--device` text, or empty for any.
    pub fn poll(&mut self, filter: Option<String>) -> Result<String, JsError> {
        self.seq += 1;
        let filter = filter.filter(|s| !s.trim().is_empty());
        let f = poll_frame(&mut *self.src, filter.as_deref(), self.seq, wall_ns());
        frame_line(&f).map_err(|e| JsError::new(&e))
    }

    /// The `gamepad.list.v1` report as a JSON line.
    pub fn list(&mut self) -> String {
        list_report(&*self.src, wall_ns()).to_string()
    }
}

impl Default for GamepadIn {
    fn default() -> Self {
        Self::new()
    }
}
