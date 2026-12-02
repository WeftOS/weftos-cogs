//! Device-to-host frames: `CMD LEN DATA CRC`, no header, no trailer. `LEN` counts DATA plus the
//! CRC byte, and the CRC covers DATA only.
//!
//! The decoder follows the vendor page: append every byte to one buffer, look for a known
//! response id, read `LEN`, wait for `LEN + 2` bytes, check the CRC, and on a mismatch skip one
//! byte and keep scanning. Skipping one byte (not the whole candidate) means a false candidate
//! cannot swallow a real frame that starts inside it.
//!
//! `LEN` is capped per response id ([`max_len`]): a candidate whose `LEN` is larger than any
//! frame of that id can be is a stray byte and is skipped at once. A stray id byte therefore
//! holds the decoder for at most one frame of that id (at most 84 bytes for every id but `FF`,
//! 191 for `FF`), not the 257 bytes a bare `LEN` allows; at the 1 Hz status rate that is the
//! difference between a frame delayed by a second and one delayed by minutes.

use std::collections::BTreeMap;

use super::command::EncodeError;
use super::crc::crc8;

/// The 15 response ids the spec lists.
pub const KNOWN_IDS: [u8; 15] = [
    0xFF, 0x11, 0x22, 0xEE, 0x44, 0x12, 0x55, 0x33, 0x34, 0x89, 0x9A, 0xAB, 0x67, 0x45, 0x23,
];

/// Smallest `LEN` the spec's response table gives for an id. It describes the typed layouts;
/// the decoder does not use it as a floor, because V2 (`45 01 00`, an empty payload) is a legal
/// frame shorter than the table's minimum for `0x45`. It is the base of the cap, [`max_len`].
pub fn min_len(cmd: u8) -> Option<u8> {
    Some(match cmd {
        0xFF => 173,
        0x11 => 13,
        0x22 | 0xEE => 26,
        0x44 => 53,
        0x12 => 10,
        0x55 | 0x34 => 9,
        0x33 => 50,
        0x89 => 8,
        0x9A => 6,
        0xAB => 66,
        0x67 => 12,
        0x45 => 2,
        0x23 => 3,
        _ => return None,
    })
}

/// Room above the spec's minimum `LEN` that [`max_len`] allows. The spec gives minimums and the
/// layouts' own offsets, not the true lengths (`FF` is at least 175 bytes "and the true length is
/// not stated"), so a frame can be longer than the table. This much is accepted before a `LEN`
/// is called implausible; a radio whose frames run longer than that is not decoded.
pub const LEN_SLACK: u8 = 16;

/// Largest `LEN` the decoder accepts for a response id: the spec's minimum plus [`LEN_SLACK`].
/// `None` for an id that is not a response id.
pub fn max_len(cmd: u8) -> Option<u8> {
    min_len(cmd).map(|m| m + LEN_SLACK)
}

/// A device frame whose CRC checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub cmd: u8,
    pub data: Vec<u8>,
}

/// Build a device frame (the host never sends these; the simulator and the tests do).
pub fn encode_response(cmd: u8, data: &[u8]) -> Result<Vec<u8>, EncodeError> {
    if data.len() > 254 {
        return Err(EncodeError::OutOfRange {
            field: "response data length",
            value: data.len() as i64,
            min: 0,
            max: 254,
        });
    }
    let mut v = Vec::with_capacity(data.len() + 3);
    v.push(cmd);
    v.push(data.len() as u8 + 1);
    v.extend_from_slice(data);
    v.push(crc8(data));
    Ok(v)
}

/// What the decoder threw away, so a caller can say "frames are arriving but failing".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecoderStats {
    pub frames: u64,
    /// Candidates (a known id plus a plausible `LEN`) whose CRC did not match.
    pub crc_errors: u64,
    pub crc_errors_by_cmd: BTreeMap<u8, u64>,
    /// Bytes skipped while looking for a frame start.
    pub skipped_bytes: u64,
}

/// Streaming decoder with a bounded buffer. Bytes are taken in chunks of at most 256, and a
/// frame is at most 257 bytes, so the buffer never holds more than 512 bytes.
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
    stats: DecoderStats,
}

const CHUNK: usize = 256;

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> &DecoderStats {
        &self.stats
    }

    /// Bytes held back waiting for the rest of a frame.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }

    /// Feed received bytes; returns every complete, CRC-valid frame now available.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        for chunk in bytes.chunks(CHUNK) {
            self.buf.extend_from_slice(chunk);
            self.scan(&mut out);
        }
        out
    }

    fn scan(&mut self, out: &mut Vec<Frame>) {
        let mut pos = 0;
        while pos < self.buf.len() {
            let cmd = self.buf[pos];
            if !KNOWN_IDS.contains(&cmd) {
                self.stats.skipped_bytes += 1;
                pos += 1;
                continue;
            }
            let Some(&len) = self.buf.get(pos + 1) else {
                break; // the length byte has not arrived
            };
            if len == 0 || max_len(cmd).is_some_and(|cap| len > cap) {
                // The page rejects LEN = 0 (a frame always carries at least its CRC). A LEN
                // above the cap for this id is a stray id byte, not the start of a frame.
                self.stats.skipped_bytes += 1;
                pos += 1;
                continue;
            }
            let end = pos + usize::from(len) + 2;
            if self.buf.len() < end {
                break; // truncated: wait for more
            }
            let data = &self.buf[pos + 2..end - 1];
            if crc8(data) == self.buf[end - 1] {
                out.push(Frame {
                    cmd,
                    data: data.to_vec(),
                });
                self.stats.frames += 1;
                pos = end;
            } else {
                self.stats.crc_errors += 1;
                *self.stats.crc_errors_by_cmd.entry(cmd).or_default() += 1;
                self.stats.skipped_bytes += 1;
                pos += 1;
            }
        }
        self.buf.drain(..pos);
    }
}
