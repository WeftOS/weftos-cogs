//! Host-to-device frames. Only commands the protocol spec establishes are typed; anything
//! else goes through [`Command::Raw`].
//!
//! [`Command`] is crate-private on purpose. Its write variants encode whatever they are given
//! once the argument ranges hold, so the only way to reach them is the session, which refuses
//! writes before the radio has identified itself and builds each one from a validated JSON
//! command. A caller outside the crate cannot make a write frame.
//!
//! Two shapes (spec "Frame layout"): `A5 55 CMD ARGS 0D 0A` (A) and the CRC-carrying
//! `A5 55 0C LEN PAYLOAD CRC 0D 0A` (B). The `A5 33` Lua-parameter frame that bind needs is not
//! encoded: the cog cannot yet find the Bind parameter by name (see the ADR), so it must never
//! write one.

use std::fmt;

use super::crc::crc8;

pub const SYNC: [u8; 2] = [0xA5, 0x55];
pub const TRAILER: [u8; 2] = [0x0D, 0x0A];

/// Why a command could not be encoded. Every refusal names the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    OutOfRange {
        field: &'static str,
        value: i64,
        min: i64,
        max: i64,
    },
    /// A key-mode value the spec does not label (it labels 1, 2, 3, 4 and 6).
    UnknownKeyMode(u8),
    /// `Raw` with a command id that has a typed or length-prefixed form, or too many bytes.
    BadRaw(&'static str),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange {
                field,
                value,
                min,
                max,
            } => write!(f, "{field} {value} is outside {min}..={max}"),
            Self::UnknownKeyMode(v) => write!(f, "key mode {v} is not one of 1, 2, 3, 4, 6"),
            Self::BadRaw(why) => write!(f, "raw frame refused: {why}"),
        }
    }
}

impl std::error::Error for EncodeError {}

fn range(field: &'static str, value: i64, min: i64, max: i64) -> Result<(), EncodeError> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(EncodeError::OutOfRange {
            field,
            value,
            min,
            max,
        })
    }
}

/// One stick's calibration: ADC max, min and centre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickCal {
    pub max: u16,
    pub min: u16,
    pub centre: u16,
}

/// `0x0A` payload: four sticks, then the 4-byte pot tail. The tail is copied exactly as the
/// vendor page writes it (`00 10 00 08`); its field meaning is not established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calibration {
    pub sticks: [StickCal; 4],
}

pub const CALIBRATION_TAIL: [u8; 4] = [0x00, 0x10, 0x00, 0x08];

/// `0x0C` channel configuration. The direction word goes out big-endian, as the page builds
/// it; whether the firmware agrees is not established (the `0x44` read is little-endian).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelConfig {
    pub map: [u8; 16],
    pub direction: u16,
    pub left: [u8; 16],
    pub right: [u8; 16],
    pub stick_mode: u8,
}

/// `0x2C` rate and expo for one channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateExpo {
    pub channel: u8,
    pub switch_channel: u8,
    pub dir_gear: u8,
    pub rate_left: i8,
    pub rate_right: i8,
    pub expo_left: i8,
    pub expo_right: i8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "typed from the spec; the session (and the tests) reach only some of them, and which differs by build"
)]
pub(crate) enum Command {
    // Reads. The response id each one waits for is in [`Command::expects`].
    ReadStatus,
    ReadChannels,
    ReadAdc,
    ReadChannelMap,
    ReadOutputChannels,
    ReadDeviceInfo,
    ReadTrimCentre,
    ReadCentreAdc,
    ReadRateExpo {
        channel: u8,
    },
    LinkScan,
    // Writes.
    WriteTrims([i16; 4]),
    WriteCentres([i16; 4]),
    WriteCalibration(Calibration),
    WriteChannelConfig(ChannelConfig),
    WriteRateExpo(RateExpo),
    SetVolume(u8),
    SetStickMode(u8),
    /// SA, SB, SC, SD, SE. The frame appends the hard-coded `07` the page sends.
    SetKeyModes([u8; 5]),
    SetRxLossWarning(bool),
    SetLowPowerWarning(bool),
    SetPowerOnTime(u8),
    SetRxVoltageWarningDelay(u8),
    SetRxVoltageOffset(i8),
    SetDynamicPowerKey(u8),
    /// `A5 55 cmd args 0D 0A` for a command the spec does not establish. Not reachable from
    /// the cog's JSON interface.
    Raw {
        cmd: u8,
        args: Vec<u8>,
    },
}

pub const MAX_RAW_ARGS: usize = 64;

fn frame_a(cmd: u8, args: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + args.len());
    v.extend_from_slice(&SYNC);
    v.push(cmd);
    v.extend_from_slice(args);
    v.extend_from_slice(&TRAILER);
    v
}

