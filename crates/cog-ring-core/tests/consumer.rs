//! The worked example of `docs/guides/durable-ring-consumer.md`: a host that takes its input
//! through a ring, one ring per bot.
//!
//! The host record carries an acceptance nonce, so a replay after a restart presents the same
//! nonce and the host's ledger answers with the first result instead of acting twice.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::Path;

use cog_ring_core::{Entry, Keyed, OrderedConfig, OrderedRing, RingConfig, RingError, WhenFull};

/// What the host stores per message: the nonce, then the payload, as plain bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SendRecord {
    nonce: [u8; 16],
    payload: Vec<u8>,
}

impl SendRecord {
    fn encode(&self) -> Vec<u8> {
        let mut b = self.nonce.to_vec();
        b.extend_from_slice(&self.payload);
        b
    }

    fn decode(body: &[u8]) -> Option<Self> {
        let (nonce, payload) = body.split_first_chunk::<16>()?;
        Some(Self {
            nonce: *nonce,
            payload: payload.to_vec(),
        })
    }
}

/// The host's ledger: the first result for each nonce, kept across restarts in the real host.
#[derive(Default)]
struct Ledger {
    results: HashMap<[u8; 16], String>,
    handled: Vec<[u8; 16]>,
}

impl Ledger {
    /// Acts on a record once. A repeated nonce returns the first result and does nothing.
    fn handle(&mut self, r: &SendRecord) -> String {
        if let Some(first) = self.results.get(&r.nonce) {
            return first.clone();
        }
        self.handled.push(r.nonce);
        let result = format!("sent {} bytes", r.payload.len());
        self.results.insert(r.nonce, result.clone());
        result
    }
}

fn cfg(when_full: WhenFull) -> OrderedConfig {
    OrderedConfig {
        ring: RingConfig {
            slots: 2,
            slot_bytes: 4096,
        },
        when_full,
    }
}

fn nonce(n: u8) -> [u8; 16] {
    [n; 16]
}

fn send(ring: &mut OrderedRing<impl cog_ring_core::Storage>, n: u8) -> Result<Keyed, RingError> {
    let rec = SendRecord {
        nonce: nonce(n),
        payload: vec![n; 10],
    };
    // The sender numbers its messages, so a redelivery has the same seq and is refused.
    ring.append_keyed("send/bot-1", u64::from(n), &rec.encode())
}

fn ring_dir(root: &Path, principal: &str, bot: &str, kind: &str) -> std::path::PathBuf {
    root.join(principal).join(bot).join(kind)
}

#[test]
fn a_replay_after_a_restart_reuses_the_nonce_and_the_ledger_answers_with_the_first_result() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = ring_dir(root.path(), "acme", "bot-1", "host-input");
    let mut ledger = Ledger::default();

    let first_result;
    {
        let mut ring = OrderedRing::open(&dir, cfg(WhenFull::Backpressure)).expect("open");
        for n in 1..=3 {
            assert!(matches!(
                send(&mut ring, n).expect("append"),
                Keyed::Stored(_)
            ));
        }
        // A redelivery of message 2 by the sender is recognised and not stored again.
        assert!(matches!(
            send(&mut ring, 2).expect("append"),
            Keyed::Duplicate { last: 3 }
        ));
        ring.commit().expect("commit"); // only now does the host acknowledge the sender

        // The host handles message 1 and releases it. It handles message 2 and then
        // crashes before releasing it.
        let batch = ring.unpublished(2).expect("read");
        first_result = ledger.handle(&SendRecord::decode(&batch[0].body).expect("record"));
        ring.advance(batch[0].pos).expect("advance");
        ledger.handle(&SendRecord::decode(&batch[1].body).expect("record"));
        // The ring is dropped here: the cursor is still at message 1.
    }

    let mut ring = OrderedRing::open(&dir, cfg(WhenFull::Backpressure)).expect("reopen");
    assert_eq!(ring.cursor(), 1);
    let replay = ring.unpublished(10).expect("replay");
    let nonces: Vec<_> = replay
        .iter()
        .map(|e| SendRecord::decode(&e.body).expect("record").nonce)
        .collect();
    assert_eq!(
        nonces,
        vec![nonce(2), nonce(3)],
        "everything past the cursor, in order, with the stored nonce bytes"
    );
    for e in &replay {
        ledger.handle(&SendRecord::decode(&e.body).expect("record"));
    }
    ring.advance(replay.last().expect("replay").pos)
        .expect("advance");
    assert_eq!(
        ledger.handled,
        vec![nonce(1), nonce(2), nonce(3)],
        "message 2 was replayed but acted on once"
    );
    assert_eq!(
        ledger.results[&nonce(1)],
        first_result,
        "the first result is kept"
    );
    // After the restart the sender's counter is still known: message 3 again is refused.
    assert!(matches!(
        send(&mut ring, 3).expect("append"),
        Keyed::Duplicate { last: 3 }
    ));
}

