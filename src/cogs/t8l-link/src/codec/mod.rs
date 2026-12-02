//! The T8L wire codec. Pure: bytes in, typed values out, no I/O and no clock.

pub mod command;
pub mod crc;
pub mod decoder;
pub mod response;

#[cfg(test)]
mod tests;

pub(crate) use command::Command;
pub use command::{
    centre_from_percent, Calibration, ChannelConfig, EncodeError, RateExpo, StickCal,
};
pub use crc::crc8;
pub use decoder::{encode_response, Decoder, DecoderStats, Frame};
pub use response::{
    AdcLive, ChannelMap, Channels, DeviceInfo, LinkStats, ParseError, RateExpoReply, Response,
    Status, TrimCentre,
};
