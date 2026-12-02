//! Calibration tracking, as the vendor page does it: with the sticks at centre read the four
//! centre ADC values (`22 04` -> `34`), then poll `04` -> `33` while the user sweeps the sticks,
//! keeping each stick's max and min among readings with `100 < v < 4000`. The sweep is done
//! when every stick has moved more than 400 counts either side of its centre.

use serde_json::{json, Value};

use crate::codec::{Calibration, StickCal};

const ADC_LOW: u16 = 100;
const ADC_HIGH: u16 = 4000;
const MIN_TRAVEL: u16 = 400;

#[derive(Debug, Clone, Default)]
pub struct Tracker {
    centres: Option<[u16; 4]>,
    /// Per stick: (max, min) among accepted readings.
    extremes: [Option<(u16, u16)>; 4],
    pub sweeping: bool,
}

impl Tracker {
    pub fn set_centres(&mut self, centres: [u16; 4]) {
        self.centres = Some(centres);
    }

    pub fn centres(&self) -> Option<[u16; 4]> {
        self.centres
    }

    pub fn reset(&mut self) {
        self.extremes = [None; 4];
        self.sweeping = false;
    }

    pub fn start_sweep(&mut self) -> Result<(), String> {
        if self.centres.is_none() {
            return Err("read the centres first (calibrate step centre)".into());
        }
        self.extremes = [None; 4];
        self.sweeping = true;
        Ok(())
    }

    /// Feed one `33` reading (four sticks and the pot). Returns true when an extreme moved.
    pub fn observe(&mut self, adc: &[u16; 5]) -> bool {
        if !self.sweeping {
            return false;
        }
        let mut moved = false;
        for (slot, &v) in self.extremes.iter_mut().zip(adc) {
            if v <= ADC_LOW || v >= ADC_HIGH {
                continue;
            }
            let next = match *slot {
                None => (v, v),
                Some((max, min)) => (max.max(v), min.min(v)),
            };
            moved |= *slot != Some(next);
            *slot = Some(next);
        }
        moved
    }

    pub fn ready(&self) -> bool {
        self.build().is_ok()
    }

    /// The calibration to write, or why it is not ready.
    pub fn build(&self) -> Result<Calibration, String> {
        let centres = self
            .centres
            .ok_or("no centres read yet (calibrate step centre)")?;
        let mut sticks = [StickCal {
            max: 0,
            min: 0,
            centre: 0,
        }; 4];
        for (i, s) in sticks.iter_mut().enumerate() {
            let (max, min) =
                self.extremes[i].ok_or(format!("stick {} has no readings yet", i + 1))?;
            let c = centres[i];
            if max.saturating_sub(c) <= MIN_TRAVEL || c.saturating_sub(min) <= MIN_TRAVEL {
                return Err(format!(
                    "stick {} has not been moved far enough both ways (need more than {MIN_TRAVEL} counts either side of centre {c}; seen {min}..{max})",
                    i + 1
                ));
            }
            *s = StickCal {
                max,
                min,
                centre: c,
            };
        }
        Ok(Calibration { sticks })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "sweeping": self.sweeping,
            "centres": self.centres,
            "extremes": self.extremes.iter().map(|e| e.map(|(max, min)| json!({"max": max, "min": min}))).collect::<Vec<_>>(),
            "ready": self.ready(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_needs_centres() {
        let mut t = Tracker::default();
        assert!(t.start_sweep().is_err());
        assert!(t.build().is_err());
    }

    #[test]
    fn readings_outside_the_accepted_window_are_ignored() {
        let mut t = Tracker::default();
        t.set_centres([2048; 4]);
        t.start_sweep().unwrap();
        assert!(!t.observe(&[100, 4000, 0, 4095, 0]));
        assert!(t.observe(&[101, 3999, 2048, 2048, 0]));
        assert!(!t.ready());
    }

    #[test]
    fn ready_only_when_every_stick_travelled_both_ways() {
        let mut t = Tracker::default();
        t.set_centres([2048; 4]);
        t.start_sweep().unwrap();
        t.observe(&[3600, 3600, 3600, 3600, 0]);
        assert!(t.build().unwrap_err().contains("stick 1"));
        t.observe(&[300, 300, 300, 2400, 0]);
        let err = t.build().unwrap_err();
        assert!(err.contains("stick 4"), "{err}");
        t.observe(&[2048, 2048, 2048, 300, 0]);
        let cal = t.build().unwrap();
        assert_eq!(
            cal.sticks[0],
            StickCal {
                max: 3600,
                min: 300,
                centre: 2048
            }
        );
        t.reset();
        assert!(!t.sweeping && !t.ready());
    }
}
