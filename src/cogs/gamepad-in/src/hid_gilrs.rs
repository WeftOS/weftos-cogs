//! The gilrs adapter (Windows and macOS): the only file that touches gilrs.
//!
//! gilrs keeps a state cache per device that is filled by events, so an element (axis or
//! button) is listed only once it has reported. To keep a frame's length and order fixed
//! from the first poll, each device gets a [`Layout`], seeded with the elements gilrs's
//! mapping names (sticks, triggers, face and shoulder buttons) and grown with every element
//! that reports. An axis that has not reported reads `null`, a button released. A device
//! with no mapping can still add elements later; `axis_codes` and `button_codes` always say
//! which are present, and consumers should map by code. gilrs's default filters (dead zone,
//! jitter, d-pad-to-button) are switched off so the values are the device's own; dead zones
//! are the mapping cog's job.

use std::collections::HashMap;

use gilrs::ev::AxisOrBtn;
use gilrs::{Axis, Button, Gamepad, GamepadId, Gilrs, GilrsBuilder};

use crate::frame::{uuid_hex, Device, Provenance, RawState};
use crate::pad::{Layout, PadSource};

/// Axes gilrs can name. D-pad axes are left out: they fold into a hat.
const SEED_AXES: &[Axis] = &[
    Axis::LeftStickX,
    Axis::LeftStickY,
    Axis::LeftZ,
    Axis::RightStickX,
    Axis::RightStickY,
    Axis::RightZ,
];

const SEED_BUTTONS: &[Button] = &[
    Button::South,
    Button::East,
    Button::North,
    Button::West,
    Button::C,
    Button::Z,
    Button::LeftTrigger,
    Button::LeftTrigger2,
    Button::RightTrigger,
    Button::RightTrigger2,
    Button::Select,
    Button::Start,
    Button::Mode,
    Button::LeftThumb,
    Button::RightThumb,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

pub struct GilrsPads {
    g: Gilrs,
    layouts: HashMap<u64, Layout>,
}

impl GilrsPads {
    pub fn open() -> Result<Self, String> {
        GilrsBuilder::new()
            .with_default_filters(false)
            .build()
            .map(|g| Self {
                g,
                layouts: HashMap::new(),
            })
            .map_err(|e| e.to_string())
    }

    fn id_of(id: GamepadId) -> u64 {
        usize::from(id) as u64
    }

    /// What gilrs has cached for `gp`, in raw form.
    fn raw_of(gp: &Gamepad<'_>) -> RawState {
        let state = gp.state();
        let mut raw = RawState::default();
        let (mut hat_x, mut hat_y) = (None, None);
        for (code, data) in state.axes() {
            match gp.axis_or_btn_name(code) {
                // A mapped device reports its hat as the two d-pad axes: fold them into
                // one hat. An unmapped device's hat stays among the axes.
                Some(AxisOrBtn::Axis(Axis::DPadX)) => hat_x = Some(data.value()),
                Some(AxisOrBtn::Axis(Axis::DPadY)) => hat_y = Some(data.value()),
                _ => raw.axes.push((code.into_u32(), data.value())),
            }
        }
        if hat_x.is_some() || hat_y.is_some() {
            raw.hats.push((hat_x.unwrap_or(0.0), hat_y.unwrap_or(0.0)));
        }
        for (code, data) in state.buttons() {
            raw.buttons.push((code.into_u32(), data.is_pressed()));
        }
        raw
    }

    fn seed(gp: &Gamepad<'_>) -> Layout {
        Layout::seeded(
            SEED_AXES
                .iter()
                .filter_map(|a| gp.axis_code(*a))
                .map(|c| c.into_u32()),
            SEED_BUTTONS
                .iter()
                .filter_map(|b| gp.button_code(*b))
                .map(|c| c.into_u32()),
        )
    }
}

impl PadSource for GilrsPads {
    fn pump(&mut self) {
        // Draining applies each event to the cached state.
        while self.g.next_event().is_some() {}
        let connected: Vec<u64> = self
            .g
            .gamepads()
            .filter(|(_, gp)| gp.is_connected())
            .map(|(id, _)| Self::id_of(id))
            .collect();
        self.layouts.retain(|id, _| connected.contains(id));
        for (id, gp) in self.g.gamepads().filter(|(_, gp)| gp.is_connected()) {
            let layout = self
                .layouts
                .entry(Self::id_of(id))
                .or_insert_with(|| Self::seed(&gp));
            layout.learn(&Self::raw_of(&gp));
        }
    }

    fn devices(&self) -> Vec<Device> {
        let mut out: Vec<Device> = self
            .g
            .gamepads()
            .filter(|(_, gp)| gp.is_connected())
            .map(|(id, gp)| Device {
                id: Self::id_of(id),
                name: gp.name().to_string(),
                uuid: uuid_hex(gp.uuid()),
            })
            .collect();
        out.sort_by_key(|d| d.id);
        out
    }

    fn read(&self, id: u64) -> Option<RawState> {
        let (_, gp) = self
            .g
            .gamepads()
            .find(|(gid, gp)| Self::id_of(*gid) == id && gp.is_connected())?;
        let raw = Self::raw_of(&gp);
        Some(match self.layouts.get(&id) {
            Some(layout) => layout.fill(raw),
            None => raw,
        })
    }

    fn provenance(&self) -> Provenance {
        Provenance::Live
    }
}
