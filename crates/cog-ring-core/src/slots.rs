//! The ring core: preallocated slot files, append, group fsync and retirement.
//!
//! A ring is `slots` files of `slot_bytes` each, written with real zeros at creation so a
//! later write never extends a file. The files live in a [`Storage`]. One slot is open for
//! appends at a time; when the next record does not fit, the open slot is fsynced and
//! sealed and the next free slot opens with a fresh generation. A slot is reused only
//! after [`SlotRing::retire`] rewrote and fsynced its header, so nothing in it can be read
//! back afterwards. The rewritten header keeps the slot's last generation so that a number
//! is never handed out twice, even across restarts.
//!
//! Sealing fsyncs the slot before the next one opens, so after a crash a later slot holds
//! records only if every earlier slot's records are intact: recovered records form a
//! prefix of what was appended, never a run with holes.

use crate::error::RingError;
use crate::format::{
    RECORD_HEADER, SLOT_HEADER, encode_record, read_record, record_bytes, retired_header,
    scan_slot, slot_header,
};
use crate::storage::{FileId, Storage};

/// Sizes of a ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingConfig {
    /// Number of slot files; at least 2.
    pub slots: usize,
    /// Bytes per slot file; at least 4 KiB, a multiple of 8.
    pub slot_bytes: u64,
}

impl RingConfig {
    /// The defaults: 8 slots of 1 MiB.
    pub const fn new() -> Self {
        Self {
            slots: 8,
            slot_bytes: 1 << 20,
        }
    }

    /// Bytes the ring occupies on disk: `slots × slot_bytes`.
    pub const fn capacity(&self) -> u64 {
        self.slots as u64 * self.slot_bytes
    }

    fn validate(&self) -> Result<(), RingError> {
        if self.slots < 2 {
            return Err(RingError::Config("a ring needs at least 2 slots"));
        }
        if self.slot_bytes < 4096 || !self.slot_bytes.is_multiple_of(8) {
            return Err(RingError::Config(
                "slot_bytes must be at least 4096 and a multiple of 8",
            ));
        }
        if self.slot_bytes > u64::from(u32::MAX) {
            return Err(RingError::Config("slot_bytes must fit in 32 bits"));
        }
        Ok(())
    }
}

impl Default for RingConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a record's data lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecordLoc {
    /// Slot index.
    pub slot: usize,
    /// Generation of the slot when the record was written.
    pub generation: u64,
    /// Offset of the record's data in the slot file.
    pub data_off: u64,
    /// Data length.
    pub len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Free,
    Open,
    Sealed,
}

#[derive(Debug)]
struct Slot {
    state: SlotState,
    generation: u64,
    used: u64,
    dirty: bool,
}

/// A ring of preallocated slot files. Single writer; not thread-safe by itself.
#[derive(Debug)]
pub struct SlotRing<S> {
    store: S,
    cfg: RingConfig,
    slots: Vec<Slot>,
    current: Option<usize>,
    next_generation: u64,
    poisoned: bool,
    fsyncs: u64,
}

fn fill_zeros<S: Storage>(st: &mut S, id: FileId, from: u64, bytes: u64) -> std::io::Result<()> {
    let zeros = vec![0u8; 1 << 16];
    let mut off = from;
    while off < bytes {
        let n = (zeros.len() as u64).min(bytes - off);
        st.write_at(id, &zeros[..n as usize], off)?;
        off += n;
    }
    Ok(())
}

#[cfg(unix)]
impl SlotRing<crate::storage::FileStorage> {
    /// [`with_storage`](SlotRing::with_storage) on the files of directory `dir`.
    ///
    /// # Errors
    ///
    /// As [`with_storage`](SlotRing::with_storage), or when `dir` cannot be created.
    pub fn open(
        dir: impl AsRef<std::path::Path>,
        cfg: RingConfig,
    ) -> Result<(Self, Vec<RecordLoc>), RingError> {
        Self::with_storage(crate::storage::FileStorage::new(dir)?, cfg)
    }
}

