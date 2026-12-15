//! The durable "published up to" cursor.
//!
//! Two files, `cursor.a` and `cursor.b` ([`FileId::Cursor`] 0 and 1), hold alternate copies. Each write goes to the copy
//! that is not the newest valid one and is fsynced before the call returns, so a write torn
//! by a crash leaves the previous copy intact. A copy is valid when its magic and SHA-256
//! check out; on open the valid copy with the higher counter wins.
//!
//! Copy layout: magic `WCURSOR1`, counter u64, position u64, topic count u32, then per
//! topic: name length u16, name, last seq u64; then SHA-256 of everything before it.

use std::collections::BTreeMap;

use crate::error::RingError;
use crate::format::digest;
use crate::hook::hook;
use crate::storage::{FileId, Storage};

const MAGIC: &[u8; 8] = b"WCURSOR1";

/// What a cursor copy records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CursorState {
    /// Every entry at or below this position is published.
    pub(crate) pos: u64,
    /// Last seq handed out (or accepted) per topic.
    pub(crate) topics: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub(crate) struct CursorFile {
    /// Index of the newest valid copy, or `None` before the first write.
    newest: Option<usize>,
    counter: u64,
}

fn encode(counter: u64, st: &CursorState) -> Vec<u8> {
    let mut b = Vec::with_capacity(64 + st.topics.len() * 32);
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&counter.to_le_bytes());
    b.extend_from_slice(&st.pos.to_le_bytes());
    let n = u32::try_from(st.topics.len()).expect("topic count fits in u32");
    b.extend_from_slice(&n.to_le_bytes());
    for (name, seq) in &st.topics {
        let len = u16::try_from(name.len()).expect("topic names are bounded by MAX_TOPIC");
        b.extend_from_slice(&len.to_le_bytes());
        b.extend_from_slice(name.as_bytes());
        b.extend_from_slice(&seq.to_le_bytes());
    }
    let h = digest(&b);
    b.extend_from_slice(&h);
    b
}

/// A cursor parser over a byte slice that fails closed on any short read.
struct Reader<'b> {
    b: &'b [u8],
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.b.len() < n {
            return None;
        }
        let (h, t) = self.b.split_at(n);
        self.b = t;
        Some(h)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

fn decode(b: &[u8]) -> Option<(u64, CursorState)> {
    if b.len() < 32 + 28 {
        return None;
    }
    let (body, hash) = b.split_at(b.len() - 32);
    if digest(body)[..] != *hash {
        return None;
    }
    let mut r = Reader { b: body };
    if r.take(8)? != MAGIC {
        return None;
    }
    let counter = r.u64()?;
    let pos = r.u64()?;
    let n = r.u32()?;
    let mut topics = BTreeMap::new();
    for _ in 0..n {
        let len = usize::from(r.u16()?);
        let name = std::str::from_utf8(r.take(len)?).ok()?.to_owned();
        topics.insert(name, r.u64()?);
    }
    if !r.b.is_empty() {
        return None;
    }
    Some((counter, CursorState { pos, topics }))
}

/// A cursor copy larger than this is corrupt (topic names are bounded, so even a million
/// topics stay far below it); it is treated as invalid instead of being read into memory.
const MAX_COPY: u64 = 64 << 20;

fn read_all<S: Storage>(store: &mut S, id: FileId) -> std::io::Result<Vec<u8>> {
    let len = store.open(id)?;
    if len > MAX_COPY {
        return Ok(Vec::new());
    }
    let mut b = vec![0u8; usize::try_from(len).expect("bounded by MAX_COPY")];
    store.read_at(id, &mut b, 0)?;
    Ok(b)
}

impl CursorFile {
    /// Opens both copies and returns the newest valid state (the zero state if neither is).
    pub(crate) fn open<S: Storage>(store: &mut S) -> Result<(Self, CursorState), RingError> {
        let mut best: Option<(usize, u64, CursorState)> = None;
        for i in 0..2u8 {
            if let Some((counter, st)) = decode(&read_all(store, FileId::Cursor(i))?)
                && best.as_ref().is_none_or(|(_, c, _)| counter > *c)
            {
                best = Some((usize::from(i), counter, st));
            }
        }
        let (newest, counter, st) = match best {
            Some((i, c, st)) => (Some(i), c, st),
            None => (None, 0, CursorState::default()),
        };
        Ok((Self { newest, counter }, st))
    }

    /// Writes `st` durably to the older copy.
    pub(crate) fn store<S: Storage>(
        &mut self,
        store: &mut S,
        st: &CursorState,
    ) -> Result<(), RingError> {
        let target = match self.newest {
            Some(0) => 1,
            _ => 0,
        };
        let counter = self.counter + 1;
        let bytes = encode(counter, st);
        let id = FileId::Cursor(target as u8);
        store.set_len(id, 0)?;
        store.write_at(id, &bytes, 0)?;
        hook("cursor-written");
        store.sync(id)?;
        self.newest = Some(target);
        self.counter = counter;
        hook("cursor-synced");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MemoryStorage;

    fn state(pos: u64) -> CursorState {
        let mut topics = BTreeMap::new();
        topics.insert("fleet.state/amr-1".to_owned(), pos * 2);
        topics.insert("fleet.state/amr-2".to_owned(), 7);
        CursorState { pos, topics }
    }

    #[test]
    fn round_trip_and_newest_wins() {
        let mut m = MemoryStorage::new();
        let (mut c, st) = CursorFile::open(&mut m).expect("open");
        assert_eq!(st, CursorState::default());
        c.store(&mut m, &state(5)).expect("store 5");
        c.store(&mut m, &state(9)).expect("store 9");
        let (_, st) = CursorFile::open(&mut m).expect("reopen");
        assert_eq!(st, state(9));
    }

    #[test]
    fn torn_newest_copy_falls_back_to_the_older() {
        let mut m = MemoryStorage::new();
        let (mut c, _) = CursorFile::open(&mut m).expect("open");
        c.store(&mut m, &state(5)).expect("store 5"); // cursor.a
        c.store(&mut m, &state(9)).expect("store 9"); // cursor.b
        // Tear cursor.b: flip a byte in the middle.
        let mut b = [0u8; 1];
        m.read_at(FileId::Cursor(1), &mut b, 20).expect("read b");
        m.write_at(FileId::Cursor(1), &[b[0] ^ 0xff], 20)
            .expect("write b");
        let (mut c, st) = CursorFile::open(&mut m).expect("reopen");
        assert_eq!(
            st,
            state(5),
            "the older intact copy wins over a torn newer one"
        );
        // The next store must not overwrite the surviving copy.
        c.store(&mut m, &state(11)).expect("store 11");
        let (_, st) = CursorFile::open(&mut m).expect("reopen 2");
        assert_eq!(st, state(11));
    }

    #[test]
    fn truncated_copy_is_invalid() {
        let b = encode(3, &state(4));
        for cut in [0, 10, b.len() - 1] {
            assert!(decode(&b[..cut]).is_none(), "cut at {cut}");
        }
        assert_eq!(decode(&b).map(|(c, s)| (c, s.pos)), Some((3, 4)));
    }
}
