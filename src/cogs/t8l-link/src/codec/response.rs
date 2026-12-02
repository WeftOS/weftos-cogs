//! Typed views of device frames. Offsets are the spec's, converted to indexes into `data`
//! (frame offset minus 2). A frame shorter than the layout needs is refused, never padded.

use std::fmt;

use serde::Serialize;

use super::decoder::Frame;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    TooShort { cmd: u8, need: usize, got: usize },
    UnknownCommand(u8),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { cmd, need, got } => {
                write!(f, "response {cmd:#04x} needs {need} data bytes, got {got}")
            }
            Self::UnknownCommand(c) => write!(f, "{c:#04x} is not a response id the spec lists"),
        }
    }
}

impl std::error::Error for ParseError {}

fn u16le(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}

fn i16le(d: &[u8], i: usize) -> i16 {
    i16::from_le_bytes([d[i], d[i + 1]])
}

fn u16s<const N: usize>(d: &[u8], at: usize) -> [u16; N] {
    std::array::from_fn(|i| u16le(d, at + 2 * i))
}

fn i16s(d: &[u8], at: usize) -> [i16; 4] {
    std::array::from_fn(|i| i16le(d, at + 2 * i))
}

/// NUL-padded ASCII: up to the first NUL, non-UTF-8 bytes replaced.
fn cstr(d: &[u8]) -> String {
    let end = d.iter().position(|&b| b == 0).unwrap_or(d.len());
    String::from_utf8_lossy(&d[..end]).into_owned()
}

/// `0xFF` device info, T8L layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceInfo {
    pub volume: u8,
    pub serial: String,
    pub elrs_firmware: String,
    pub firmware_version: String,
    pub elrs_name: String,
    pub company: String,
    pub device_name: String,
    pub send_speed: u8,
    pub return_speed: u8,
    pub calibrated: u8,
    pub connect_protocol: u8,
    pub channel_count: u8,
    /// Whether the radio reports a non-zero secret-key byte. The byte itself is never kept or
    /// published: the cog has no use for it and the bus reaches every subscriber.
    pub secret_key_present: bool,
    pub power: u8,
    pub remote_class: u8,
    pub mixed_control: u8,
    /// SA, SB, SC, SD, SE and the sixth byte the page reads but does not use.
    pub key_modes: [u8; 6],
    pub slide_mid_enable: u8,
    pub slide_mid_value: u16,
    pub rx_loss_warning: bool,
    pub low_power_warning: bool,
    pub left_trim_reset: bool,
    pub right_trim_reset: bool,
    pub rx_voltage_warning: bool,
    /// 0.1 V units.
    pub rx_voltage_threshold: u16,
    pub beep_freq_hz: u16,
    /// 0.1 s units.
    pub power_on_time: u8,
    pub rx_voltage_delay_s: u8,
    /// Raw byte; the page does not sign-convert it for the T8L.
    pub rx_voltage_offset: u8,
    pub dynamic_power_key: u8,
}

pub const DEVICE_INFO_DATA_LEN: usize = 172;

/// `0x11` status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub bound: bool,
    /// Raw byte; the page shows `0xFF - v`.
    pub downlink_rssi_raw: u8,
    pub uplink_rssi_raw: u8,
    pub rx_battery_v_raw: u16,
    pub rx_battery_a_raw: u16,
    pub tx_battery_adc: u16,
    pub tx_battery_percent: u8,
}

/// `0x44` channel map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelMap {
    pub map: [u8; 16],
    pub left: [u8; 16],
    pub right: [u8; 16],
    /// Little-endian on this read.
    pub direction: u16,
    pub channel_count: u8,
    pub stick_mode: u8,
}

/// `0x12` trim and centre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrimCentre {
    pub centre: [i16; 4],
    pub trim: [i16; 4],
}

/// `0x33` live ADC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdcLive {
    /// Four sticks and the pot.
    pub adc: [u16; 5],
    pub calibrated: bool,
    pub reverse: [u8; 4],
    pub adc_map: [u8; 4],
    /// Five (max, min, mid) triples.
    pub extremes: [[u16; 3]; 5],
}

/// `0x22` raw and `0xEE` output channels. The six header bytes are not established.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Channels {
    pub header: [u8; 6],
    /// As many of the ten channels as the frame fully contains.
    pub values: Vec<u16>,
}

/// `0x89` rate and expo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RateExpoReply {
    pub channel: u8,
    pub switch: u8,
    pub dir_gear: u8,
    pub rate_left: i8,
    pub rate_right: i8,
    pub expo_left: i8,
    pub expo_right: i8,
}

/// `0x67` link statistics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkStats {
    pub uplink_rssi_ant1: u8,
    pub uplink_rssi_ant2: u8,
    pub uplink_lq: u8,
    pub uplink_snr: i8,
    pub active_antenna: u8,
    pub rf_mode: u8,
    pub tx_power: u8,
    pub downlink_rssi: u8,
    pub downlink_lq: u8,
    pub downlink_snr: i8,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    DeviceInfo(DeviceInfo),
    Status(Status),
    ChannelMap(ChannelMap),
    TrimCentre(TrimCentre),
    CentreAdc([u16; 4]),
    AdcLive(AdcLive),
    Channels {
        output: bool,
        channels: Channels,
    },
    RateExpo(RateExpoReply),
    LinkStats(LinkStats),
    /// `0x45`: false = ELRS firmware present, true = missing.
    ElrsMissing(bool),
    /// An id the spec lists (`0x55`, `0x9A`, `0xAB`, `0x23`) whose layout this codec does not
    /// type. The bytes are handed through untouched.
    Raw {
        cmd: u8,
        data: Vec<u8>,
    },
}

