# The durable ring: design, format and operation

This guide covers `crates/cog-ring-core`, the storage-generic durable ring, and how to run
it. The ring cog (`src/cogs/ring`) is built on it; see [the ring cog](../cogs/ring.md). A
host that uses the ring directly should read [how a consumer uses it](durable-ring-consumer.md)
after this.

The decision record is WeftOS `docs/adr/adr-122-cog-data-plane-broker.md`, section 15
("Durable edges: the ring cog"). It says why the ring exists and why it lives in this
repository. This guide says how it works.

Contents: [what it is](#what-it-is) / [files and format](#files-and-format) /
[recovery](#recovery) / [the crash model](#the-crash-model) /
[full rings](#full-rings-and-the-two-policies) / [keys and ordering](#keys-batches-and-ordering) /
[directory layout](#one-directory-per-principal-and-bot) / [operations](#operations) /
[failure modes](#failure-modes) / [troubleshooting](#troubleshooting) /
[what is not verified](#what-is-not-verified) / [dependency options](#using-it-from-another-repository)

## What it is

A ring holds records on disk between a writer that has been told "stored" and a reader that
has finished with them. It is a queue with a fixed size, a durable read position, and an
order.

There are two layers in the crate.

- `SlotRing` is the lower layer. It owns `slots` preallocated files, appends hashed records
  to the open one, syncs them in groups, and retires a slot when its records are no longer
  needed. It knows append order and nothing else.
- `OrderedRing` is the layer to use. It gives every record a ring-wide position and a
  per-topic sequence number, keeps a durable cursor, replays everything past the cursor on
  open, and applies the policy for a full ring.

One writer and one reader at a time use one ring. The reader is usually the same thread:
append, commit, read, handle, advance.

## Files and format

A ring is a directory. `FileStorage` creates these files; another `Storage` backend keeps
the same logical files somewhere else.

| File | Size | Content |
|---|---|---|
| `slot-<i>.seg`, `i` from 0 to `slots - 1` | `slot_bytes` each, fixed | Slot header and records |
| `cursor.a`, `cursor.b` | tens of bytes, plus the topic names | Alternating copies of the cursor |
| `writer.lock` | empty | Advisory lock, held while a writer has the ring open |

Slot files are written with real zeros at creation, so a later write never extends a file
and a full disk shows up when the ring is created, not in the middle of a commit.

### Slot header (64 bytes)

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | Magic `WRING002` |
| 8 | 8 | Generation, u64 little-endian. 0 means the slot is free |
| 16 | 8 | In a retired slot only: the generation the slot last held. Otherwise 0 |
| 24 | 40 | Zero |

The magic and slot header layout are those of the seed-store write-behind ring (WeftOS
ADR-131). Do not assume the two are byte-compatible: the record hash differs.

### Record

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Magic, u32 little-endian `0x52454331` |
| 4 | 4 | Data length, u32 little-endian |
| 8 | 8 | Generation of the slot the record was written under |
| 16 | 32 | SHA-256 of the data |
| 48 | n | Data |
| 48 + n | 0 to 7 | Zero padding to a multiple of 8. Not hashed |

Records follow the slot header one after another, with no index.

### Ordered record data

The data of an `OrderedRing` record is a key followed by the body you appended:

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | Position, ring-wide, from 1, u64 little-endian |
| 8 | 8 | Seq, per topic, from 1 |
| 16 | 2 | Topic length, u16 little-endian. At most 1024 |
| 18 | t | Topic, UTF-8 |
| 18 + t | rest | Body, exactly the bytes appended |

So each record costs 48 + 18 + topic length + body length, rounded up to 8, and each slot
loses 64 bytes to its header. A body can be at most `slot_bytes - 64 - 66 - topic length`.

### Cursor copy

| Field | Size |
|---|---|
| Magic `WCURSOR1` | 8 |
| Counter, u64 | 8 |
| Position, u64 | 8 |
| Topic count, u32 | 4 |
| Per topic: name length u16, name, last seq u64 | 10 + name length |
| SHA-256 of everything above | 32 |

A write goes to the copy that is not the newest valid one: truncate it, write it, fsync it.
The counter says which copy is newer. A copy larger than 64 MiB is treated as invalid.

The cursor holds the position, and it also holds the last seq of every topic, taken from
committed records. That is what lets `append_keyed` keep refusing old seqs after the
records themselves are gone. It also means the cursor file is rewritten whole on every
advance, so its cost grows with the number of topics. Keep topics few (hundreds, not
millions).

### Generations

Every time a slot is opened for appends it gets a new generation number, one more than any
used before. A record is valid only if its generation equals its slot's header and its data
hashes to its hash. That is what keeps the bytes of an earlier use of the slot from being
read as records after the slot is reused: they carry an older generation.

This only works if a generation number is never used twice. A retired slot therefore keeps
its last generation in bytes 16 to 24 of its header, and an open continues counting from
the highest it finds. An earlier build of this code zeroed the whole header and restarted
at 1 after a restart in which nothing was left. After two restarts with an empty ring, a
new slot could be opened with generation 1 over old generation-1 records that lined up on a
record boundary, and the ring then refused to open with `Corrupt("position N follows M")`.
It is fixed, and `a_reused_slot_never_resurrects_records_of_its_earlier_life` in
`tests/ordered.rs` pins it. A slot retired by that earlier build has an all-zero header and
carries no memory; the crate has not shipped in a release, so no such data should exist.

### Slot life

A slot is free, open or sealed.

1. Free to open: a header with a new generation is written and fsynced before any record
   goes in. A record that survives a crash is therefore always under the header it was
   written for.
2. Open: appends go here, one `write` per record. One slot is open at a time.
3. Sealed: when the next record does not fit, the open slot is fsynced and sealed, then the
   next free slot opens. Sealing fsyncs first, so a later slot can hold records only if
   every earlier slot's records are intact.
4. Retired: when every record in a sealed slot is at or below the cursor, its header is
   rewritten without a generation (keeping the last number) and fsynced. The slot is free
   again.

## Recovery

`OrderedRing::open` does this, in order:

1. Creates missing slot files at full size, and refuses files larger than `slot_bytes`.
2. Scans each slot: if the header has the magic and a non-zero generation, reads records
   until the first one whose magic, generation, length or hash is wrong, or that would run
   past the slot. Everything after that point in the slot is ignored. This is how a torn
   write at the end of a slot disappears.
3. Orders the found records by (generation, offset), which is append order, and checks that
   their positions strictly increase. If they do not, open fails with `Corrupt`.
4. Reads both cursor copies and takes the valid one with the higher counter. If neither is
   valid the cursor is zero.
5. Drops records at or below the cursor. The rest are pending again, in order.
   `stats().replayed` counts them.
6. Retires every sealed slot whose records are all at or below the cursor.

Every slot that holds valid records is sealed on open. New appends go to a fresh slot, so
the damaged tail of a slot is never written past.

Positions continue from the larger of the cursor and the highest recovered position. If a
crash lost uncommitted records, their positions are handed out again to new records.

## The crash model

The cycle is: append, commit, acknowledge, read, deliver, advance.

| Step | What is durable afterwards |
|---|---|
| `append` | Nothing. The record is written to the file but not synced |
| `commit` | Every record appended so far. This is the point at which the writer may acknowledge |
| Delivery | Nothing about the ring. This is the reader's own step |
| `advance(pos)` | The cursor at `pos`. Records at or below it will not come back |
| Slot retirement | Space only. A crash before it is repaired on the next open |

What a crash at each point can do:

| Crash point | Result after restart |
|---|---|
| During `append`, before `commit` | The record may be there or not. If the write was torn it is cut off by the hash check. The sender was not acknowledged, so it still holds the message |
| After `commit`, before the acknowledgement reaches the sender | The record is there. The sender retries and the ring now holds it twice, unless the retry uses `append_keyed`, which refuses the repeat |
| After delivery, before `advance` | The record comes back and is delivered again |
| During the cursor write | The previous cursor copy is intact. The reader sees the same records as if `advance` had not run |
| After the cursor is synced, before slots are retired | The next open retires them |

So a crash can **repeat** a record and can **lose an uncommitted** one. It cannot lose a
committed record that is past the cursor. Consumers must be able to handle a repeat: key
the work on something in the record, such as a nonce or an id.

A record the writer was never told about (appended, not committed, crash) is not a loss by
this model. The writer must treat "not acknowledged" as "not stored".

### Putting a record back at the end

There is no single operation for it. The safe order is:

1. Append the copy.
2. `commit`.
3. `advance` past the original.

A crash between 2 and 3 leaves both: a repeat, never a loss. A crash between 1 and 2 leaves
only the original. Never advance before the copy is committed.

Because `advance(pos)` releases everything at or below `pos`, only the first unpublished
record, the head, can be requeued this way. Requeueing a record behind the head would
release the records in front of it without handling them. If those records matter, use a
separate ring.

### What the kill tests prove

`tests/crash.rs` starts a child that appends, commits, publishes to a fsynced log and
advances. It sets `RING_PAUSE_AT=<point>:<n>` so the child stops forever at one step,
then the parent sends SIGKILL, reopens the ring, finishes the pumping and checks that:

- every acknowledged message was published, before or after the crash;
- the replay starts at cursor + 1, in order, with no repeats among the replayed records;
- the cursor never ran ahead of the publisher.

The points are `append`, `commit`, `publish`, `cursor-written` and `cursor-synced`.

SIGKILL stops the process but keeps the operating system's page cache, so the files hold
everything the process wrote, synced or not. The tests prove the order of operations and
the recovery logic. They do **not** prove that data survives a power cut, that fsync is
honoured by the disk, or that a torn sector looks the way the tests tear it. See
[what is not verified](#what-is-not-verified).

The `RING_PAUSE_AT` hook is a public function (`pause_point`) in the library. If the
variable is set in a production process the ring will stop forever at that step. Do not set
it outside tests.

## Full rings and the two policies

A ring is full when the open slot cannot take the next record and no slot is free. A slot
is free only when every record in it is at or below the cursor. A ring can therefore be
full while holding less than its capacity: the unused end of each slot is wasted.

A record that can never fit (larger than a slot) is refused with `TooLarge` before anything
else happens. It is not `Full`, retrying cannot help, and it never costs a slot.

**Backpressure** (the default). `append` returns `RingError::Full`. Nothing is dropped and
nothing is changed. The writer should refuse the sender with an answer the sender can retry
(the ring cog answers `busy`). When `advance` frees a slot the same append succeeds. This
is the policy for anything that must not be lost silently.

**DropOldest**. `append` retires the oldest slot, with every unpublished record in it, and
carries on. The loss unit is a whole slot, so one append can drop many records. The number
is in `Appended::dropped` and the running total in `Stats::dropped`. Records dropped this
way are gone whether or not they were committed. The cursor does not move, so positions
skip. Per-topic seqs are kept, so a redelivery of a dropped message is still refused as a
duplicate. Use it for data where the newest matters more than the oldest, and always read
the counter. With more slots each drop loses less, so give a DropOldest ring at least 8.

## Keys, batches and ordering

Positions are ring-wide and start at 1. Seqs are per topic and start at 1.

`append(topic, body)` takes the topic's next seq. `append_keyed(topic, seq, body)` takes
the seq from the sender and returns `Keyed::Duplicate { last }`, writing nothing, if `seq`
is at or below the topic's last seq. It assumes a sender that numbers its messages in
order: a message that arrives late, after a higher seq was stored, is also refused. Seqs
may skip.

A seq counts from the moment of the append, but is only remembered across a crash once the
record is committed. After a crash, a seq whose record was lost may be given out again.
That matches the rule that uncommitted means not stored.

To read:

| Call | Returns |
|---|---|
| `unpublished(max)` | Up to `max` committed entries past the cursor, in position order |
| `committed_after(after, max)` | The same, from a position above `after`. An `after` below the cursor reads from the cursor |
| `pump(max, f)` | Calls `f` on each entry of a batch; advances past the last one that succeeded; stops at the first failure |

None of the first two moves the cursor. Records that are appended and not committed are
never returned. Each read re-verifies the record's hash, so a read costs a disk read and a
SHA-256.

`pump` is at-least-once: a crash after `f` and before the cursor write repeats the batch.

## One directory per principal and bot

The core has no concept of a principal or a bot. Isolation is the directory you give it.
Use one ring directory per stream that needs its own pace, which in a multi-tenant host
means per principal, bot and kind of traffic:

```text
<root>/<principal>/<bot>/<kind>/        slot-0.seg ... cursor.a cursor.b writer.lock
```

Rules that follow from the design:

- **One cursor per directory.** If a stuck record on one stream must not hold up another,
  they need separate directories. Host input, deferred work and drafts are separate rings
  for that reason, and also because drafts can use `DropOldest` while sends use
  `Backpressure`.
- **Never build a path from an unescaped id.** A principal or bot id with `..`, a
  separator or a case-folding collision escapes its directory or shares one. Escape every
  segment (percent-encode, or hash with a fixed-length prefix) before joining.
- **Cost per ring.** Every ring is `slots x slot_bytes` on disk from the first open (8 MiB
  with the defaults) and holds `slots + 3` open files. Do not give a thousand small bots
  8 MiB each; a ring of 2 slots of 64 KiB is legal and cheap. Watch the open-file limit.
- **The lock is per directory.** Two rings in two directories never contend. Two writers on
  one directory do: the second `open` fails with `WouldBlock`.
- **No cross-ring reads.** Nothing in the crate lets one ring read another's directory.
  Keep file permissions on `<root>/<principal>` to the owning service user.

## Operations

### Sizing

- `slot_bytes` should be at least 16 times the largest record. The space left at the end of
  a slot is wasted, and the waste is at most one record per slot.
- Capacity is `slots x slot_bytes`. Size it for the longest the reader may stay away times
  the rate of writes, and double it. Check `backlog()` and `head() - cursor()` against it.
- With `Backpressure`, 4 slots is the least that is comfortable: one open, one being
  drained, two spare. With `DropOldest`, use 8 or more.
- A reader that never advances fills the ring in `capacity / record size` records, then
  `Full`. That is the design working.

### Cost

Appends are cheap: one write. `commit` is the cost: one fsync per slot with new data, which
is normally one. Commit once per batch, not once per record. `advance` writes and fsyncs
the cursor file, and fsyncs each slot it retires, so advance once per batch as well. A
`commit` with nothing new does nothing.

Memory is a small fixed amount per unpublished record (position and location), so about
50 bytes times the backlog.

### Retention and compaction

There is no time-based retention and no compaction. A record stays until the cursor passes
it, and its slot is reused after that. `DropOldest` is the only age-out. The files never
grow or shrink.

### When the disk is full

The slot files and the cursor files are created at the start, so a full disk normally fails
`open` with `Io` and the ring does not start. After that:

- Slot writes overwrite preallocated space and do not extend files. On a copy-on-write or
  compressing file system (APFS, btrfs, ZFS) an overwrite can still need new blocks, so
  `append` can fail with `Io` when the disk is full there. The error is returned; nothing
  is corrupted. Retry after space is freed.
- The cursor write truncates a cursor file and writes it again. On a full disk it can fail
  with `Io`. The other copy is intact, so the cursor is unchanged. The reader sees the same
  records again, which is the at-least-once rule.
- A failed fsync is different: it poisons the ring (below).

### Monitoring

Read these from `stats()` and the accessors: `backlog()`, `head()`, `cursor()`,
`durable_head()`, `Stats::dropped`, `Stats::replayed`, `Stats::commits`. Alert on `dropped`
rising, on `backlog` near capacity, and on `cursor` not moving while `head` does.

### The intake endpoint

`cog-ring-core` opens no sockets. The ring cog's intake mode does, and it has no default
bind address: it listens only on the `--listen HOST:PORT` it is given, and with none it
refuses to start (exit status 2, "intake has no endpoint"), before touching the ring
directory. The endpoint and the authentication of its clients are meant to come from the
mesh placement of the cog and to be governed by the governance layer (placement is
ADR-099, see `docs/platform-contracts/README.md`; the broker-side decision is ADR-122
section 15 in the WeftOS repository). The cog does no authentication of its own and
trusts every connection it accepts. That integration is the next step and is not built;
`docs/cogs/ring.md` lists what it needs. A host that embeds the core crate directly has no
network surface from this crate at all.

### Backup and moving a ring

Stop the writer and copy the whole directory. Do not copy a live ring file by file: the
slot files and the cursor copies must be from the same moment. A ring can be moved to
another host as a directory, provided it is opened with the same `slots` and `slot_bytes`.

### Settings that must not change

Open an existing ring with the settings it was created with.

- Fewer `slots`: the extra slot files are not looked at, and their records are lost
  without an error. Never reduce `slots` on a ring that holds data.
- Smaller `slot_bytes`: refused, with `Config`.
- Larger `slot_bytes`: the files are extended and the ring opens, but you gave up the
  assumption that the files you backed up match the configuration.

## Failure modes

| What happens | What you see | What it means |
|---|---|---|
| Process killed at any point | The next `open` succeeds | Nothing committed and past the cursor is lost. Records past the cursor repeat |
| Power cut | Not tested | Depends on the disk honouring fsync |
| A write to a slot is torn at the end | The record is ignored at `open` | It was never committed |
| An fsync fails | `Io` once, then `Poisoned` on `append`, `commit` and `sync` | The pages may be gone. Drop the ring and reopen; recovery uses what is on disk. Reads and `advance` still work, up to the committed head |
| A cursor copy is torn | The previous copy is used | The cursor goes back at most one `advance` |
| Both cursor copies are invalid | Cursor 0, topics forgotten | Everything still in the slots replays. Seqs of drained topics are forgotten, so `append_keyed` stops refusing old keys |
| A record in the middle of a slot has a bad hash (bit rot) | Replay of that slot stops there, silently | The later records of that slot are not returned. Positions can skip |
| A record goes bad after open | `unpublished` returns `Gone(pos)` | See troubleshooting |
| Recovered positions do not increase | `open` fails with `Corrupt` | Slot files from different rings, or a pre-fix build; see troubleshooting |
| Another writer holds the directory | `open` fails with `Io` of kind `WouldBlock` | Stop the other one first |
| Fewer `slots` than the ring was created with | Records in the extra files are lost without an error | Do not do this |
| The reader never advances | `Full` under backpressure | The consumer is stuck. The ring is working |
| The record is bigger than a slot | `TooLarge` | Never retried |

## Troubleshooting

**`open` fails with `WouldBlock`.** Another process or another ring object in this process
holds `writer.lock`. On Unix: `lsof <dir>/writer.lock`. The lock goes with the process, so
a crash never leaves it held, and an old `writer.lock` file is harmless. The ring cog also
holds `ring.lock` in the same directory; that is a different file and a different lock.

**`open` fails with `Corrupt("position N follows M")`.** The recovered records are not in
increasing position order. Causes: slot files copied between two rings, a manual edit, or
data written by a build from before the generation fix. There is no repair tool. Move the
directory aside (do not delete it), start a new ring, and keep the old directory for
inspection. If you need its records, `SlotRing::open` on a copy of the directory returns every
valid record of every slot.

**`Poisoned`.** An fsync failed and the ring has stopped writing. Close it and open it
again. Whatever was committed before the failure is on disk. Whatever was appended after
the last commit may not be. Then look at the disk: a failing fsync usually means a failing
device or a full network file system.

**`unpublished` returns `Gone(pos)`.** The record at `pos` is in the ring's index but its
bytes no longer hash correctly, which means the disk changed under the ring. The ring does
not skip it for you. Log it, then call `advance(pos)` to release it, and carry on. Replace
the disk.

**The ring is `Full` and nothing is moving.** Compare `cursor()` with `head()`. If the
cursor is behind the head, the reader is not advancing: it is stuck on a record. Handle it,
requeue it, or move it to a dead-letter ring, then `advance`.

**Replay after restart is large.** That is the design: everything past the cursor returns.
`stats().replayed` says how many. Advance more often if it is too many.

**A message was handled twice.** Expected after a crash. Key your work on the nonce or id
inside the record, and use `append_keyed` on intake.

**A message was not handled at all.** Check, in this order: was the sender acknowledged
only after `commit` returned? Was the ring `DropOldest`, and does `Stats::dropped` account
for it? Did anyone reduce `slots`? Did the reader call `advance` before handling?

## What is not verified

- **Power loss.** No power-cut test has been run. The kill tests use SIGKILL.
- **Linux on real hardware.** The development and gate runs are on macOS. The tests also
  passed once inside an aarch64 Linux container on that macOS host (the same test suite,
  42 core tests and the cog tests). No run was made on a bare-metal Linux machine or on an
  x86-64 host. See `docs/plans/ring-finalize-2026-12-15.md` for what ran where.
- **fsync on network file systems.** Not tested. Do not put a ring on NFS.
- **Large rings.** The tests use rings of a few KiB to a few MiB.
- **Windows and WASI files.** There is no `FileStorage` for them. `MemoryStorage` and the
  `Storage` trait build for `wasm32-unknown-unknown` and `x86_64-pc-windows-gnu`; no run was
  made on either.

## Using it from another repository

`cog-ring-core` has `publish = false` and is a member of the cogs workspace, so it is not on
crates.io. Downstream code takes it as a git dependency pinned by revision, after the
revision is pushed to the public repository:

```toml
cog-ring-core = { git = "https://github.com/WeftOS/weftos-cogs", rev = "<commit>" }
```

A git dependency fetches the whole repository at build time. If a downstream build cannot
do that, the other options are a vendored copy of the crate (about 2,000 lines, with its
licence notice) or publishing it. Publishing needs `publish = false` removed,
`description`, `readme = "README.md"`, `keywords` and `categories` added, a package name
check on crates.io (the name `cog-ring-core` is not necessarily free), `sha2` and
`thiserror` already being ordinary crates.io dependencies, `repository` pointing at the
public repository, and a decision about the public API stability, since a published
`0.x` crate promises less but not nothing. See the progress note for the list. None of this
has been done.
