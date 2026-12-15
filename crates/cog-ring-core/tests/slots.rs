//! The ring core on its own: reads re-verify, bad locations and slots are refused.
#![cfg(unix)]

use cog_ring_core::{RecordLoc, RingConfig, RingError, SlotRing};

fn cfg() -> RingConfig {
    RingConfig {
        slots: 2,
        slot_bytes: 4096,
    }
}

#[test]
fn appended_records_read_back_and_recover_in_order() {
    let d = tempfile::tempdir().expect("tempdir");
    let locs: Vec<RecordLoc> = {
        let (mut r, found) = SlotRing::open(d.path(), cfg()).expect("open");
        assert!(found.is_empty());
        let locs = (0..5u8)
            .map(|i| r.append(&[i; 10]).expect("append"))
            .collect();
        r.sync().expect("sync");
        locs
    };
    let (r, found) = SlotRing::open(d.path(), cfg()).expect("reopen");
    assert_eq!(found, locs, "recovered in append order");
    for (i, l) in found.iter().enumerate() {
        assert_eq!(r.read(*l).expect("read"), Some(vec![i as u8; 10]));
    }
}

#[test]
fn bogus_locations_and_slots_are_refused_not_panicked_on() {
    let d = tempfile::tempdir().expect("tempdir");
    let (mut r, _) = SlotRing::open(d.path(), cfg()).expect("open");
    let l = r.append(b"x").expect("append");
    for bad in [
        RecordLoc { data_off: 0, ..l },
        RecordLoc {
            data_off: 4090,
            len: 100,
            ..l
        },
        RecordLoc { slot: 9, ..l },
        RecordLoc {
            generation: l.generation + 1,
            ..l
        },
    ] {
        assert_eq!(r.read(bad).expect("read"), None, "{bad:?}");
    }
    assert!(matches!(r.retire(9), Err(RingError::Config(_))));
    r.retire(l.slot).expect("retire");
    assert_eq!(
        r.read(l).expect("read retired"),
        None,
        "a retired record is gone"
    );
}
