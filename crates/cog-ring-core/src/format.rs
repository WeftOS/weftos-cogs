//! On-disk format of a slot: a 64-byte header and a run of hashed records.
//!
//! The layout is the seed-store ring's (`WRING002`), with SHA-256 as the record hash:
//!
//! ```text
//! slot header (64 B): magic "WRING002", generation u64 LE, rest zero
//! record:             magic u32 LE, len u32 LE, generation u64 LE, sha256 [32], data, pad to 8
//! ```
//!
//! A record is valid only if its generation equals the slot header's and its data hashes to
//! its hash, so bytes left from an earlier use of the slot are never read back as records.

use sha2::{Digest, Sha256};

use crate::storage::{FileId, Storage};

/// Magic at the start of a slot header.
pub(crate) const SLOT_MAGIC: &[u8; 8] = b"WRING002";
/// Magic at the start of each record.
pub(crate) const REC_MAGIC: u32 = 0x5245_4331;
/// Bytes of the slot header.
pub const SLOT_HEADER: u64 = 64;
/// Bytes of a record header: magic, len, generation, hash.
pub const RECORD_HEADER: u64 = 48;

/// Rounds `n` up to a multiple of 8.
pub(crate) const fn pad8(n: u64) -> u64 {
    (n + 7) & !7
}

/// Bytes a record with `len` bytes of data takes in a slot.
pub const fn record_bytes(len: u64) -> u64 {
    RECORD_HEADER + pad8(len)
}

/// SHA-256 of `data`.
pub(crate) fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// The encoded record for `data` in a slot of generation `generation`.
pub(crate) fn encode_record(generation: u64, data: &[u8]) -> Vec<u8> {
    let len = u32::try_from(data.len()).expect("caller bounds data by the slot size");
    let total = record_bytes(u64::from(len));
    let mut b = Vec::with_capacity(usize::try_from(total).expect("record fits in memory"));
    b.extend_from_slice(&REC_MAGIC.to_le_bytes());
    b.extend_from_slice(&len.to_le_bytes());
    b.extend_from_slice(&generation.to_le_bytes());
    b.extend_from_slice(&digest(data));
    b.extend_from_slice(data);
    b.resize(usize::try_from(total).expect("record fits in memory"), 0);
    b
}

/// The slot header for `generation`; generation 0 is a retired (free) slot.
pub(crate) fn slot_header(generation: u64) -> [u8; SLOT_HEADER as usize] {
    let mut h = [0u8; SLOT_HEADER as usize];
    h[..8].copy_from_slice(SLOT_MAGIC);
    h[8..16].copy_from_slice(&generation.to_le_bytes());
    h
}

/// One valid record found in a slot: where its data starts and how long it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) data_off: u64,
    pub(crate) len: u32,
}

/// What a scan of one slot found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// Header generation; 0 when the header is missing or retired.
    pub(crate) generation: u64,
    /// Valid records in order.
    pub(crate) records: Vec<Found>,
    /// Offset just past the last valid record.
    pub(crate) end: u64,
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().expect("4-byte slice"))
}

fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b.try_into().expect("8-byte slice"))
}

/// Reads the valid records of a slot. The scan stops at the first record whose magic,
/// generation, length or hash does not check out: that is a torn tail or stale bytes.
pub(crate) fn scan_slot<S: Storage>(st: &S, id: FileId, slot_bytes: u64) -> std::io::Result<Scan> {
    let mut h = [0u8; SLOT_HEADER as usize];
    st.read_at(id, &mut h, 0)?;
    let generation = le_u64(&h[8..16]);
    if &h[..8] != SLOT_MAGIC || generation == 0 {
        return Ok(Scan {
            generation: 0,
            records: Vec::new(),
            end: SLOT_HEADER,
        });
    }
    let mut records = Vec::new();
    let mut off = SLOT_HEADER;
    let mut rh = [0u8; RECORD_HEADER as usize];
    while off + RECORD_HEADER <= slot_bytes {
        st.read_at(id, &mut rh, off)?;
        let len = le_u32(&rh[4..8]);
        if le_u32(&rh[0..4]) != REC_MAGIC
            || le_u64(&rh[8..16]) != generation
            || off + record_bytes(u64::from(len)) > slot_bytes
        {
            break;
        }
        let mut data = vec![0u8; len as usize];
        st.read_at(id, &mut data, off + RECORD_HEADER)?;
        if digest(&data)[..] != rh[16..48] {
            break;
        }
        records.push(Found {
            data_off: off + RECORD_HEADER,
            len,
        });
        off += record_bytes(u64::from(len));
    }
    Ok(Scan {
        generation,
        records,
        end: off,
    })
}

/// Reads and re-verifies the record whose data starts at `data_off`.
/// Returns `None` when the bytes there are no longer that record (the slot was reused).
pub(crate) fn read_record<S: Storage>(
    st: &S,
    id: FileId,
    generation: u64,
    data_off: u64,
    len: u32,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut rh = [0u8; RECORD_HEADER as usize];
    st.read_at(id, &mut rh, data_off - RECORD_HEADER)?;
    if le_u32(&rh[0..4]) != REC_MAGIC
        || le_u32(&rh[4..8]) != len
        || le_u64(&rh[8..16]) != generation
    {
        return Ok(None);
    }
    let mut data = vec![0u8; len as usize];
    st.read_at(id, &mut data, data_off)?;
    if digest(&data)[..] != rh[16..48] {
        return Ok(None);
    }
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_is_padded_to_eight() {
        for len in 0..20u64 {
            assert_eq!(record_bytes(len) % 8, 0, "len {len}");
            assert!(record_bytes(len) >= RECORD_HEADER + len);
        }
        assert_eq!(encode_record(3, b"abc").len() as u64, record_bytes(3));
    }

    #[test]
    fn header_round_trip() {
        let h = slot_header(42);
        assert_eq!(&h[..8], SLOT_MAGIC);
        assert_eq!(le_u64(&h[8..16]), 42);
    }
}
