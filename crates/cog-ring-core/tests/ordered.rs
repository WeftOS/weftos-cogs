//! Ordered mode: ordering, the cursor, recovery validation and the bounded-full policies.
#![cfg(unix)]

use std::os::unix::fs::FileExt;
use std::path::Path;

use cog_ring_core::{
    Keyed, MemoryStorage, OrderedConfig, OrderedRing, RECORD_HEADER, RingConfig, RingError,
    SLOT_HEADER, Storage, WhenFull, record_bytes,
};

fn cfg(slots: usize, slot_bytes: u64, when_full: WhenFull) -> OrderedConfig {
    OrderedConfig {
        ring: RingConfig { slots, slot_bytes },
        when_full,
    }
}

fn small() -> OrderedConfig {
    cfg(4, 4096, WhenFull::Backpressure)
}

fn positions<S: Storage>(r: &OrderedRing<S>) -> Vec<u64> {
    r.unpublished(usize::MAX)
        .expect("unpublished")
        .iter()
        .map(|e| e.pos)
        .collect()
}

#[test]
fn positions_and_seqs_are_ordered_per_topic() {
    let d = tempfile::tempdir().expect("tempdir");
    let mut r = OrderedRing::open(d.path(), small()).expect("open");
    for i in 0..10u32 {
        let topic = if i % 2 == 0 { "t/a" } else { "t/b" };
        let a = r.append(topic, &i.to_le_bytes()).expect("append");
        assert_eq!(a.pos, u64::from(i) + 1);
        assert_eq!(a.seq, u64::from(i / 2) + 1, "seq of {topic} at i {i}");
    }
    assert!(
        r.unpublished(10).expect("unpublished").is_empty(),
        "nothing before commit"
    );
    assert_eq!(r.commit().expect("commit"), 10);
    let got = r.unpublished(100).expect("unpublished");
    assert_eq!(
        got.iter().map(|e| e.pos).collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    for (i, e) in got.iter().enumerate() {
        assert_eq!(e.body, (i as u32).to_le_bytes(), "body at {i}");
    }
}

#[test]
fn replay_after_restart_starts_past_the_cursor() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        for i in 0..10u8 {
            r.append("t/a", &[i]).expect("append");
        }
        r.commit().expect("commit");
        r.advance(4).expect("advance");
        assert_eq!(positions(&r), (5..=10).collect::<Vec<_>>());
    }
    let mut r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert_eq!(r.cursor(), 4);
    assert_eq!(r.stats().replayed, 6);
    let replay = r.unpublished(100).expect("unpublished");
    assert_eq!(
        replay.iter().map(|e| e.pos).collect::<Vec<_>>(),
        (5..=10).collect::<Vec<_>>()
    );
    assert_eq!(replay[0].body, [4u8], "position 5 holds the fifth append");
    // New appends continue the sequence.
    let a = r.append("t/a", b"x").expect("append");
    assert_eq!((a.pos, a.seq), (11, 11));
}

#[test]
fn cursor_cannot_pass_the_durable_head_or_go_back() {
    let d = tempfile::tempdir().expect("tempdir");
    let mut r = OrderedRing::open(d.path(), small()).expect("open");
    r.append("t/a", b"1").expect("append");
    assert!(
        matches!(r.advance(1), Err(RingError::CursorRange { .. })),
        "not committed yet"
    );
    r.commit().expect("commit");
    r.append("t/a", b"2").expect("append");
    r.advance(1).expect("advance to 1");
    assert!(matches!(
        r.advance(2),
        Err(RingError::CursorRange { durable: 1, .. })
    ));
    assert!(matches!(
        r.advance(0),
        Err(RingError::CursorRange { cursor: 1, .. })
    ));
}

#[test]
fn topic_seqs_survive_a_drained_ring() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        for _ in 0..3 {
            r.append("t/a", b"x").expect("append");
        }
        r.commit().expect("commit");
        r.advance(3).expect("advance");
    }
    let mut r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert_eq!(r.last_seq("t/a"), Some(3));
    assert_eq!(r.append("t/a", b"y").expect("append").seq, 4);
}

#[test]
fn keyed_appends_refuse_old_keys_across_restarts() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        assert!(matches!(
            r.append_keyed("t/a", 5, b"5"),
            Ok(Keyed::Stored(_))
        ));
        assert_eq!(
            r.append_keyed("t/a", 5, b"5").expect("dup"),
            Keyed::Duplicate { last: 5 }
        );
        r.commit().expect("commit");
    }
    let mut r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert_eq!(
        r.append_keyed("t/a", 4, b"4").expect("old"),
        Keyed::Duplicate { last: 5 }
    );
    assert!(matches!(
        r.append_keyed("t/a", 6, b"6"),
        Ok(Keyed::Stored(_))
    ));
}

fn flip(path: &Path, off: u64) {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open slot");
    let mut b = [0u8; 1];
    f.read_exact_at(&mut b, off).expect("read byte");
    b[0] ^= 0xa5;
    f.write_all_at(&b, off).expect("write byte");
}

