//! A fake T8L. It answers host frames with the spec's vector frames (V4 channel map, V5 trim and
//! centre, V14 device info), decoded by the same decoder as a real radio's bytes, and applies
//! the settings writes the cog can send so a write-then-read-back round trip works. The status,
//! centre-ADC, live-ADC and raw-channel replies have no spec vector, so they are built here with the real
//! CRC; they are synthetic like the vectors. Everything it produces is simulated and is marked so.

use crate::codec::encode_response;
use crate::codec::response::info_offset as off;
use crate::vectors::{hex, V14, V4, V5};

pub struct Simulator {
    info: Vec<u8>,
    map: Vec<u8>,
    trim: Vec<u8>,
    ticks: u32,
    channel_ticks: u32,
}

impl Default for Simulator {
    fn default() -> Self {
        Self::new()
    }
}

fn data_of(vector: &str) -> Vec<u8> {
    let frame = hex(vector);
    frame[2..frame.len() - 1].to_vec()
}

const CENTRE: u16 = 2048;

impl Simulator {
    pub fn new() -> Self {
        Self {
            info: data_of(V14),
            map: data_of(V4),
            trim: data_of(V5),
            ticks: 0,
            channel_ticks: 0,
        }
    }

    fn reply(cmd: u8, data: &[u8]) -> Vec<u8> {
        encode_response(cmd, data).expect("simulated frames fit")
    }

    /// What the radio sends back for one host frame (empty when it does not answer).
    pub fn respond(&mut self, frame: &[u8]) -> Vec<u8> {
        // `A5 55 CMD ARGS 0D 0A`, or the `A5 33` Lua frame (no reply).
        if frame.len() < 5
            || frame[0] != 0xA5
            || frame[1] != 0x55
            || !frame.ends_with(&[0x0D, 0x0A])
        {
            return Vec::new();
        }
        let cmd = frame[2];
        let args = &frame[3..frame.len() - 2];
        match (cmd, args) {
            (0x01, _) => Self::reply(0x11, &[1, 0x20, 0x22, 0x10, 0x01, 0, 0, 0, 0x00, 0x08, 85]),
            (0x1D, _) => Self::reply(0xFF, &self.info),
            (0x0D, _) => Self::reply(0x44, &self.map),
            (0x1F, _) => Self::reply(0x12, &self.trim),
            (0x22, [0x04]) => Self::reply(0x34, &[0x00, 0x08].repeat(4)),
            (0x04, _) => self.adc(),
            (0x02, _) => self.channels(),
            (0x10, [v]) => {
                self.map[51] = *v;
                Vec::new()
            }
            (0x19, [v]) => self.set(off::VOLUME, &[*v]),
            (0x21, a) if a.len() == 6 => self.set(off::KEY_MODES, &a[..5]),
            (0x25, [v]) => self.set(off::RX_LOSS_WARNING, &[*v]),
            (0x27, [v]) => self.set(off::LOW_POWER_WARNING, &[*v]),
            (0x37, [v]) => self.set(off::POWER_ON_TIME, &[*v]),
            (0x38, [v]) => self.set(off::RX_VOLTAGE_DELAY, &[*v]),
            (0x3A, [v]) => self.set(off::RX_VOLTAGE_OFFSET, &[*v]),
            (0x3B, [v]) => self.set(off::DYNAMIC_POWER_KEY, &[*v]),
            (0x0F, a) if a.len() == 8 => {
                self.trim[8..16].copy_from_slice(a);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn set(&mut self, at: usize, bytes: &[u8]) -> Vec<u8> {
        self.info[at..at + bytes.len()].copy_from_slice(bytes);
        Vec::new()
    }

    /// A `22` frame: six header bytes, then ten channels. Channels 0 and 1 sweep the page's
    /// 988..2012 range in opposite directions; the rest rest at mid (1500).
    fn channels(&mut self) -> Vec<u8> {
        self.channel_ticks = self.channel_ticks.wrapping_add(1);
        let phase = (self.channel_ticks % 100) as i32;
        let tri = if phase < 50 { phase } else { 100 - phase }; // 0..=50..=0
        let up = (988 + tri * 1024 / 50) as u16;
        let down = 988 + 2012 - up;
        let mut d = vec![0u8; 6];
        for ch in 0..10 {
            let v = match ch {
                0 => up,
                1 => down,
                _ => 1500u16,
            };
            d.extend_from_slice(&v.to_le_bytes());
        }
        Self::reply(0x22, &d)
    }

    /// A `33` frame with the four sticks swinging between 300 and 3600 and the pot at centre.
    fn adc(&mut self) -> Vec<u8> {
        self.ticks = self.ticks.wrapping_add(1);
        let phase = (self.ticks % 40) as i32;
        let tri = if phase < 20 { phase } else { 40 - phase }; // 0..=20..=0
        let v = (300 + tri * 165) as u16;
        let mut d = Vec::with_capacity(49);
        for _ in 0..4 {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&CENTRE.to_le_bytes());
        d.push(1); // calibrated
        d.extend_from_slice(&[0; 4]); // reverse
        d.extend_from_slice(&[0, 1, 2, 3]); // ADC map
        for _ in 0..5 {
            for w in [3600u16, 300, CENTRE] {
                d.extend_from_slice(&w.to_le_bytes());
            }
        }
        Self::reply(0x33, &d)
    }
}
