# cog-ring-core

A durable, ordered ring buffer on preallocated files, for one writer.

You append records with a topic and a sequence number. You commit them, and only then
acknowledge the sender. A reader takes records in order and moves a durable cursor past the
ones it has handled. After a crash or a restart, every committed record past the cursor
comes back in the same order, and nothing at or below the cursor does.

The ring is bounded. When it is full it either refuses the append, so the sender can be told
to retry, or it discards the oldest slot and counts what it lost. You choose which when you
open it.

It has two dependencies, `sha2` and `thiserror`. It has no async runtime, no `unsafe` and no
WeftOS or cogbus dependency. Bytes reach the disk only through a small `Storage` trait, so
the same code runs on files, in memory, and on `wasm32`.

This is the core of the ring cog (`src/cogs/ring`). Nothing in it needs the cog.

## What it guarantees

- A record is durable once `commit()` returns, on a disk that honours fsync.
- A crash can repeat a record. It can also lose a record that was appended but not yet
  committed. It cannot lose a committed record that is past the cursor. This is
  at-least-once delivery: dedupe on your own key.
- Recovery returns records in append order, and only records whose SHA-256 and generation
  check out. A torn write at the end of a slot is ignored.
- The cursor is two alternating fsynced copies. A write torn by a crash leaves the
  previous copy intact.
- Under `WhenFull::Backpressure` an append that does not fit fails with `RingError::Full`
  and nothing is dropped.
- Under `WhenFull::DropOldest` every dropped record is counted.
- A second writer on the same directory is refused while the first is alive.

## What it does not guarantee

- **Power loss.** The kill tests use SIGKILL, which keeps the page cache. They prove the
  ordering of appends, commits, publishes and cursor writes. They do not prove that the disk
  keeps what fsync says it keeps. No power-cut test has been run.
- **One cursor per ring.** The cursor is ring-wide, not per topic and not per reader. A
  record that cannot be handled holds up every record behind it. Use one ring per stream
  that needs its own pace.
- **Requeue moves only the head.** There is no operation that moves one record to the end
  of the queue as a single step. The safe pattern is below, and it can only repeat, never
  lose. It works only on the first unpublished record.
- **Bit rot.** If a record in the middle of a slot is damaged, replay of that slot stops
  there without an error and the later records of the slot are not returned.
- **Many writers, many readers.** One writer and one reader at a time.
- **Windows and WASI files.** `FileStorage` is Unix only. See Storage.

## Quick start

```rust
use cog_ring_core::{Keyed, MemoryStorage, OrderedConfig, OrderedRing, RingConfig, RingError};

fn main() -> Result<(), RingError> {
    let cfg = OrderedConfig {
        ring: RingConfig { slots: 2, slot_bytes: 4096 },
        ..OrderedConfig::default()
    };
    let mut ring = OrderedRing::with_storage(MemoryStorage::new(), cfg)?;

    // Sender-numbered messages: a redelivery is recognised and not stored twice.
    for seq in [1, 2, 2] {
        match ring.append_keyed("sends/bot-1", seq, b"payload")? {
            Keyed::Stored(a) => println!("stored at position {}", a.pos),
            Keyed::Duplicate { last } => println!("duplicate, topic is at {last}"),
        }
    }
    ring.commit()?; // now it is on disk; acknowledge the sender

    // Read a batch, handle it, release what was handled.
    let batch = ring.unpublished(100)?;
    for entry in &batch {
        println!("{} #{}: {} bytes", entry.topic, entry.seq, entry.body.len());
    }
    if let Some(last) = batch.last() {
        ring.advance(last.pos)?;
    }
    Ok(())
}
```

On disk, open a directory instead of a `MemoryStorage`. The first call creates the files.
The second call, after a restart, recovers them.

```rust,no_run
use cog_ring_core::{OrderedConfig, OrderedRing, RingError};

fn main() -> Result<(), RingError> {
    let mut ring = OrderedRing::open("/var/lib/example/ring", OrderedConfig::default())?;
    println!("replaying {} records past cursor {}", ring.backlog(), ring.cursor());
    ring.append("jobs/a", b"work")?;
    ring.commit()?;
    Ok(())
}
```

### Putting the head record back at the end

A record that cannot be handled yet (an await that is not ready, a send that needs a
retry) can be moved to the tail. Append the copy, commit it, then advance past the
original, in that order. A crash between the steps leaves both the original and the copy,
so the record repeats. It is never lost. Dedupe on your own key.