fn i16s(values: &[i16; 4]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Wire value of a centre offset given as a whole percent, -100..=100: `round(p * 512 / 100)`.
pub fn centre_from_percent(percent: i8) -> Result<i16, EncodeError> {
    range("centre percent", i64::from(percent), -100, 100)?;
    Ok((f64::from(percent) * 512.0 / 100.0).round() as i16)
}

impl Command {
    /// The device response this command waits for, where the spec names or infers one.
    pub fn expects(&self) -> Option<u8> {
        match self {
            Self::ReadStatus => Some(0x11),
            Self::ReadChannels => Some(0x22),
            Self::ReadAdc => Some(0x33),
            Self::ReadChannelMap => Some(0x44),
            Self::ReadOutputChannels => Some(0xEE),
            Self::ReadDeviceInfo => Some(0xFF),
            Self::ReadTrimCentre => Some(0x12),
            Self::ReadCentreAdc => Some(0x34),
            Self::ReadRateExpo { .. } => Some(0x89),
            _ => None,
        }
    }

    /// The exact bytes to write, as one frame.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        Ok(match self {
            Self::ReadStatus => frame_a(0x01, &[]),
            Self::ReadChannels => frame_a(0x02, &[]),
            Self::ReadAdc => frame_a(0x04, &[]),
            Self::ReadChannelMap => frame_a(0x0D, &[0x00, 0x00]),
            Self::ReadOutputChannels => frame_a(0x1B, &[]),
            Self::ReadDeviceInfo => frame_a(0x1D, &[]),
            Self::ReadTrimCentre => frame_a(0x1F, &[]),
            Self::ReadCentreAdc => frame_a(0x22, &[0x04]),
            Self::ReadRateExpo { channel } => frame_a(0x2D, &[*channel]),
            Self::LinkScan => frame_a(0x26, &[]),
            Self::WriteTrims(t) => frame_a(0x0F, &i16s(t)),
            Self::WriteCentres(c) => frame_a(0x1A, &i16s(c)),
            Self::WriteCalibration(c) => frame_a(0x0A, &calibration_bytes(c)),
            Self::WriteChannelConfig(c) => channel_config_frame(c)?,
            Self::WriteRateExpo(r) => {
                range("rate/expo channel", i64::from(r.channel), 1, 4)?;
                range("rate/expo dir_gear", i64::from(r.dir_gear), 1, 3)?;
                for (field, v) in [
                    ("rate_left", r.rate_left),
                    ("rate_right", r.rate_right),
                    ("expo_left", r.expo_left),
                    ("expo_right", r.expo_right),
                ] {
                    range(field, i64::from(v), -100, 100)?;
                }
                frame_a(
                    0x2C,
                    &[
                        r.channel,
                        r.switch_channel,
                        r.dir_gear,
                        r.rate_left as u8,
                        r.rate_right as u8,
                        r.expo_left as u8,
                        r.expo_right as u8,
                    ],
                )
            }
            Self::SetVolume(v) => {
                range("volume", i64::from(*v), 0, 25)?;
                frame_a(0x19, &[*v])
            }
            Self::SetStickMode(v) => {
                range("stick_mode", i64::from(*v), 1, 4)?;
                frame_a(0x10, &[*v])
            }
            Self::SetKeyModes(k) => {
                if let Some(bad) = k.iter().find(|v| !matches!(v, 1..=4 | 6)) {
                    return Err(EncodeError::UnknownKeyMode(*bad));
                }
                frame_a(0x21, &[k[0], k[1], k[2], k[3], k[4], 0x07])
            }
            Self::SetRxLossWarning(on) => frame_a(0x25, &[u8::from(*on)]),
            Self::SetLowPowerWarning(on) => frame_a(0x27, &[u8::from(*on)]),
            Self::SetPowerOnTime(v) => frame_a(0x37, &[*v]),
            Self::SetRxVoltageWarningDelay(v) => frame_a(0x38, &[*v]),
            Self::SetRxVoltageOffset(v) => frame_a(0x3A, &[*v as u8]),
            Self::SetDynamicPowerKey(v) => {
                range("dynamic_power_key", i64::from(*v), 0, 6)?;
                frame_a(0x3B, &[*v])
            }
            Self::Raw { cmd, args } => {
                if *cmd == 0x0C {
                    return Err(EncodeError::BadRaw(
                        "0x0C is length-prefixed; use WriteChannelConfig",
                    ));
                }
                if args.len() > MAX_RAW_ARGS {
                    return Err(EncodeError::BadRaw("more than 64 argument bytes"));
                }
                frame_a(*cmd, args)
            }
        })
    }
}

fn calibration_bytes(c: &Calibration) -> Vec<u8> {
    let mut v = Vec::with_capacity(28);
    for s in &c.sticks {
        v.extend_from_slice(&s.max.to_le_bytes());
        v.extend_from_slice(&s.min.to_le_bytes());
        v.extend_from_slice(&s.centre.to_le_bytes());
    }
    v.extend_from_slice(&CALIBRATION_TAIL);
    v
}

/// Shape B: `A5 55 0C 34 <51 payload> <crc> 0D 0A`, CRC over the LEN byte plus the payload.
fn channel_config_frame(c: &ChannelConfig) -> Result<Vec<u8>, EncodeError> {
    range("stick_mode", i64::from(c.stick_mode), 1, 4)?;
    let mut body = Vec::with_capacity(52);
    body.push(52);
    body.extend_from_slice(&c.map);
    body.extend_from_slice(&c.direction.to_be_bytes());
    body.extend_from_slice(&c.left);
    body.extend_from_slice(&c.right);
    body.push(c.stick_mode);
    let crc = crc8(&body);
    let mut v = Vec::with_capacity(58);
    v.extend_from_slice(&SYNC);
    v.push(0x0C);
    v.extend_from_slice(&body);
    v.push(crc);
    v.extend_from_slice(&TRAILER);
    Ok(v)
}
