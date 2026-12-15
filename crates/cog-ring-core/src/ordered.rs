//! Ordered mode: records keyed by (topic, seq) with a durable "published up to" cursor.
//!
//! Every record gets a ring-wide position, one more than the last, and a per-topic seq.
//! The writer appends, calls [`OrderedRing::commit`] (one fsync for the batch) and only
//! then acknowledges. The reader side takes the committed entries past the cursor in
//! position order, delivers them, and calls [`OrderedRing::advance`]; slots whose records
//! are all at or below the cursor are retired. After a restart the entries past the
//! cursor come back in the same order, and nothing at or below it comes back.
//!
//! Record data: position u64, seq u64, topic length u16, topic, body (all LE).

use std::collections::{BTreeMap, VecDeque};

use crate::cursor::{CursorFile, CursorState};
use crate::error::RingError;
use crate::format::{SLOT_HEADER, record_bytes};
use crate::hook::hook;
use crate::slots::{RecordLoc, RingConfig, SlotRing};
use crate::storage::Storage;

/// Longest topic name, in bytes.
pub const MAX_TOPIC: usize = 1024;

const KEY_BYTES: usize = 8 + 8 + 2;

/// What to do when an append finds every slot holding unpublished records.
///
/// A ring is full when the open slot cannot take the record and no slot is free. Slots are
/// freed only when every record in them is at or below the cursor, so a ring can be full
/// while holding fewer bytes than its capacity: each slot also wastes the space left at its
/// end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum WhenFull {
    /// Refuse the append with [`RingError::Full`]; the writer stops taking input. Nothing
    /// is lost, and the append can be retried after [`OrderedRing::advance`] frees a slot.
    #[default]
    Backpressure,
    /// Retire the oldest slot, unpublished records and all, and count them as dropped.
    ///
    /// The unit of loss is a whole slot, so one append can drop many records. The count is
    /// in [`Appended::dropped`] and [`Stats::dropped`]. Dropped records are gone for good,
    /// committed or not. The cursor does not move, so positions skip over them; the
    /// per-topic seqs are kept, so [`OrderedRing::append_keyed`] still refuses a redelivery
    /// of a dropped message as a duplicate.
    DropOldest,
}

/// Settings of an ordered ring. The defaults are 8 slots of 1 MiB with
/// [`WhenFull::Backpressure`].
///
/// Reopen a ring with the config it was created with: a different `slot_bytes` is refused
/// when the files are larger, and a different `slots` changes where recovery looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OrderedConfig {
    /// Slot count and size; the ring holds at most `slots × slot_bytes`.
    pub ring: RingConfig,
    /// Policy when full.
    pub when_full: WhenFull,
}

/// One record of the ordered ring, as handed back by a read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Ring-wide position, from 1.
    pub pos: u64,
    /// `<kind>/<source_id>` or any caller topic.
    pub topic: String,
    /// Per-topic seq, from 1.
    pub seq: u64,
    /// Payload bytes.
    pub body: Vec<u8>,
}

/// Result of a successful append.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    /// Position given to the record.
    pub pos: u64,
    /// Seq given to (or accepted for) the record.
    pub seq: u64,
    /// Unpublished records dropped to make room (only with [`WhenFull::DropOldest`]).
    pub dropped: u64,
}

/// Result of [`OrderedRing::append_keyed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyed {
    /// Stored as a new record.
    Stored(Appended),
    /// The topic already has this seq or a later one; nothing was written.
    Duplicate {
        /// The topic's last seq.
        last: u64,
    },
}

/// Counters since open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Records appended.
    pub appended: u64,
    /// Unpublished records dropped by [`WhenFull::DropOldest`].
    pub dropped: u64,
    /// Unpublished records found at open, to be delivered again.
    pub replayed: u64,
    /// Slots retired.
    pub retired: u64,
    /// Commits that issued at least one fsync.
    pub commits: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retire {
    ClosedOnly,
    IncludingOpen,
}

#[derive(Debug, Clone)]
struct Meta {
    pos: u64,
    loc: RecordLoc,
}