```rust
use cog_ring_core::{MemoryStorage, OrderedConfig, OrderedRing, RingConfig, RingError};

fn main() -> Result<(), RingError> {
    let cfg = OrderedConfig {
        ring: RingConfig { slots: 2, slot_bytes: 4096 },
        ..OrderedConfig::default()
    };
    let mut ring = OrderedRing::with_storage(MemoryStorage::new(), cfg)?;
    ring.append("awaits/bot-1", b"not ready")?;
    ring.append("awaits/bot-1", b"ready")?;
    ring.commit()?;

    let head = ring.unpublished(1)?.remove(0);
    // Only the head may be requeued: advance() releases everything at or below it.
    assert_eq!(head.pos, ring.cursor() + 1);
    ring.append(&head.topic, &head.body)?; // 1. the copy goes to the tail
    ring.commit()?;                        // 2. and is durable
    ring.advance(head.pos)?;               // 3. only now release the original

    let next = ring.unpublished(10)?;
    assert_eq!(next[0].body, b"ready");
    assert_eq!(next[1].body, b"not ready");
    Ok(())
}
```

The copy gets a new position and a new seq. The consumer chapter,
`docs/guides/durable-ring-consumer.md`, goes through a complete example with a record that
carries a nonce.

## The Storage trait

All disk access goes through `Storage`: open a file, positional read and write, set the
length, `sync` a file, and `sync_created` for new files. Two implementations are provided.

| Type | Where | Use |
|---|---|---|
| `FileStorage` | `cfg(unix)` | A ring in a directory. fsync on `sync`, a directory fsync on `sync_created`, and an exclusive lock on `writer.lock` for as long as it lives. |
| `MemoryStorage` | everywhere | Tests, and `wasm32` hosts. `files()` gives the bytes to persist and `insert()` puts them back. It never fails. |

To run on Windows, in a browser, or on a blob store, implement `Storage`. The rules a
backend must keep are in the trait's documentation. The most important: after `sync`
returns `Ok`, the writes are durable, and a failed `sync` is never retried into success.

`cog-ring-core` builds for `wasm32-unknown-unknown` and for `x86_64-pc-windows-gnu` without
`FileStorage`. It is checked for both.

## What is on disk

A ring directory holds the following. The files are created at full size on first open.

| File | Content |
|---|---|
| `slot-0.seg` .. `slot-N.seg` | The slots: `slots` files of `slot_bytes` each |
| `cursor.a`, `cursor.b` | Two alternating copies of the cursor and the per-topic last seqs |
| `writer.lock` | Held with an advisory lock while a writer has the ring open |

The ring's size on disk is `slots x slot_bytes` plus two small cursor files. It does not
grow. The format is described in `docs/guides/durable-ring.md`.

## Configuration

`OrderedConfig { ring: RingConfig { slots, slot_bytes }, when_full }`

| Setting | Default | Limits |
|---|---|---|
| `slots` | 8 | at least 2 |
| `slot_bytes` | 1 MiB | at least 4096, a multiple of 8, at most 4 GiB - 1 |
| `when_full` | `Backpressure` | `Backpressure` or `DropOldest` |

The largest record is a slot minus 64 bytes of slot header, 48 bytes of record header and
the 18-byte key plus the topic. Reopen a ring with the settings it was created with.

## Errors

`RingError` is `#[non_exhaustive]`, so match with a wildcard arm.

| Error | Meaning | What to do |
|---|---|---|
| `Full` | Every slot holds unpublished records (backpressure) | Tell the sender to retry later; `advance` frees room |
| `TooLarge` | The record cannot fit an empty slot | Never retry; make slots bigger or the record smaller |
| `TopicTooLong` | Topic over 1024 bytes | Fix the caller |
| `CursorRange` | `advance` to a position behind the cursor or past the committed head | A caller bug |
| `Poisoned` | An fsync failed earlier | Drop the ring and reopen; it recovers from what is on disk |
| `Io` | A file operation failed. `WouldBlock` from `open` means another writer holds the directory | Depends on the cause |
| `Corrupt` | Valid records contradict each other | Do not open this directory again unattended; see the guide |
| `Gone` | A record read back no longer matches its hash | See the troubleshooting section of the guide |
| `Config` | Settings not usable | Fix the settings |

## Features, MSRV, licence

- **Features:** none. Everything is always on; `FileStorage` is compiled on Unix targets.
- **MSRV:** Rust 1.95, edition 2024. The repository pins 1.95 in `rust-toolchain.toml`. The
  lock uses `std::fs::File::try_lock`, which needs 1.89.
- **Licence:** MIT OR Apache-2.0.
- **Publishing:** `publish = false`. Take it as a git dependency pinned by revision:

  ```toml
  cog-ring-core = { git = "https://github.com/WeftOS/weftos-cogs", rev = "<commit>" }
  ```

  The guide lists what changing `publish` would take.

## More

- Design, file format, crash model, operations and troubleshooting:
  `docs/guides/durable-ring.md`
- How a host uses it, with a worked example: `docs/guides/durable-ring-consumer.md`
- The decision record: WeftOS `docs/adr/adr-122-cog-data-plane-broker.md`, section 15
- The cog built on it: `src/cogs/ring`