/// Moves the first unpublished entry to the end of the queue: copy, commit, advance.
fn requeue_head(
    ring: &mut OrderedRing<impl cog_ring_core::Storage>,
    head: &Entry,
) -> Result<(), RingError> {
    assert_eq!(
        head.pos,
        ring.cursor() + 1,
        "only the head can be requeued: advance releases everything up to it"
    );
    ring.append(&head.topic, &head.body)?;
    ring.commit()?;
    ring.advance(head.pos)
}

#[test]
fn requeue_to_the_tail_lets_the_records_behind_get_past() {
    let d = tempfile::tempdir().expect("tempdir");
    let mut ring = OrderedRing::open(d.path(), cfg(WhenFull::Backpressure)).expect("open");
    for n in 1..=3 {
        send(&mut ring, n).expect("append");
    }
    ring.commit().expect("commit");

    // Message 1 is not ready. Requeue it; messages 2 and 3 now come first.
    let head = ring.unpublished(1).expect("read").remove(0);
    requeue_head(&mut ring, &head).expect("requeue");
    let order: Vec<_> = ring
        .unpublished(10)
        .expect("read")
        .iter()
        .map(|e| SendRecord::decode(&e.body).expect("record").nonce)
        .collect();
    assert_eq!(order, vec![nonce(2), nonce(3), nonce(1)]);
}

#[test]
fn a_crash_between_the_copy_and_the_advance_repeats_the_record_and_loses_nothing() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut ring = OrderedRing::open(d.path(), cfg(WhenFull::Backpressure)).expect("open");
        send(&mut ring, 1).expect("append");
        send(&mut ring, 2).expect("append");
        ring.commit().expect("commit");
        let head = ring.unpublished(1).expect("read").remove(0);
        // Steps 1 and 2 of the requeue, then the crash before step 3.
        ring.append(&head.topic, &head.body).expect("copy");
        ring.commit().expect("commit the copy");
    }
    let ring = OrderedRing::open(d.path(), cfg(WhenFull::Backpressure)).expect("reopen");
    let mut ledger = Ledger::default();
    for e in ring.unpublished(10).expect("replay") {
        ledger.handle(&SendRecord::decode(&e.body).expect("record"));
    }
    assert_eq!(
        ring.unpublished(10).expect("replay").len(),
        3,
        "the original, the other record and the copy"
    );
    assert_eq!(
        ledger.handled,
        vec![nonce(1), nonce(2)],
        "the copy carries the same nonce, so the ledger acts once"
    );
}

#[test]
fn a_full_ring_refuses_with_a_typed_error_and_takes_the_same_message_after_an_advance() {
    let d = tempfile::tempdir().expect("tempdir");
    let mut ring = OrderedRing::open(d.path(), cfg(WhenFull::Backpressure)).expect("open");
    let big = SendRecord {
        nonce: nonce(9),
        payload: vec![0; 1500],
    }
    .encode();
    let mut stored = 0u64;
    let refused = loop {
        match ring.append("send/bot-1", &big) {
            Ok(_) => stored += 1,
            Err(e) => break e,
        }
    };
    assert!(matches!(refused, RingError::Full), "{refused:?}");
    assert!(stored >= 2);
    ring.commit().expect("commit");
    assert_eq!(ring.backlog() as u64, stored, "a refusal loses nothing");

    // The host maps Full to a retryable answer. The reader releases a slot's worth.
    ring.advance(2).expect("advance");
    ring.append("send/bot-1", &big)
        .expect("room again after the cursor moved");
}

#[test]
fn drafts_on_their_own_ring_may_drop_and_the_drops_are_counted() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = ring_dir(root.path(), "acme", "bot-1", "drafts");
    let mut ring = OrderedRing::open(&dir, cfg(WhenFull::DropOldest)).expect("open");
    let mut dropped = 0;
    for i in 0..50u8 {
        dropped += ring
            .append("draft/bot-1", &[i; 500])
            .expect("append")
            .dropped;
    }
    assert!(dropped > 0);
    assert_eq!(ring.stats().dropped, dropped);
}

#[test]
fn rings_for_different_bots_do_not_share_state_and_one_writer_owns_a_directory() {
    let root = tempfile::tempdir().expect("tempdir");
    let a = ring_dir(root.path(), "acme", "bot-1", "host-input");
    let b = ring_dir(root.path(), "acme", "bot-2", "host-input");
    let mut ring_a = OrderedRing::open(&a, cfg(WhenFull::Backpressure)).expect("open a");
    let mut ring_b = OrderedRing::open(&b, cfg(WhenFull::Backpressure)).expect("open b");
    ring_a.append("send/bot-1", b"for a").expect("append");
    ring_a.commit().expect("commit");
    assert!(ring_b.unpublished(10).expect("read").is_empty());
    ring_b.append("send/bot-2", b"for b").expect("append");
    assert_eq!(ring_b.head(), 1, "positions are per ring");
    assert!(OrderedRing::open(&a, cfg(WhenFull::Backpressure)).is_err());
}