/// A durable, ordered ring for one writer, over any [`Storage`].
///
/// The usual cycle is [`append`](Self::append) or [`append_keyed`](Self::append_keyed) for
/// each incoming record, one [`commit`](Self::commit) for the batch, an acknowledgement to
/// the sender, then [`unpublished`](Self::unpublished) to read, a delivery, and
/// [`advance`](Self::advance) to release. [`pump`](Self::pump) wraps the last three.
///
/// Use a ring from one thread at a time, and keep one
/// writer per directory (`FileStorage` enforces that). It is `Send`
/// when its storage is.
#[derive(Debug)]
pub struct OrderedRing<S> {
    ring: SlotRing<S>,
    cursor_file: CursorFile,
    /// Persisted state: the cursor and the per-topic seqs of committed records.
    state: CursorState,
    /// Live per-topic seqs, including records not yet committed.
    topics: BTreeMap<String, u64>,
    /// (topic, seq) appended since the last commit.
    uncommitted: Vec<(String, u64)>,
    when_full: WhenFull,
    /// Records above the cursor, in position order.
    pending: VecDeque<Meta>,
    /// Highest position held by each used slot.
    slot_max: BTreeMap<usize, u64>,
    head: u64,
    durable: u64,
    stats: Stats,
}

/// A [`pump`](OrderedRing::pump) stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PumpError<E: std::error::Error + 'static> {
    /// The ring failed.
    #[error(transparent)]
    Ring(#[from] RingError),
    /// The next hop refused the entry at `pos`.
    #[error("publish of position {pos} failed")]
    Publish {
        /// Position of the refused entry.
        pos: u64,
        /// The publisher's error.
        #[source]
        source: E,
    },
}

