//! The reader gate: when to publish, when to let the cursor pass, when to replay.
//!
//! The broker does not tell a publisher that a reader took a message, and the ring must not
//! wrap a body in an envelope the protected cog does not expect. So the ring infers delivery
//! from the broker's reader counts:
//!
//! - it publishes only while every gated topic has its readers ([`Readers::Present`]);
//! - a published message stays above the cursor for the hold time, and the cursor passes it
//!   only if readers were present the whole time;
//! - when a reader drops ([`Readers::Missing`]), everything not yet passed is rewound and
//!   published again once readers are back.
//!
//! Delivery is at least once: a consumer that drops within the hold time of receiving a
//! message gets it again. Nothing at or below the cursor is published again. A reader that
//! restarts faster than one poll is not seen to drop; the hold time does not cover it.

use std::collections::VecDeque;

use cog_ring_core::{Entry, OrderedRing, RingError, Storage};

/// What the broker's reader counts say this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readers {
    /// Every gated topic has enough readers (or has no row yet: nothing published to it).
    Present,
    /// At least one gated topic has too few readers.
    Missing,
}

/// The publishing side of a ring: a publish pointer ahead of the durable cursor.
#[derive(Debug)]
pub struct Gate {
    hold_ms: u64,
    /// Highest position published since the last rewind.
    published: u64,
    /// Published positions not yet passed by the cursor, with when they went out.
    sent: VecDeque<(u64, u64)>,
    rewinds: u64,
}

impl Gate {
    /// A gate that keeps published messages replayable for `hold_ms`.
    #[must_use]
    pub fn new(hold_ms: u64) -> Self {
        Self {
            hold_ms,
            published: 0,
            sent: VecDeque::new(),
            rewinds: 0,
        }
    }

    /// One tick at `now_ms`. Moves the cursor past messages held long enough, and returns
    /// up to `max` committed messages to publish now, in order. Publish them in order and
    /// call [`sent`](Self::sent) for each; on a failed publish call
    /// [`rewind`](Self::rewind).
    ///
    /// # Errors
    /// A ring failure (reading a record or writing the cursor).
    pub fn tick<S: Storage>(
        &mut self,
        ring: &mut OrderedRing<S>,
        now_ms: u64,
        readers: Readers,
        max: usize,
    ) -> Result<Vec<Entry>, RingError> {
        if readers == Readers::Missing {
            self.rewind();
            return Ok(Vec::new());
        }
        let mut pass = None;
        while let Some(&(pos, at)) = self.sent.front() {
            if now_ms.saturating_sub(at) < self.hold_ms {
                break;
            }
            pass = Some(pos);
            self.sent.pop_front();
        }
        if let Some(pos) = pass {
            ring.advance(pos)?;
        }
        let from = self.published.max(ring.cursor());
        ring.committed_after(from, max)
    }

    /// Records that the message at `pos` was published at `now_ms`.
    pub fn sent(&mut self, pos: u64, now_ms: u64) {
        self.published = self.published.max(pos);
        self.sent.push_back((pos, now_ms));
    }

    /// Forgets what was published past the cursor: it goes out again from the cursor on.
    pub fn rewind(&mut self) {
        if self.published > 0 || !self.sent.is_empty() {
            self.rewinds += 1;
        }
        self.published = 0;
        self.sent.clear();
    }

    /// Times a rewind discarded published messages.
    #[must_use]
    pub fn rewinds(&self) -> u64 {
        self.rewinds
    }

    /// Messages published and not yet passed by the cursor.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.sent.len()
    }
}

/// What a broker `list` answer says about the gated topics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    /// Whether every gated topic has its readers.
    pub readers: Readers,
    /// Messages the broker dropped from the gated topics' reader queues, summed. A rise
    /// means a reader fell behind and lost messages it counted as delivered: the caller
    /// treats it like a dropped reader and replays.
    pub drops: u64,
}

/// Reader counts and drops from a broker `list` answer:
/// `{"topics":[{"topic":..,"subscribers":..,"drops":..}]}`.
///
/// `gated` pairs a topic with the readers it needs: `kind/source` (an exact topic) or
/// `kind/*` (every topic of the kind must have its readers). A gated topic with no row has
/// had nothing published to it yet; it counts as present so the first publish can create
/// it, and the hold time catches a topic that then shows no readers.
#[must_use]
pub fn observe(list: &serde_json::Value, gated: &[(String, usize)]) -> Observed {
    let rows = list["topics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut seen = Observed {
        readers: Readers::Present,
        drops: 0,
    };
    for (g, min) in gated {
        let (kind, source) = g.split_once('/').unwrap_or((g.as_str(), "*"));
        for row in rows {
            let Some((k, s)) = row["topic"].as_str().and_then(|t| t.split_once('/')) else {
                continue;
            };
            if k != kind || (source != "*" && s != source) {
                continue;
            }
            seen.drops += row["drops"].as_u64().unwrap_or(0);
            if row["subscribers"].as_u64().unwrap_or(0) < *min as u64 {
                seen.readers = Readers::Missing;
            }
        }
    }
    seen
}

/// How many messages may go out per poll period: additive increase while the readers
/// keep up, halved when the broker drops (codex I6: a loss is counted, then avoided).
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    quota: usize,
    max: usize,
    used: usize,
}

impl Pace {
    /// Start at `start` messages per period, never above `max`.
    #[must_use]
    pub fn new(start: usize, max: usize) -> Self {
        Self {
            quota: start.clamp(1, max.max(1)),
            max: max.max(1),
            used: 0,
        }
    }

    /// A new poll period: `dropped` says whether the broker dropped since the last one.
    pub fn period(&mut self, dropped: bool) {
        self.quota = if dropped {
            (self.quota / 2).max(1)
        } else {
            (self.quota + self.quota / 8 + 1).min(self.max)
        };
        self.used = 0;
    }

    /// Messages that may still go out this period.
    #[must_use]
    pub fn left(&self) -> usize {
        self.quota.saturating_sub(self.used)
    }

    /// `n` messages went out.
    pub fn spent(&mut self, n: usize) {
        self.used += n;
    }

    /// The current quota per period.
    #[must_use]
    pub fn quota(&self) -> usize {
        self.quota
    }
}
