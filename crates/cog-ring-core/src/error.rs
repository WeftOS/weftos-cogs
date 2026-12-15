//! Errors of the ring.

/// A ring operation failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RingError {
    /// A file operation failed. After a failed fsync the ring refuses further writes.
    #[error("ring io")]
    Io(#[from] std::io::Error),
    /// Every slot holds unpublished records and the policy is backpressure.
    #[error("ring is full")]
    Full,
    /// A record cannot fit even an empty slot.
    #[error("record of {len} bytes does not fit a slot of {slot_bytes} bytes")]
    TooLarge {
        /// Encoded record bytes.
        len: u64,
        /// Configured slot size.
        slot_bytes: u64,
    },
    /// The configuration is not usable.
    #[error("invalid ring config: {0}")]
    Config(&'static str),
    /// Valid records on disk contradict each other (for example positions out of order).
    #[error("corrupt ring: {0}")]
    Corrupt(String),
    /// A cursor move named a position that is not durable yet, or lies behind the cursor.
    #[error("cursor move to {requested} outside {cursor}..={durable}")]
    CursorRange {
        /// Requested cursor position.
        requested: u64,
        /// Current cursor.
        cursor: u64,
        /// Durable head.
        durable: u64,
    },
    /// A topic name longer than [`crate::MAX_TOPIC`] bytes.
    #[error("topic name of {0} bytes is too long")]
    TopicTooLong(usize),
    /// A record was asked for after its slot was retired.
    #[error("record at position {0} is no longer in the ring")]
    Gone(u64),
    /// An earlier fsync failed; the ring's durability is unknown until it is reopened.
    #[error("ring is poisoned by an earlier fsync failure")]
    Poisoned,
}
