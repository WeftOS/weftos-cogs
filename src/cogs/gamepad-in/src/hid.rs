//! The gilrs adapter: the only file that touches the input library.
//!
//! gilrs keeps a state cache per device that is filled by events, so an element (axis or
//! button) is listed once it has reported. A stick that has never moved since connect may
//! be absent from the first frames; the frame's `axis_codes` and `button_codes` say which
//! elements are present. gilrs's default filters (dead zone, jitter, d-pad-to-button) are
//! switched off so the values are the device's own; dead zones are the mapping cog's job.

use gilrs::ev::AxisOrBtn;
use gilrs::{Axis, GamepadId, Gilrs, GilrsBuilder};

use crate::frame::{uuid_hex, Device, Provenance, RawState};
use crate::pad::PadSource;

pub struct GilrsPads {
    g: Gilrs,
}

impl GilrsPads {
    pub fn open() -> Result<Self, String> {
        GilrsBuilder::new()
            .with_default_filters(false)
            .build()
            .map(|g| Self { g })
            .map_err(|e| e.to_string())
    }

    fn id_of(id: GamepadId) -> u64 {
        usize::from(id) as u64
    }
}

impl PadSource for GilrsPads {
    fn pump(&mut self) {
        // Draining applies each event to the cached state.
        while self.g.next_event().is_some() {}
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
        Some(raw)
    }

    fn provenance(&self) -> Provenance {
        Provenance::Live
    }
}

