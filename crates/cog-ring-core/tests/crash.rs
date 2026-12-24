//! Crash tests with the `RING_PAUSE_AT` hook.
//!
//! The test binary runs itself as a child (`crash_child`) that appends messages to an
//! ordered ring, commits, logs what it acknowledged, and pumps to a publisher that logs every
//! publish with an fsync (the next hop). The hook freezes the child at one step; the parent
//! SIGKILLs it there, reopens the ring, pumps the rest, and checks:
//!
//! - no loss: every acknowledged message was published, before or after the crash;
//! - no replay past the cursor: the replay starts at cursor + 1 and is ordered and unique;
//! - the cursor never ran ahead of the publisher.
//!
//! SIGKILL keeps the page cache, so this proves the protocol (what is acknowledged, what
//! the cursor covers, what replays) and not fsync against power loss; torn bytes are
//! covered by the corruption tests in `ordered.rs` and the cursor's unit tests.
#![cfg(unix)]

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cog_ring_core::{Entry, OrderedConfig, OrderedRing, RingConfig, WhenFull};

const CHILD_DIR: &str = "WEFTOS_RING_CRASH_DIR";
const MESSAGES: u32 = 300;
const COMMIT_EVERY: u32 = 5;
const PUMP_BATCH: usize = 7;

fn cfg() -> OrderedConfig {
    // Small slots so the run crosses slot seals and retirements.
    OrderedConfig {
        ring: RingConfig {
            slots: 6,
            slot_bytes: 4096,
        },
        when_full: WhenFull::Backpressure,
    }
}

/// Appends "pos seq topic body" lines with an fsync each: a durable next hop.
struct LogPublisher {
    file: std::fs::File,
}

impl LogPublisher {
    fn open(path: &Path) -> Self {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open publish log");
        Self { file }
    }
}

impl LogPublisher {
    fn publish(&mut self, e: &Entry) -> std::io::Result<()> {
        let body = String::from_utf8_lossy(&e.body).into_owned();
        writeln!(self.file, "{} {} {} {body}", e.pos, e.seq, e.topic)?;
        self.file.sync_data()
    }
}

fn append_line(path: &Path, line: &str) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open log");
    writeln!(f, "{line}").expect("write log");
    f.sync_data().expect("sync log");
}

/// The child half. Does nothing unless the parent set `WEFTOS_RING_CRASH_DIR`.
#[test]
fn crash_child() {
    let Ok(dir) = std::env::var(CHILD_DIR) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let mut ring = OrderedRing::open(dir.join("ring"), cfg()).expect("open ring");
    let mut publisher = LogPublisher::open(&dir.join("published.log"));
    let mut batch = Vec::new();
    for i in 0..MESSAGES {
        let topic = format!("fleet.state/amr-{}", i % 4);
        ring.append(&topic, format!("m{i}").as_bytes())
            .expect("append");
        batch.push(i);
        if batch.len() as u32 == COMMIT_EVERY {
            ring.commit().expect("commit");
            for m in batch.drain(..) {
                append_line(&dir.join("acked.log"), &format!("m{m}"));
            }
            ring.pump(PUMP_BATCH, |e| publisher.publish(e))
                .expect("pump");
        }
    }
    append_line(&dir.join("acked.log"), "done");
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// (pos, body) of each line of a publish log.
fn published(path: &Path) -> Vec<(u64, String)> {
    read_lines(path)
        .iter()
        .map(|l| {
            let mut it = l.splitn(4, ' ');
            let pos = it.next().and_then(|p| p.parse().ok()).expect("pos");
            let body = it.nth(2).expect("body").to_owned();
            (pos, body)
        })
        .collect()
}

fn crash_at(point: &str) {
    let d = tempfile::tempdir().expect("tempdir");
    let mark = d.path().join("mark");
    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_DIR, d.path())
        .env(cog_ring_core::ENV_PAUSE_AT, point)
        .env(cog_ring_core::ENV_PAUSE_MARK, &mark)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn child");
    let t0 = Instant::now();
    while !mark.exists() {
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "child never reached {point}"
        );
        if let Some(st) = child.try_wait().expect("poll child") {
            panic!("child exited ({st}) before reaching {point}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().expect("SIGKILL child");
    child.wait().expect("reap child");

    let acked: BTreeSet<String> = read_lines(&d.path().join("acked.log"))
        .into_iter()
        .collect();
    assert!(
        !acked.contains("done"),
        "{point}: the child must die mid-run"
    );
    assert!(
        acked.len() >= 20,
        "{point}: the child acknowledged too little to prove anything"
    );
    let before = published(&d.path().join("published.log"));

    let mut ring = OrderedRing::open(d.path().join("ring"), cfg()).expect("reopen");
    let cursor = ring.cursor();
    let before_pos: BTreeSet<u64> = before.iter().map(|(p, _)| *p).collect();
    assert!(
        (1..=cursor).all(|p| before_pos.contains(&p)),
        "{point}: cursor {cursor} ran ahead of the publisher"
    );

    let replay_log = d.path().join("replay.log");
    let mut p = LogPublisher::open(&replay_log);
    while ring.pump(64, |e| p.publish(e)).expect("replay pump") > 0 {}
    let replay = published(&replay_log);
    let replay_pos: Vec<u64> = replay.iter().map(|(p, _)| *p).collect();
    if let Some(&first) = replay_pos.first() {
        assert_eq!(
            first,
            cursor + 1,
            "{point}: replay starts right past the cursor"
        );
    }
    assert!(
        replay_pos.windows(2).all(|w| w[1] == w[0] + 1),
        "{point}: replay is in order with no duplicates: {replay_pos:?}"
    );

    let delivered: BTreeSet<&str> = before
        .iter()
        .chain(&replay)
        .map(|(_, b)| b.as_str())
        .collect();
    let lost: Vec<&String> = acked
        .iter()
        .filter(|m| !delivered.contains(m.as_str()))
        .collect();
    assert!(
        lost.is_empty(),
        "{point}: acknowledged but never published: {lost:?}"
    );

    // A republish (at-least-once) can only cover entries past the cursor.
    for (pos, _) in &replay {
        assert!(
            *pos > cursor,
            "{point}: position {pos} at or below the cursor replayed"
        );
    }
}

#[test]
fn crash_mid_append() {
    crash_at("append:43");
}

#[test]
fn crash_after_commit_before_ack() {
    crash_at("commit:9");
}

#[test]
fn crash_mid_publish() {
    crash_at("publish:31");
}

#[test]
fn crash_mid_cursor_write() {
    crash_at("cursor-written:6");
}

#[test]
fn crash_after_cursor_sync_before_retire() {
    crash_at("cursor-synced:6");
}
