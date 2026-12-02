//! `--simulate`: synthetic sticks, buttons and a hat, fed through the same `PadSource`
//! seam and the same frame builder as a real device. Deterministic: it advances by call
//! count, not by the clock, so tests and runs repeat.

use crate::frame::{Device, Provenance, RawState};
use crate::pad::PadSource;

pub const NAME: &str = "Simulated Gamepad";
pub const UUID: &str = "00000000000000000000000000000000";

#[derive(Debug, Default)]
pub struct Simulator {
    tick: u32,
}

impl Simulator {
    pub fn new() -> Self {
        Self::default()
    }

    fn device() -> Device {
        Device {
            id: 0,
            name: NAME.into(),
            uuid: UUID.into(),
        }
    }

    fn state(tick: u32) -> RawState {
        let t = tick as f32 * 0.1;
        RawState {
            // Two sticks (x, y each) on circles of different speed, and a trigger-like ramp.
            axes: vec![
                (0, t.sin()),
                (1, t.cos()),
                (2, (t * 0.5).sin()),
                (3, (t * 0.5).cos()),
                (4, ((tick % 20) as f32 / 10.0) - 1.0),
            ],
            buttons: (0..8).map(|i| (i, (tick / (5 + i)) % 2 == 1)).collect(),
            hats: vec![match (tick / 10) % 4 {
                0 => (0.0, 1.0),
                1 => (1.0, 0.0),
                2 => (0.0, -1.0),
                _ => (-1.0, 0.0),
            }],
        }
    }
}

impl PadSource for Simulator {
    fn pump(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }
    fn devices(&self) -> Vec<Device> {
        vec![Self::device()]
    }
    fn read(&self, id: u64) -> Option<RawState> {
        (id == 0).then(|| Self::state(self.tick))
    }
    fn provenance(&self) -> Provenance {
        Provenance::Simulated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Health;
    use crate::pad::poll_frame;

    #[test]
    fn simulator_goes_through_the_frame_builder_and_is_marked_simulated() {
        let mut s = Simulator::new();
        let f = poll_frame(&mut s, None, 1, 5);
        assert_eq!(f.provenance, Provenance::Simulated);
        assert_eq!(f.health, Health::Ok);
        assert_eq!(f.device.as_ref().unwrap().name, NAME);
        assert_eq!(f.axes.as_ref().unwrap().len(), 5);
        assert_eq!(f.buttons.as_ref().unwrap().len(), 8);
        assert_eq!(f.hats.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn simulated_axes_stay_in_range_and_move() {
        let mut s = Simulator::new();
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..200 {
            let f = poll_frame(&mut s, None, i, i);
            for v in f.axes.unwrap() {
                let v = v.expect("simulated axes are finite");
                assert!((-1.0..=1.0).contains(&v), "{v}");
                seen.insert((v * 1000.0) as i32);
            }
        }
        assert!(seen.len() > 50, "the sticks must actually move");
    }

    #[test]
    fn simulation_is_deterministic() {
        let run = || {
            let mut s = Simulator::new();
            (0..30)
                .map(|i| poll_frame(&mut s, None, i, i))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn only_device_zero_exists() {
        let s = Simulator::new();
        assert!(s.read(1).is_none());
        assert!(s.read(0).is_some());
    }
}
