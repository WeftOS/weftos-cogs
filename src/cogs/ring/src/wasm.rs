//! wasm-bindgen surface for Android, iOS and browser hosts.
//!
//! The ring runs on [`MemoryStorage`]; the host persists [`RingCog::save`] wherever it
//! keeps files and passes it back to [`RingCog::load`]. The host does its own I/O: it
//! feeds messages with `accept`, calls `commit` before it acknowledges them, and on each
//! tick publishes what `tick` returns, calling `sent` per message. This module holds no
//! logic of its own.

use cog_ring_core::{FileId, MemoryStorage, OrderedConfig, OrderedRing, RingConfig, WhenFull};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::gate::{Gate, Readers};
use crate::record::Stored;

fn js(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

/// A ring for a wasm host.
#[wasm_bindgen]
pub struct RingCog {
    ring: OrderedRing<MemoryStorage>,
    gate: Gate,
}

fn config(slots: usize, slot_kib: u32, when_full: &str) -> Result<OrderedConfig, JsError> {
    let when_full = match when_full {
        "backpressure" => WhenFull::Backpressure,
        "drop-oldest" => WhenFull::DropOldest,
        other => return Err(js(format!("unknown policy {other:?}"))),
    };
    Ok(OrderedConfig {
        ring: RingConfig {
            slots,
            slot_bytes: u64::from(slot_kib) * 1024,
        },
        when_full,
    })
}

/// Saved files: per file a tag (0 slot, 1 cursor), index u32, length u64, bytes (LE).
fn save(store: &MemoryStorage) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, b) in store.files() {
        let (tag, i) = match id {
            FileId::Slot(i) => (0u8, i as u32),
            FileId::Cursor(i) => (1u8, u32::from(i)),
        };
        out.push(tag);
        out.extend_from_slice(&i.to_le_bytes());
        out.extend_from_slice(&(b.len() as u64).to_le_bytes());
        out.extend_from_slice(b);
    }
    out
}

fn load(mut b: &[u8]) -> Result<MemoryStorage, JsError> {
    let mut m = MemoryStorage::new();
    let bad = || js("saved ring is truncated");
    while !b.is_empty() {
        let (&tag, rest) = b.split_first().ok_or_else(bad)?;
        let i = u32::from_le_bytes(
            rest.get(..4)
                .ok_or_else(bad)?
                .try_into()
                .map_err(|_| bad())?,
        );
        let len = u64::from_le_bytes(
            rest.get(4..12)
                .ok_or_else(bad)?
                .try_into()
                .map_err(|_| bad())?,
        );
        let len = usize::try_from(len).map_err(|_| bad())?;
        let data = rest.get(12..12 + len).ok_or_else(bad)?;
        let id = match tag {
            0 => FileId::Slot(i as usize),
            1 => FileId::Cursor(u8::try_from(i).map_err(|_| bad())?),
            _ => return Err(js("saved ring has an unknown file tag")),
        };
        m.insert(id, data.to_vec());
        b = &rest[12 + len..];
    }
    Ok(m)
}

#[wasm_bindgen]
impl RingCog {
    /// An empty ring of `slots` slots of `slot_kib` KiB; `when_full` is `backpressure` or
    /// `drop-oldest`; published messages stay replayable for `hold_ms`.
    ///
    /// # Errors
    /// Throws for unusable sizes or an unknown policy.
    #[wasm_bindgen(constructor)]
    pub fn new(
        slots: usize,
        slot_kib: u32,
        when_full: &str,
        hold_ms: u32,
    ) -> Result<RingCog, JsError> {
        Self::load(&[], slots, slot_kib, when_full, hold_ms)
    }

    /// A ring from bytes saved with [`save`](Self::save), replaying past its cursor.
    ///
    /// # Errors
    /// As [`new`](Self::new), or when the bytes are not a saved ring.
    pub fn load(
        saved: &[u8],
        slots: usize,
        slot_kib: u32,
        when_full: &str,
        hold_ms: u32,
    ) -> Result<RingCog, JsError> {
        let ring = OrderedRing::with_storage(load(saved)?, config(slots, slot_kib, when_full)?)
            .map_err(js)?;
        Ok(Self {
            ring,
            gate: Gate::new(u64::from(hold_ms)),
        })
    }

    /// The ring's files, for the host to persist.
    #[must_use]
    pub fn save(&self) -> Vec<u8> {
        save(self.ring.storage())
    }

    /// Stores one message (`topic` is `kind/source`, `body_json` is passed through) and
    /// returns its seq. Not kept until [`commit`](Self::commit).
    ///
    /// # Errors
    /// Throws when the ring is full under backpressure, or the body is not JSON or too big.
    pub fn accept(&mut self, topic: &str, t_ns: u64, body_json: &str) -> Result<u64, JsError> {
        let body: Value = serde_json::from_str(body_json).map_err(js)?;
        let data = Stored { t_ns, body }.encode().map_err(js)?;
        Ok(self.ring.append(topic, &data).map_err(js)?.seq)
    }

    /// Makes every accepted message part of the ring; acknowledge after this. Returns the
    /// last committed position.
    ///
    /// # Errors
    /// Throws on a storage failure.
    pub fn commit(&mut self) -> Result<u64, JsError> {
        self.ring.commit().map_err(js)
    }

    /// One tick: returns a JSON array of `{pos, topic, t_ns, body}` to publish now, in
    /// order. `readers_present` is whether every gated topic has its readers.
    ///
    /// # Errors
    /// Throws on a storage failure.
    pub fn tick(
        &mut self,
        now_ms: u64,
        readers_present: bool,
        max: usize,
    ) -> Result<String, JsError> {
        let readers = if readers_present {
            Readers::Present
        } else {
            Readers::Missing
        };
        let batch = self
            .gate
            .tick(&mut self.ring, now_ms, readers, max)
            .map_err(js)?;
        let mut out = Vec::with_capacity(batch.len());
        for e in batch {
            let s = Stored::decode(&e.body).map_err(js)?;
            out.push(json!({"pos": e.pos, "topic": e.topic, "t_ns": s.t_ns, "body": s.body}));
        }
        Ok(Value::Array(out).to_string())
    }

    /// The message at `pos` was published at `now_ms`.
    pub fn sent(&mut self, pos: u64, now_ms: u64) {
        self.gate.sent(pos, now_ms);
    }

    /// A publish failed: replay from the cursor.
    pub fn rewind(&mut self) {
        self.gate.rewind();
    }

    /// `{cursor, head, durable_head, backlog, appended, dropped, replayed, rewinds}`.
    #[must_use]
    pub fn status(&self) -> String {
        let st = self.ring.stats();
        json!({
            "cursor": self.ring.cursor(), "head": self.ring.head(),
            "durable_head": self.ring.durable_head(), "backlog": self.ring.backlog(),
            "appended": st.appended, "dropped": st.dropped, "replayed": st.replayed,
            "rewinds": self.gate.rewinds(),
        })
        .to_string()
    }
}
