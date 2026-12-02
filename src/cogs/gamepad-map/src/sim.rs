//! Synthetic frames for `--simulate`: deterministic, marked as simulated.

use serde_json::json;

use crate::mapper::frame_of;
use crate::wire::Frame;

/// Frame spacing of the synthetic clock; `t_ns` is `index * FRAME_PERIOD_NS`.
pub const FRAME_PERIOD_NS: u64 = 20_000_000;

/// Synthetic frame number `index`: six axes, ten buttons and one hat, shaped like a
/// standard pad so the built-in profile maps it. Sticks sweep as sines, triggers ramp
/// from -1 to 1, one button per index step is held, and the hat cycles.
#[must_use]
pub fn frame(index: u64) -> Frame {
    let phase = index as f64 * 0.1;
    let ramp = ((index % 100) as f64 / 50.0) - 1.0;
    let axes = vec![
        phase.sin(),
        phase.cos(),
        (phase * 0.5).sin(),
        (phase * 0.5).cos(),
        ramp,
        -ramp,
    ];
    let held = (index / 10 % 10) as usize;
    let buttons = (0..10).map(|i| i == held).collect();
    let hat = match index / 25 % 5 {
        0 => [0, 0],
        1 => [0, 1],
        2 => [1, 0],
        3 => [0, -1],
        _ => [-1, 0],
    };
    let mut f = frame_of(axes, buttons, vec![hat], index * FRAME_PERIOD_NS);
    f.provenance = json!({"kind": "simulated", "simulated": true});
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapper::map_frame;
    use crate::profile::Profile;

    #[test]
    fn every_frame_is_in_range_and_maps_with_the_standard_profile() {
        for i in 0..500 {
            let f = frame(i);
            assert!(
                f.axes.iter().flatten().all(|a| (-1.0..=1.0).contains(a)),
                "frame {i}"
            );
            let m = map_frame(&Profile::standard(), "default", &f).expect("maps");
            assert_eq!(m.provenance["simulated"], true);
        }
    }

    #[test]
    fn the_clock_is_monotonic() {
        assert!(frame(1).t_ns > frame(0).t_ns);
        assert_eq!(frame(3).t_ns, 3 * FRAME_PERIOD_NS);
    }
}
