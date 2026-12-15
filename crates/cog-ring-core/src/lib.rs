//! A durable, ordered ring buffer on preallocated files, for one writer.
//!
//! Records are appended with a topic and a per-topic sequence number, made durable in
//! groups by [`OrderedRing::commit`], handed to a reader in order, and released with a
//! durable cursor by [`OrderedRing::advance`]. After a crash or restart, every committed
//! record past the cursor comes back in the same order, and nothing at or below the cursor
//! does. The ring is bounded: when it is full it either refuses the append
//! ([`WhenFull::Backpressure`]) or discards the oldest slot and counts what it lost
//! ([`WhenFull::DropOldest`]).
//!
//! It depends only on `sha2` and `thiserror`, has no async runtime and no `unsafe`, and
//! reaches the disk only through the [`Storage`] trait. `FileStorage` (Unix) keeps a ring
//! in a directory; [`MemoryStorage`] keeps it in memory, for tests and for hosts that
//! persist the bytes themselves, including `wasm32-unknown-unknown`.
//!
//! # What it guarantees
//!
//! - A record is durable once [`OrderedRing::commit`] returns, on a disk that honours fsync.
//! - A crash can repeat records (at-least-once delivery) and can lose records that were
//!   appended but not committed. It cannot lose a committed record that is past the cursor.
//! - Recovery returns records in append order, and only records whose hash checks out.
//! - A full ring never silently drops under [`WhenFull::Backpressure`].
//!
//! # What it does not guarantee
//!
//! - Power-loss durability is as good as the disk's fsync. The tests kill the process with
//!   SIGKILL, which keeps the page cache; they prove the protocol, not the disk.
//! - There is one cursor per ring, not one per topic or reader.
//! - Bit rot inside a slot ends the replay of that slot at the damaged record without an
//!   error. Later records of that slot are not returned.
//! - One writer. `FileStorage` enforces it with a lock file; other [`Storage`] backends
//!   must do their own.
//!
//! The design, the file format and the crash model are in `docs/guides/durable-ring.md` of
//! the repository; the consumer chapter is `docs/guides/durable-ring-consumer.md`.
//!
//! # Example
//!
//! ```
//! use cog_ring_core::{MemoryStorage, OrderedConfig, OrderedRing, RingConfig, RingError};
//!
//! # fn main() -> Result<(), RingError> {
//! let cfg = OrderedConfig {
//!     ring: RingConfig { slots: 2, slot_bytes: 4096 },
//!     ..OrderedConfig::default()
//! };
//! let mut ring = OrderedRing::with_storage(MemoryStorage::new(), cfg)?;
//!
//! ring.append("sends/bot-1", b"first")?;
//! ring.append("sends/bot-1", b"second")?;
//! ring.commit()?; // durable: now the writer may acknowledge both
//!
//! let batch = ring.unpublished(10)?;
//! assert_eq!(batch.len(), 2);
//! ring.advance(batch[0].pos)?; // the first one is handled
//!
//! // A restart. With files, `OrderedRing::open(dir, cfg)` does the same from the directory.
//! let saved = ring.storage().clone();
//! let ring = OrderedRing::with_storage(saved, cfg)?;
//! let replay = ring.unpublished(10)?;
//! assert_eq!(replay.len(), 1);
//! assert_eq!(replay[0].body, b"second");
//! # Ok(())
//! # }
//! ```
//!
//! # Layers
//!
//! [`SlotRing`] is the lower layer: slot files, hashed records, group fsync and slot
//! retirement, with no notion of order beyond append order. It is the seed-store
//! write-behind ring (`WRING002` slot header) without its bucket drain. [`OrderedRing`]
//! adds positions, per-topic seqs, the durable cursor and the full-ring policy. Most users
//! want [`OrderedRing`] only.
//!
//! The `RING_PAUSE_AT` crash hook is kept for the kill tests; see [`ENV_PAUSE_AT`].

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod cursor;
mod error;
mod format;
mod hook;
mod ordered;
mod slots;
mod storage;

pub use error::RingError;
pub use format::{RECORD_HEADER, SLOT_HEADER, record_bytes};
pub use hook::{ENV_PAUSE_AT, ENV_PAUSE_MARK, hook as pause_point};
pub use ordered::{
    Appended, Entry, Keyed, MAX_TOPIC, OrderedConfig, OrderedRing, PumpError, Stats, WhenFull,
};
pub use slots::{RecordLoc, RingConfig, SlotRing};
#[cfg(unix)]
pub use storage::FileStorage;
pub use storage::{FileId, MemoryStorage, Storage};

/// Compiles the code blocks of `README.md` as doctests, so the README cannot drift from
/// the API. Not part of the documentation.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
