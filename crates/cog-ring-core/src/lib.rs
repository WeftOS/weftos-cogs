//! Durable, ordered ring buffer: the core of the ring cog (`src/cogs/ring`).
//!
//! The core ([`SlotRing`]) is the seed-store write-behind ring without its bucket drain:
//! preallocated slot files with a 64-byte `WRING002` header and a generation, records
//! carrying their generation and SHA-256 hash, group fsync, and recovery that replays only
//! records whose generation and hash check out. The `RING_PAUSE_AT` crash hook is kept
//! (see [`ENV_PAUSE_AT`]).
//!
//! On top of it, [`OrderedRing`] keys records by (topic, seq), keeps a durable "published up
//! to" cursor, replays everything past the cursor in order after a restart, and is bounded
//! by `slots × slot_bytes` with [`WhenFull::Backpressure`] or [`WhenFull::DropOldest`].
//!
//! Bytes go through a [`Storage`]: [`FileStorage`] on Unix, [`MemoryStorage`] everywhere
//! (tests, and wasm32 hosts that persist the files themselves). It does no I/O of its own
//! beyond that and has no bus dependency, so the same core builds for the native cog and
//! for wasm32.

#![forbid(unsafe_code)]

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