fn encode(pos: u64, seq: u64, topic: &str, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(KEY_BYTES + topic.len() + body.len());
    b.extend_from_slice(&pos.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    let len = u16::try_from(topic.len()).expect("topic bounded by MAX_TOPIC");
    b.extend_from_slice(&len.to_le_bytes());
    b.extend_from_slice(topic.as_bytes());
    b.extend_from_slice(body);
    b
}

fn decode(data: Vec<u8>) -> Result<Entry, RingError> {
    let bad = || RingError::Corrupt("record shorter than its key".to_owned());
    if data.len() < KEY_BYTES {
        return Err(bad());
    }
    let pos = u64::from_le_bytes(data[0..8].try_into().map_err(|_| bad())?);
    let seq = u64::from_le_bytes(data[8..16].try_into().map_err(|_| bad())?);
    let tlen = usize::from(u16::from_le_bytes(
        data[16..18].try_into().map_err(|_| bad())?,
    ));
    if data.len() < KEY_BYTES + tlen {
        return Err(bad());
    }
    let topic = std::str::from_utf8(&data[KEY_BYTES..KEY_BYTES + tlen])
        .map_err(|_| RingError::Corrupt("topic is not UTF-8".to_owned()))?
        .to_owned();
    let body = data[KEY_BYTES + tlen..].to_vec();
    Ok(Entry {
        pos,
        topic,
        seq,
        body,
    })
}

#[cfg(unix)]
impl OrderedRing<crate::storage::FileStorage> {
    /// [`with_storage`](OrderedRing::with_storage) on the files of directory `dir`.
    ///
    /// # Errors
    ///
    /// As [`with_storage`](OrderedRing::with_storage), or when `dir` cannot be created.
    pub fn open(dir: impl AsRef<std::path::Path>, cfg: OrderedConfig) -> Result<Self, RingError> {
        Self::with_storage(crate::storage::FileStorage::new(dir)?, cfg)
    }
}

impl<S: Storage> OrderedRing<S> {
    /// Opens the ring held by `store`, recovering every committed record past the cursor.
    ///
    /// Records at or below the cursor are discarded and their slots retired; the rest are
    /// pending again, in position order.
    ///
    /// # Errors
    ///
    /// [`RingError::Corrupt`] when valid records contradict each other,
    /// [`RingError::Config`] or [`RingError::Io`] from the storage.
    pub fn with_storage(store: S, cfg: OrderedConfig) -> Result<Self, RingError> {
        let (mut ring, found) = SlotRing::with_storage(store, cfg.ring)?;
        let (cursor_file, mut state) = CursorFile::open(ring.storage_mut())?;
        // The cursor files may have just been created; make their directory entries durable.
        ring.storage_mut().sync_created()?;
        let mut pending = VecDeque::new();
        let mut slot_max: BTreeMap<usize, u64> = BTreeMap::new();
        let mut head = state.pos;
        let mut last_pos = 0;
        for loc in found {
            let data = ring
                .read(loc)?
                .ok_or_else(|| RingError::Corrupt("record vanished during open".to_owned()))?;
            let e = decode(data)?;
            if e.pos <= last_pos {
                return Err(RingError::Corrupt(format!(
                    "position {} follows {last_pos}",
                    e.pos
                )));
            }
            last_pos = e.pos;
            head = head.max(e.pos);
            let seq = state.topics.entry(e.topic).or_insert(0);
            *seq = (*seq).max(e.seq);
            let m = slot_max.entry(loc.slot).or_insert(0);
            *m = (*m).max(e.pos);
            if e.pos > state.pos {
                pending.push_back(Meta { pos: e.pos, loc });
            }
        }
        let mut me = Self {
            ring,
            cursor_file,
            topics: state.topics.clone(),
            uncommitted: Vec::new(),
            state,
            when_full: cfg.when_full,
            stats: Stats {
                replayed: pending.len() as u64,
                ..Stats::default()
            },
            pending,
            slot_max,
            head,
            durable: head,
        };
        me.retire(Retire::ClosedOnly)?;
        Ok(me)
    }

    /// Appends `body` under `topic` with the topic's next seq. Not durable until
    /// [`commit`](Self::commit), and not visible to [`unpublished`](Self::unpublished)
    /// until then.
    ///
    /// # Errors
    ///
    /// [`RingError::Full`] under backpressure, [`RingError::TooLarge`] when the record
    /// cannot fit an empty slot (checked first, so it never costs a slot),
    /// [`RingError::TopicTooLong`], [`RingError::Poisoned`] after a failed fsync, or a
    /// slot-file error.
    pub fn append(&mut self, topic: &str, body: &[u8]) -> Result<Appended, RingError> {
        let seq = self.topics.get(topic).copied().unwrap_or(0) + 1;
        self.store(topic, seq, body)
    }

    /// Appends `body` under `topic` with a caller-given `seq`, refusing a seq the topic
    /// already passed. A sink uses this to drop redelivered messages by their key.
    ///
    /// The check is `seq <= last seq of the topic`, so it also refuses a message that
    /// arrives late after a higher seq was stored: keyed append assumes a sender that
    /// numbers its messages in order. Seqs need not be contiguous. The last seq of a topic
    /// survives restarts, with one exception: a seq whose record was appended but never
    /// committed is forgotten by a crash and may be used again.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append).
    pub fn append_keyed(&mut self, topic: &str, seq: u64, body: &[u8]) -> Result<Keyed, RingError> {
        let last = self.topics.get(topic).copied().unwrap_or(0);
        if seq <= last {
            return Ok(Keyed::Duplicate { last });
        }
        self.store(topic, seq, body).map(Keyed::Stored)
    }

    fn store(&mut self, topic: &str, seq: u64, body: &[u8]) -> Result<Appended, RingError> {
        if topic.len() > MAX_TOPIC {
            return Err(RingError::TopicTooLong(topic.len()));
        }
        let pos = self.head + 1;
        let data = encode(pos, seq, topic, body);
        // Refuse a record no slot can hold before the full-ring policy retires anything
        // for it: retrying cannot help, so it is not `Full`, and it must not cost a slot.
        if SLOT_HEADER + record_bytes(data.len() as u64) > self.ring.config().slot_bytes {
            return Err(RingError::TooLarge {
                len: record_bytes(data.len() as u64),
                slot_bytes: self.ring.config().slot_bytes,
            });
        }
        let mut dropped = 0;
        while !self.ring.has_room(data.len() as u64) {
            match self.when_full {
                WhenFull::Backpressure => {
                    self.retire(Retire::IncludingOpen)?;
                    if !self.ring.has_room(data.len() as u64) {
                        return Err(RingError::Full);
                    }
                }
                WhenFull::DropOldest => dropped += self.drop_oldest()?,
            }
        }
        let loc = self.ring.append(&data)?;
        self.head = pos;
        self.topics.insert(topic.to_owned(), seq);
        self.uncommitted.push((topic.to_owned(), seq));
        self.pending.push_back(Meta { pos, loc });
        let m = self.slot_max.entry(loc.slot).or_insert(0);
        *m = (*m).max(pos);
        self.stats.appended += 1;
        self.stats.dropped += dropped;
        hook("append");
        Ok(Appended { pos, seq, dropped })
    }

    /// Retires the oldest used slot and returns how many unpublished records it held.
    fn drop_oldest(&mut self) -> Result<u64, RingError> {
        let Some(&oldest) = self.ring.used_slots().first() else {
            return Err(RingError::Full);
        };
        // Records of the dropped slot must be durable-or-gone before it is retired;
        // committing first keeps `durable` honest for the records that remain.
        self.commit()?;
        let before = self.pending.len();
        self.pending.retain(|m| m.loc.slot != oldest);
        self.ring.retire(oldest)?;
        self.slot_max.remove(&oldest);
        self.stats.retired += 1;
        Ok((before - self.pending.len()) as u64)
    }

    /// Group commit: makes every record appended so far durable with one fsync per
    /// touched slot. Acknowledge writers only after this returns.
    ///
    /// Returns the durable head position. Calling it with nothing to commit costs nothing.
    /// Committing many appends at once is the way to get throughput: the cost is the fsync,
    /// not the record.
    ///
    /// # Errors
    ///
    /// [`RingError::Io`] or [`RingError::Poisoned`] when the fsync fails.
    pub fn commit(&mut self) -> Result<u64, RingError> {
        if self.durable < self.head {
            self.ring.sync()?;
            self.durable = self.head;
            for (topic, seq) in self.uncommitted.drain(..) {
                self.state.topics.insert(topic, seq);
            }
            self.stats.commits += 1;
            hook("commit");
        }
        Ok(self.durable)
    }

    /// Up to `max` committed, unpublished entries in position order, without moving the
    /// cursor.
    ///
    /// # Errors
    ///
    /// [`RingError::Gone`] if a record vanished (a bug), or a read error. A record that no
    /// longer matches its hash (the disk changed under the ring) is reported as
    /// [`RingError::Gone`], not returned.
    pub fn unpublished(&self, max: usize) -> Result<Vec<Entry>, RingError> {
        self.pending
            .iter()
            .take_while(|m| m.pos <= self.durable)
            .take(max)
            .map(|m| {
                let data = self.ring.read(m.loc)?.ok_or(RingError::Gone(m.pos))?;
                decode(data)
            })
            .collect()
    }

    /// Up to `max` committed entries with a position above `after`, in position order,
    /// without moving the cursor. `after` below the cursor reads from the cursor on.
    ///
    /// A publisher that holds the cursor back (to replay a window after a consumer drops)
    /// reads ahead with this.
    ///
    /// # Errors
    ///
    /// As [`unpublished`](Self::unpublished).
    pub fn committed_after(&self, after: u64, max: usize) -> Result<Vec<Entry>, RingError> {
        self.pending
            .iter()
            .skip_while(|m| m.pos <= after)
            .take_while(|m| m.pos <= self.durable)
            .take(max)
            .map(|m| {
                let data = self.ring.read(m.loc)?.ok_or(RingError::Gone(m.pos))?;
                decode(data)
            })
            .collect()
    }

    /// Publishes up to `max` committed entries past the cursor through `publish`, in
    /// order, then advances the cursor past the last one that succeeded. Returns how many
    /// were published. A failed publish stops the batch; the entries from it on stay
    /// pending and come back on the next call.
    ///
    /// Delivery is at-least-once: a crash between a publish and the cursor write repeats
    /// the batch after the restart. Nothing at or below the cursor is published again.
    ///
    /// # Errors
    ///
    /// [`PumpError::Publish`] with the refused position when `publish` fails (the cursor
    /// still covers the entries before it); [`PumpError::Ring`] for a ring failure.
    pub fn pump<E, F>(&mut self, max: usize, mut publish: F) -> Result<usize, PumpError<E>>
    where
        E: std::error::Error + 'static,
        F: FnMut(&Entry) -> Result<(), E>,
    {
        let batch = self.unpublished(max)?;
        let mut done = None;
        let mut failed = None;
        for e in &batch {
            if let Err(source) = publish(e) {
                failed = Some(PumpError::Publish { pos: e.pos, source });
                break;
            }
            hook("publish");
            done = Some(e.pos);
        }
        let n = match done {
            Some(pos) => {
                self.advance(pos)?;
                batch.iter().take_while(|e| e.pos <= pos).count()
            }
            None => 0,
        };
        match failed {
            Some(e) => Err(e),
            None => Ok(n),
        }
    }

    /// Moves the cursor to `pos` durably: every entry at or below it counts as published
    /// and will not be returned again, even after a crash. Retires covered slots.
    ///
    /// The cursor is ring-wide. `pos` releases every entry at or below it, on every topic,
    /// so it must not be past an entry that is still unhandled. To put an entry back at the
    /// end of the queue, append the copy, [`commit`](Self::commit), and only then advance
    /// past the original; see the consumer guide.
    ///
    /// # Errors
    ///
    /// [`RingError::CursorRange`] when `pos` is behind the cursor or past the durable head;
    /// a file error from the cursor or slot files.
    pub fn advance(&mut self, pos: u64) -> Result<(), RingError> {
        if pos < self.state.pos || pos > self.durable {
            return Err(RingError::CursorRange {
                requested: pos,
                cursor: self.state.pos,
                durable: self.durable,
            });
        }
        if pos == self.state.pos {
            return Ok(());
        }
        // Only committed seqs are persisted: a seq whose record was lost in a crash may be
        // handed out (or accepted from a sink's redelivery) again.
        let next = CursorState {
            pos,
            topics: self.state.topics.clone(),
        };
        self.cursor_file.store(self.ring.storage_mut(), &next)?;
        self.state.pos = pos;
        while self.pending.front().is_some_and(|m| m.pos <= pos) {
            self.pending.pop_front();
        }
        self.retire(Retire::ClosedOnly)
    }

    /// Retires slots whose records are all published. The open slot keeps taking appends
    /// unless `which` includes it (backpressure, when no other room is left).
    fn retire(&mut self, which: Retire) -> Result<(), RingError> {
        let open = match which {
            Retire::ClosedOnly => self.ring.current(),
            Retire::IncludingOpen => None,
        };
        let done: Vec<usize> = self
            .slot_max
            .iter()
            .filter(|&(&slot, &max)| max <= self.state.pos && Some(slot) != open)
            .map(|(&slot, _)| slot)
            .collect();
        for slot in done {
            self.ring.retire(slot)?;
            self.slot_max.remove(&slot);
            self.stats.retired += 1;
        }
        Ok(())
    }

    /// Position of the cursor: everything at or below it is published. 0 before the first
    /// [`advance`](Self::advance).
    pub fn cursor(&self) -> u64 {
        self.state.pos
    }

    /// Position of the last append, committed or not. 0 on a new ring.
    pub fn head(&self) -> u64 {
        self.head
    }

    /// Position of the last committed append.
    pub fn durable_head(&self) -> u64 {
        self.durable
    }

    /// Last seq of `topic`, if it has had any record.
    pub fn last_seq(&self, topic: &str) -> Option<u64> {
        self.topics.get(topic).copied()
    }

    /// Entries appended and not yet published (committed or not). Compare it with the
    /// ring's capacity to decide when to slow a producer down before the ring is full.
    pub fn backlog(&self) -> usize {
        self.pending.len()
    }

    /// Counters since open.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// The ring's sizes.
    pub fn config(&self) -> RingConfig {
        self.ring.config()
    }

    /// The storage holding the ring.
    pub fn storage(&self) -> &S {
        self.ring.storage()
    }
}