impl<S: Storage> SlotRing<S> {
    /// Opens (creating if needed) the ring in `store` and returns it with every valid
    /// record found, ordered by (generation, offset): the order they were appended.
    ///
    /// Slots that hold valid records are sealed; appends go to a fresh slot.
    ///
    /// # Errors
    ///
    /// [`RingError::Config`] for unusable sizes, [`RingError::Io`] for storage failures.
    pub fn with_storage(
        mut store: S,
        cfg: RingConfig,
    ) -> Result<(Self, Vec<RecordLoc>), RingError> {
        cfg.validate()?;
        let mut created = false;
        let mut slots = Vec::with_capacity(cfg.slots);
        let mut found: Vec<RecordLoc> = Vec::new();
        let mut max_generation = 0;
        for i in 0..cfg.slots {
            let id = FileId::Slot(i);
            let len = store.open(id)?;
            if len != cfg.slot_bytes {
                if len > cfg.slot_bytes {
                    return Err(RingError::Config(
                        "slot files are larger than slot_bytes; open with the original config",
                    ));
                }
                fill_zeros(&mut store, id, len, cfg.slot_bytes)?;
                store.sync(id)?;
                created = true;
            }
            let scan = scan_slot(&store, id, cfg.slot_bytes)?;
            max_generation = max_generation
                .max(scan.generation)
                .max(scan.retired_generation);
            let mut slot = Slot {
                state: SlotState::Free,
                generation: 0,
                used: SLOT_HEADER,
                dirty: false,
            };
            if !scan.records.is_empty() {
                slot.state = SlotState::Sealed;
                slot.generation = scan.generation;
                slot.used = scan.end;
                found.extend(scan.records.iter().map(|r| RecordLoc {
                    slot: i,
                    generation: scan.generation,
                    data_off: r.data_off,
                    len: r.len,
                }));
            }
            slots.push(slot);
        }
        if created {
            store.sync_created()?;
        }
        found.sort_by_key(|r| (r.generation, r.data_off));
        let ring = Self {
            store,
            cfg,
            slots,
            current: None,
            next_generation: max_generation + 1,
            poisoned: false,
            fsyncs: 0,
        };
        Ok((ring, found))
    }

    /// The ring's sizes.
    pub fn config(&self) -> RingConfig {
        self.cfg
    }

    /// The storage holding the slot files.
    pub fn storage(&self) -> &S {
        &self.store
    }

    pub(crate) fn storage_mut(&mut self) -> &mut S {
        &mut self.store
    }

    /// Whether a record of `len` data bytes fits the open slot or a free one.
    pub fn has_room(&self, len: u64) -> bool {
        let need = record_bytes(len);
        if let Some(c) = self.current
            && self.slots[c].used + need <= self.cfg.slot_bytes
        {
            return true;
        }
        self.slots.iter().any(|s| s.state == SlotState::Free)
    }

    /// Appends one record. It is written but not durable until [`sync`](Self::sync).
    ///
    /// # Errors
    ///
    /// [`RingError::Full`] when the open slot is full and no slot is free,
    /// [`RingError::TooLarge`] when the record cannot fit an empty slot,
    /// [`RingError::Poisoned`] after a failed fsync, [`RingError::Io`] on a write failure.
    pub fn append(&mut self, data: &[u8]) -> Result<RecordLoc, RingError> {
        if self.poisoned {
            return Err(RingError::Poisoned);
        }
        let need = record_bytes(data.len() as u64);
        if SLOT_HEADER + need > self.cfg.slot_bytes {
            return Err(RingError::TooLarge {
                len: need,
                slot_bytes: self.cfg.slot_bytes,
            });
        }
        if let Some(c) = self.current
            && self.slots[c].used + need > self.cfg.slot_bytes
        {
            self.seal_current()?;
        }
        let c = match self.current {
            Some(c) => c,
            None => self.open_free_slot()?,
        };
        let slot = &mut self.slots[c];
        let off = slot.used;
        self.store
            .write_at(FileId::Slot(c), &encode_record(slot.generation, data), off)?;
        slot.used = off + need;
        slot.dirty = true;
        Ok(RecordLoc {
            slot: c,
            generation: slot.generation,
            data_off: off + crate::format::RECORD_HEADER,
            len: u32::try_from(data.len()).expect("bounded by slot_bytes above"),
        })
    }