#[test]
fn recovery_stops_at_a_record_whose_hash_fails() {
    let d = tempfile::tempdir().expect("tempdir");
    let body = [7u8; 40];
    let rec_len;
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        for _ in 0..3 {
            r.append("t/a", &body).expect("append");
        }
        r.commit().expect("commit");
        rec_len = record_bytes((18 + 3 + body.len()) as u64);
    }
    // The first slot holds all three; damage the data of the third.
    flip(
        &d.path().join("slot-0.seg"),
        SLOT_HEADER + 2 * rec_len + RECORD_HEADER + 20,
    );
    let mut r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert_eq!(
        positions(&r),
        vec![1, 2],
        "the torn third record is not replayed"
    );
    assert_eq!(
        r.append("t/a", &body).expect("append").pos,
        3,
        "position 3 is reused"
    );
}

#[test]
fn stale_records_of_an_earlier_generation_are_never_replayed() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        for _ in 0..3 {
            r.append("t/a", b"old").expect("append");
        }
        r.commit().expect("commit");
        r.append("t/b", b"second slot is not needed")
            .expect("append");
        r.commit().expect("commit");
    }
    // Give slot 0 a newer generation's header over its old-generation records, as a reuse
    // whose records were never written would leave it.
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(d.path().join("slot-0.seg"))
        .expect("open slot");
    let mut h = [0u8; SLOT_HEADER as usize];
    h[..8].copy_from_slice(b"WRING002");
    h[8..16].copy_from_slice(&99u64.to_le_bytes());
    f.write_all_at(&h, 0).expect("write header");
    drop(f);
    let r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert!(
        positions(&r).is_empty(),
        "records of generation 1 under a generation-99 header"
    );
}

#[test]
fn retired_slots_replay_nothing() {
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        // Enough to fill more than one slot.
        for i in 0..200u32 {
            r.append("t/a", &i.to_le_bytes()).expect("append");
        }
        r.commit().expect("commit");
        r.advance(200).expect("advance");
        assert!(
            r.stats().retired >= 1,
            "closed slots are retired once published"
        );
    }
    let r = OrderedRing::open(d.path(), small()).expect("reopen");
    assert!(positions(&r).is_empty());
    assert_eq!(r.head(), 200);
}

#[test]
fn backpressure_when_full_and_room_after_publish() {
    let d = tempfile::tempdir().expect("tempdir");
    let c = cfg(2, 4096, WhenFull::Backpressure);
    let mut r = OrderedRing::open(d.path(), c).expect("open");
    let body = [1u8; 200];
    let mut n = 0u64;
    loop {
        match r.append("t/a", &body) {
            Ok(_) => n += 1,
            Err(RingError::Full) => break,
            Err(e) => panic!("unexpected {e:?}"),
        }
    }
    let per_slot = (4096 - SLOT_HEADER) / record_bytes(18 + 3 + body.len() as u64);
    assert_eq!(
        n,
        2 * per_slot,
        "the ring holds exactly slots × records per slot"
    );
    assert!(n * record_bytes(18 + 3 + 200) <= c.ring.capacity());
    r.commit().expect("commit");
    assert_eq!(r.backlog() as u64, n, "nothing was dropped");
    r.advance(per_slot).expect("publish the first slot");
    r.append("t/a", &body)
        .expect("room after the first slot is published");
}

#[test]
fn drop_oldest_counts_and_keeps_order() {
    let d = tempfile::tempdir().expect("tempdir");
    let c = cfg(3, 4096, WhenFull::DropOldest);
    let mut r = OrderedRing::open(d.path(), c).expect("open");
    let body = [2u8; 300];
    let total = 100u64;
    let mut dropped = 0;
    for _ in 0..total {
        dropped += r
            .append("t/a", &body)
            .expect("append never refuses")
            .dropped;
    }
    r.commit().expect("commit");
    assert!(dropped > 0, "a 12 KiB ring cannot hold 100 × 300 B");
    assert_eq!(r.stats().dropped, dropped);
    let left = positions(&r);
    assert_eq!(
        left.len() as u64 + dropped,
        total,
        "every record is either kept or counted"
    );
    assert_eq!(left.last(), Some(&total));
    assert!(
        left.windows(2).all(|w| w[1] == w[0] + 1),
        "the kept tail is contiguous"
    );
    drop(r);
    let r = OrderedRing::open(d.path(), c).expect("reopen");
    assert_eq!(positions(&r), left, "the same tail after a restart");
}

#[test]
fn oversized_records_and_topics_are_refused() {
    let d = tempfile::tempdir().expect("tempdir");
    let mut r = OrderedRing::open(d.path(), small()).expect("open");
    assert!(matches!(
        r.append("t/a", &[0u8; 5000]),
        Err(RingError::TooLarge { .. })
    ));
    let long = "t".repeat(cog_ring_core::MAX_TOPIC + 1);
    assert!(matches!(
        r.append(&long, b"x"),
        Err(RingError::TopicTooLong(_))
    ));
}