fn need(f: &Frame, n: usize) -> Result<&[u8], ParseError> {
    if f.data.len() >= n {
        Ok(&f.data)
    } else {
        Err(ParseError::TooShort {
            cmd: f.cmd,
            need: n,
            got: f.data.len(),
        })
    }
}

impl Response {
    pub fn parse(f: &Frame) -> Result<Self, ParseError> {
        Ok(match f.cmd {
            0xFF => Self::DeviceInfo(parse_info(need(f, DEVICE_INFO_DATA_LEN)?)),
            0x11 => {
                let d = need(f, 11)?;
                Self::Status(Status {
                    bound: d[0] == 1,
                    downlink_rssi_raw: d[1],
                    uplink_rssi_raw: d[2],
                    rx_battery_v_raw: u16le(d, 3),
                    rx_battery_a_raw: u16le(d, 5),
                    tx_battery_adc: u16le(d, 8),
                    tx_battery_percent: d[10],
                })
            }
            0x44 => {
                let d = need(f, 52)?;
                Self::ChannelMap(ChannelMap {
                    map: d[0..16].try_into().expect("16 bytes"),
                    left: d[16..32].try_into().expect("16 bytes"),
                    right: d[32..48].try_into().expect("16 bytes"),
                    direction: u16le(d, 48),
                    channel_count: d[50],
                    stick_mode: d[51],
                })
            }
            0x12 => {
                let d = need(f, 16)?;
                Self::TrimCentre(TrimCentre {
                    centre: i16s(d, 0),
                    trim: i16s(d, 8),
                })
            }
            0x34 => Self::CentreAdc(u16s::<4>(need(f, 8)?, 0)),
            0x33 => {
                let d = need(f, 49)?;
                let tri: [[u16; 3]; 5] = std::array::from_fn(|i| u16s::<3>(d, 19 + 6 * i));
                Self::AdcLive(AdcLive {
                    adc: u16s::<5>(d, 0),
                    calibrated: d[10] != 0,
                    reverse: d[11..15].try_into().expect("4 bytes"),
                    adc_map: d[15..19].try_into().expect("4 bytes"),
                    extremes: tri,
                })
            }
            0x22 | 0xEE => {
                let d = need(f, 8)?;
                let values = d[6..]
                    .chunks_exact(2)
                    .take(10)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Self::Channels {
                    output: f.cmd == 0xEE,
                    channels: Channels {
                        header: d[0..6].try_into().expect("6 bytes"),
                        values,
                    },
                }
            }
            0x89 => {
                let d = need(f, 7)?;
                Self::RateExpo(RateExpoReply {
                    channel: d[0],
                    switch: d[1],
                    dir_gear: d[2],
                    rate_left: d[3] as i8,
                    rate_right: d[4] as i8,
                    expo_left: d[5] as i8,
                    expo_right: d[6] as i8,
                })
            }
            0x67 => {
                let d = need(f, 11)?;
                Self::LinkStats(LinkStats {
                    uplink_rssi_ant1: d[0],
                    uplink_rssi_ant2: d[1],
                    uplink_lq: d[2],
                    uplink_snr: d[3] as i8,
                    active_antenna: d[4],
                    rf_mode: d[5],
                    tx_power: d[6],
                    downlink_rssi: d[7],
                    downlink_lq: d[8],
                    downlink_snr: d[9] as i8,
                    connected: d[10] == 1,
                })
            }
            0x45 => Self::ElrsMissing(need(f, 1)?[0] == 1),
            0x55 | 0x9A | 0xAB | 0x23 => Self::Raw {
                cmd: f.cmd,
                data: f.data.clone(),
            },
            other => return Err(ParseError::UnknownCommand(other)),
        })
    }
}

fn parse_info(d: &[u8]) -> DeviceInfo {
    DeviceInfo {
        volume: d[0],
        serial: cstr(&d[1..21]),
        elrs_firmware: cstr(&d[21..41]),
        firmware_version: cstr(&d[41..51]),
        elrs_name: cstr(&d[51..101]),
        company: cstr(&d[101..121]),
        device_name: cstr(&d[121..141]),
        send_speed: d[141],
        return_speed: d[142],
        calibrated: d[143],
        connect_protocol: d[144],
        channel_count: d[145],
        secret_key_present: d[146] != 0,
        power: d[147],
        remote_class: d[148],
        mixed_control: d[149],
        key_modes: d[150..156].try_into().expect("6 bytes"),
        slide_mid_enable: d[156],
        slide_mid_value: u16le(d, 157),
        rx_loss_warning: d[159] != 0,
        low_power_warning: d[160] != 0,
        left_trim_reset: d[161] != 0,
        right_trim_reset: d[162] != 0,
        rx_voltage_warning: d[163] != 0,
        rx_voltage_threshold: u16le(d, 164),
        beep_freq_hz: u16le(d, 166),
        power_on_time: d[168],
        rx_voltage_delay_s: d[169],
        rx_voltage_offset: d[170],
        dynamic_power_key: d[171],
    }
}

/// Data offsets (index into `data` of a `0xFF` frame) of the fields the cog can write, used by
/// the simulator to apply a write and by the verifier tests.
pub mod info_offset {
    pub const VOLUME: usize = 0;
    pub const KEY_MODES: usize = 150;
    pub const RX_LOSS_WARNING: usize = 159;
    pub const LOW_POWER_WARNING: usize = 160;
    pub const POWER_ON_TIME: usize = 168;
    pub const RX_VOLTAGE_DELAY: usize = 169;
    pub const RX_VOLTAGE_OFFSET: usize = 170;
    pub const DYNAMIC_POWER_KEY: usize = 171;
}
