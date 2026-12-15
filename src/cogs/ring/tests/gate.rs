//! The reader gate over a real ring: hold, pass, rewind, replay.

use cog_ring::gate::{Gate, Pace, Readers, observe};
use cog_ring_core::{MemoryStorage, OrderedConfig, OrderedRing, RingConfig, WhenFull};
use serde_json::json;

fn ring(n: u32) -> OrderedRing<MemoryStorage> {
    let cfg = OrderedConfig {
        ring: RingConfig {
            slots: 4,
            slot_bytes: 8192,
        },
        when_full: WhenFull::Backpressure,
    };
    let mut r = OrderedRing::with_storage(MemoryStorage::new(), cfg).expect("open");
    for i in 0..n {
        r.append("k/s", format!("m{i}").as_bytes()).expect("append");
    }
    r.commit().expect("commit");
    r
}

/// Publishes everything the gate hands out at `now`; returns the positions.
fn publish(
    g: &mut Gate,
    r: &mut OrderedRing<MemoryStorage>,
    now: u64,
    readers: Readers,
) -> Vec<u64> {
    let batch = g.tick(r, now, readers, 100).expect("tick");
    let pos: Vec<u64> = batch.iter().map(|e| e.pos).collect();
    for p in &pos {
        g.sent(*p, now);
    }
    pos
}

#[test]
fn the_cursor_passes_only_after_the_hold_with_readers_present() {
    let mut r = ring(5);
    let mut g = Gate::new(1000);
    assert_eq!(
        publish(&mut g, &mut r, 0, Readers::Present),
        vec![1, 2, 3, 4, 5]
    );
    assert_eq!(
        publish(&mut g, &mut r, 500, Readers::Present),
        Vec::<u64>::new()
    );
    assert_eq!(r.cursor(), 0, "held, not passed");
    publish(&mut g, &mut r, 1000, Readers::Present);
    assert_eq!(r.cursor(), 5, "passed after the hold");
    assert_eq!(g.in_flight(), 0);
}

#[test]
fn a_dropped_reader_rewinds_and_replays_from_the_cursor_only() {
    let mut r = ring(4);
    let mut g = Gate::new(1000);
    publish(&mut g, &mut r, 0, Readers::Present); // 1..=4 at t=0
    publish(&mut g, &mut r, 1000, Readers::Present); // cursor -> 4
    assert_eq!(r.cursor(), 4);
    for i in 4..8 {
        r.append("k/s", format!("m{i}").as_bytes()).expect("append");
    }
    r.commit().expect("commit");
    assert_eq!(
        publish(&mut g, &mut r, 1100, Readers::Present),
        vec![5, 6, 7, 8]
    );
    // The reader drops before the hold ends: nothing passes, nothing goes out.
    assert!(publish(&mut g, &mut r, 1200, Readers::Missing).is_empty());
    assert_eq!(r.cursor(), 4);
    assert_eq!(g.rewinds(), 1);
    // Readers back: the replay starts right past the cursor and never at or below it.
    assert_eq!(
        publish(&mut g, &mut r, 1300, Readers::Present),
        vec![5, 6, 7, 8]
    );
    publish(&mut g, &mut r, 2300, Readers::Present);
    assert_eq!(r.cursor(), 8);
}

#[test]
fn uncommitted_messages_are_never_published() {
    let mut r = ring(2);
    r.append("k/s", b"late").expect("append");
    let mut g = Gate::new(0);
    assert_eq!(publish(&mut g, &mut r, 0, Readers::Present), vec![1, 2]);
    r.commit().expect("commit");
    assert_eq!(publish(&mut g, &mut r, 1, Readers::Present), vec![3]);
    publish(&mut g, &mut r, 2, Readers::Present);
    assert_eq!(r.cursor(), 3, "hold 0 passes on the next tick");
}

#[test]
fn reader_counts_from_a_list_answer() {
    let list = json!({"topics": [
        {"topic": "fleet.raw/ring-in", "subscribers": 1, "drops": 3},
        {"topic": "fleet.state/gw", "subscribers": 0},
        {"topic": "fleet.durable/a", "subscribers": 2},
        {"topic": "fleet.durable/b", "subscribers": 1, "drops": 4},
    ]});
    let g = |t: &str, n: usize| vec![(t.to_owned(), n)];
    assert_eq!(
        observe(&list, &g("fleet.raw/ring-in", 1)).readers,
        Readers::Present
    );
    assert_eq!(
        observe(&list, &g("fleet.raw/ring-in", 2)).readers,
        Readers::Missing
    );
    assert_eq!(
        observe(&list, &g("fleet.state/gw", 1)).readers,
        Readers::Missing
    );
    assert_eq!(
        observe(&list, &g("fleet.durable/*", 1)).readers,
        Readers::Present
    );
    assert_eq!(
        observe(&list, &g("fleet.durable/*", 2)).readers,
        Readers::Missing
    );
    assert_eq!(
        observe(&list, &g("never.published/x", 1)).readers,
        Readers::Present,
        "no row yet: the first publish creates it and the hold catches zero readers"
    );
    let both = vec![
        ("fleet.raw/ring-in".to_owned(), 1),
        ("fleet.state/gw".to_owned(), 1),
    ];
    assert_eq!(observe(&list, &both).readers, Readers::Missing);
    assert_eq!(observe(&json!({}), &both).readers, Readers::Present);
    assert_eq!(observe(&list, &g("fleet.raw/ring-in", 1)).drops, 3);
    assert_eq!(observe(&list, &g("fleet.durable/*", 1)).drops, 4);
}

#[test]
fn pace_halves_on_drops_and_grows_back() {
    let mut p = Pace::new(128, 1000);
    p.spent(100);
    assert_eq!(p.left(), 28);
    p.period(true);
    assert_eq!((p.quota(), p.left()), (64, 64));
    for _ in 0..200 {
        p.period(false);
    }
    assert_eq!(p.quota(), 1000);
    for _ in 0..20 {
        p.period(true);
    }
    assert_eq!(p.quota(), 1, "never zero");
}