#[test]
fn bad_configs_are_refused() {
    let d = tempfile::tempdir().expect("tempdir");
    assert!(matches!(
        OrderedRing::open(d.path(), cfg(1, 4096, WhenFull::Backpressure)),
        Err(RingError::Config(_))
    ));
    assert!(matches!(
        OrderedRing::open(d.path(), cfg(2, 1000, WhenFull::Backpressure)),
        Err(RingError::Config(_))
    ));
}

#[test]
fn memory_storage_recovers_like_files() {
    let mut r = OrderedRing::with_storage(MemoryStorage::new(), small()).expect("open");
    for i in 0..40u32 {
        r.append("t/a", format!("m{i}").as_bytes()).expect("append");
    }
    r.commit().expect("commit");
    r.advance(25).expect("advance");
    // Reopen from the bytes a host would have saved.
    let mut saved = MemoryStorage::new();
    for (id, b) in r.storage().files() {
        saved.insert(id, b.to_vec());
    }
    let r = OrderedRing::with_storage(saved, small()).expect("reopen");
    assert_eq!(r.cursor(), 25);
    assert_eq!(positions(&r), (26..=40).collect::<Vec<_>>());
    assert_eq!(r.last_seq("t/a"), Some(40));
}

#[test]
fn committed_after_reads_ahead_without_moving_the_cursor() {
    let mut r = OrderedRing::with_storage(MemoryStorage::new(), small()).expect("open");
    for i in 0..10u32 {
        r.append("t/a", format!("m{i}").as_bytes()).expect("append");
    }
    r.commit().expect("commit");
    r.append("t/a", b"uncommitted").expect("append");
    r.advance(3).expect("advance");
    let ahead: Vec<u64> = r
        .committed_after(6, 100)
        .expect("read ahead")
        .iter()
        .map(|e| e.pos)
        .collect();
    assert_eq!(ahead, vec![7, 8, 9, 10], "committed only, past 6");
    let from_cursor: Vec<u64> = r
        .committed_after(0, 2)
        .expect("read")
        .iter()
        .map(|e| e.pos)
        .collect();
    assert_eq!(
        from_cursor,
        vec![4, 5],
        "below the cursor reads from the cursor"
    );
    assert_eq!(r.cursor(), 3);
}

#[test]
fn a_reused_slot_never_resurrects_records_of_its_earlier_life() {
    // Run 1 fills slot 0 with records of one size and publishes them all. Run 2 only
    // opens, which retires the slot (its header is zeroed). Run 3 writes fewer records of
    // the same size, so its tail lands on a record boundary of run 1. If run 3 reused run
    // 1's generation number, run 1's leftover records would validate and be read back
    // after the new ones.
    let d = tempfile::tempdir().expect("tempdir");
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("open");
        for i in 0..10u32 {
            r.append("t/a", &i.to_le_bytes()).expect("append");
        }
        r.commit().expect("commit");
        r.advance(10).expect("advance");
    }
    drop(OrderedRing::open(d.path(), small()).expect("reopen 1"));
    {
        let mut r = OrderedRing::open(d.path(), small()).expect("reopen 2");
        for i in 10..14u32 {
            r.append("t/a", &i.to_le_bytes()).expect("append");
        }
        r.commit().expect("commit");
    }
    let r = OrderedRing::open(d.path(), small()).expect("reopen 3");
    assert_eq!(positions(&r), vec![11, 12, 13, 14]);
}

#[test]
fn an_oversized_record_is_too_large_even_when_the_ring_is_full_and_drops_nothing() {
    for when_full in [WhenFull::Backpressure, WhenFull::DropOldest] {
        let d = tempfile::tempdir().expect("tempdir");
        let mut r = OrderedRing::open(d.path(), cfg(2, 4096, when_full)).expect("open");
        // Fill every slot with unpublished records: until the ring is full (backpressure)
        // or has dropped once (drop-oldest).
        loop {
            match r.append("t/a", &[1u8; 200]) {
                Ok(a) if a.dropped > 0 => break,
                Ok(_) => {}
                Err(RingError::Full) => break,
                Err(e) => panic!("unexpected {e:?}"),
            }
        }
        r.commit().expect("commit");
        let (backlog, dropped) = (r.backlog(), r.stats().dropped);
        let err = r.append("t/a", &[0u8; 5000]);
        assert!(
            matches!(err, Err(RingError::TooLarge { .. })),
            "{when_full:?}: {err:?}"
        );
        assert_eq!(r.backlog(), backlog, "{when_full:?}: nothing was retired");
        assert_eq!(
            r.stats().dropped,
            dropped,
            "{when_full:?}: nothing was dropped"
        );
    }
}

#[test]
fn a_second_writer_on_the_same_directory_is_refused_until_the_first_is_gone() {
    let d = tempfile::tempdir().expect("tempdir");
    let first = OrderedRing::open(d.path(), small()).expect("open");
    match OrderedRing::open(d.path(), small()) {
        Err(RingError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
        other => panic!("second writer: {:?}", other.map(|_| ())),
    }
    drop(first);
    OrderedRing::open(d.path(), small()).expect("reopen after the first writer is gone");
}