    fn open_free_slot(&mut self) -> Result<usize, RingError> {
        let i = self
            .slots
            .iter()
            .position(|s| s.state == SlotState::Free)
            .ok_or(RingError::Full)?;
        let generation = self.next_generation;
        self.next_generation += 1;
        self.store
            .write_at(FileId::Slot(i), &slot_header(generation), 0)?;
        let slot = &mut self.slots[i];
        slot.state = SlotState::Open;
        slot.generation = generation;
        slot.used = SLOT_HEADER;
        slot.dirty = true;
        self.current = Some(i);
        // Make the header durable before any record follows it. A record that survives a
        // crash then always sits under the header it was written for, and the generation
        // is on disk before another open can count past it.
        self.sync_slot(i)?;
        Ok(i)
    }

    /// Seals the open slot, fsyncing it first so later slots never outlive its records.
    fn seal_current(&mut self) -> Result<(), RingError> {
        if let Some(c) = self.current.take() {
            self.sync_slot(c)?;
            self.slots[c].state = SlotState::Sealed;
        }
        Ok(())
    }

    fn sync_slot(&mut self, i: usize) -> Result<(), RingError> {
        if !self.slots[i].dirty {
            return Ok(());
        }
        self.fsyncs += 1;
        if let Err(e) = self.store.sync(FileId::Slot(i)) {
            self.poisoned = true;
            return Err(e.into());
        }
        self.slots[i].dirty = false;
        Ok(())
    }

    /// Group commit: one fsync per slot written since the last sync makes every record
    /// appended so far durable.
    ///
    /// # Errors
    ///
    /// [`RingError::Io`] when an fsync fails; the ring is then poisoned (a failed fsync
    /// may have dropped dirty pages, so retrying cannot prove durability).
    pub fn sync(&mut self) -> Result<(), RingError> {
        if self.poisoned {
            return Err(RingError::Poisoned);
        }
        for i in 0..self.slots.len() {
            self.sync_slot(i)?;
        }
        Ok(())
    }

    /// Reads a record back, re-verifying its generation and hash.
    ///
    /// # Errors
    ///
    /// `Ok(None)` when the slot has since been retired or reused; [`RingError::Io`] on a
    /// read failure.
    pub fn read(&self, loc: RecordLoc) -> Result<Option<Vec<u8>>, RingError> {
        let Some(slot) = self.slots.get(loc.slot) else {
            return Ok(None);
        };
        let in_bounds = loc.data_off >= SLOT_HEADER + RECORD_HEADER
            && loc.data_off + u64::from(loc.len) <= self.cfg.slot_bytes;
        if !in_bounds || slot.state == SlotState::Free || slot.generation != loc.generation {
            return Ok(None);
        }
        Ok(read_record(
            &self.store,
            FileId::Slot(loc.slot),
            loc.generation,
            loc.data_off,
            loc.len,
        )?)
    }

    /// Retires a slot: rewrites and fsyncs its header (no records, last generation kept) so
    /// none of its records can be recovered, then frees it. Retiring the open slot closes it.
    ///
    /// # Errors
    ///
    /// [`RingError::Config`] for a slot index past the ring; [`RingError::Io`] on a write
    /// or fsync failure (the ring is then poisoned).
    pub fn retire(&mut self, slot: usize) -> Result<(), RingError> {
        let Some(s) = self.slots.get(slot) else {
            return Err(RingError::Config("no such slot"));
        };
        if s.state == SlotState::Free {
            return Ok(());
        }
        if self.current == Some(slot) {
            self.current = None;
        }
        let last = self.slots[slot].generation;
        self.store
            .write_at(FileId::Slot(slot), &retired_header(last), 0)?;
        self.slots[slot].dirty = true;
        self.sync_slot(slot)?;
        let s = &mut self.slots[slot];
        s.state = SlotState::Free;
        s.generation = 0;
        s.used = SLOT_HEADER;
        Ok(())
    }

    /// Slots in use (open or sealed), oldest generation first.
    pub fn used_slots(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.slots.len())
            .filter(|&i| self.slots[i].state != SlotState::Free)
            .collect();
        v.sort_by_key(|&i| self.slots[i].generation);
        v
    }

    /// The slot appends go to, if one is open.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Number of fsyncs issued since open.
    pub fn fsyncs(&self) -> u64 {
        self.fsyncs
    }
}
