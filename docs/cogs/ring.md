# The ring cog

The ring cog is a durable buffer you put in front of a cog's input or behind its output,
without changing that cog. It writes every message to disk before it acknowledges it or
passes it on, keeps a durable cursor of what has been delivered, and after a restart, or
when a reader drops, replays from the cursor. It is built on
[`cog-ring-core`](../../crates/cog-ring-core/README.md); how the ring works, what it
guarantees and how it fails is in [the durable ring guide](../guides/durable-ring.md).

The decision record is WeftOS `docs/adr/adr-122-cog-data-plane-broker.md`, section 15.
The cog's code is `src/cogs/ring`, and its manifest is `src/cogs/ring/cog.toml`.

## Why it exists

The broker does not keep history. A reading topic is `drop-oldest`, and the reader queue
holds nothing for a reader that is not there. In the fleet spike of 2026-12-11 that lost
messages while a gateway cog was down or being replaced, and while a collector was down. The
ring puts the durability in a cog at the edge so the broker, and the cogs on either side,
stay as they are.

## Modes

| Mode | Reads | Writes |
|---|---|---|
| `intake` | A TCP endpoint, one JSON object per line | `--out` topic |
| `relay` | `--in` topic from the bus | `--out` topic, for the cog that reads it |
| `output` | The protected cog's output on `--in` | `--out` topic, re-served |

Bodies pass through unchanged, so the cog behind or in front of the ring keeps its schema.
Each ring is one edge. The signed manifest fixes the topics a package may use (WeftOS
ADR-100), so a second edge is a second package of the same binary with its own
`cog.toml`.

### Intake

Each line is answered in order on the same connection:

| Answer | Meaning |
|---|---|
| `ok <seq>` | The line is on disk. Sent after the group commit of that pass |
| `busy` | The ring is full. Send that line again later. Every later line of the pass is `busy` too, so a client that resends from its first `busy` keeps its order |
| `bad <why>` | Not JSON, not an object, no source id, or too large |

At most 64 clients at once. A line longer than 61 KiB closes the connection. A client that
loses a connection before reading `ok` must send the line again: that is a possible
duplicate, because the ring stored it and the client did not hear. The intake does not
dedupe; the consumer downstream has to.

The endpoint does no authentication, and the default listen address is `0.0.0.0:7100`. Set
`--listen` to a loopback or a private interface unless the network in front of it is
trusted.

### Relay and output

These take messages from the bus. The broker does not acknowledge delivery to the ring, so
a message that the broker delivered and the ring had not committed when it crashed is lost.
When the ring is full under backpressure a bus input cannot be refused upstream, so it is
dropped and counted as `lost_full`. Use `drop-oldest` where that is the better trade, as
output mode does by default.

## The delivery contract

The broker does not tell the ring that a reader took a message. The ring decides from the
broker's reader counts, read through `list` every poll period:

- It publishes only while its `--out` topic, and every `--require` topic further down the
  chain, has at least `--min-readers` readers.
- A published message stays above the cursor for `--hold-ms`. The cursor passes it only if
  readers were present for the whole time.
- When a reader drops, the ring rewinds to cursor + 1 and publishes again once the readers
  are back. The same applies when the broker reports that a reader queue dropped messages.

The result is at least once, and no replay at or below the cursor. Two cases are not
covered, and they need a consumer that acknowledges: a reader that restarts faster than one
poll period, and a reader that crashes more than the hold time after receiving a message.

`--hold-ms` should be at least four times the poll period. The ring publishes in paced
batches (`--batch`) so that it does not overrun a reader queue.

## Running it

```text
cog-ring --mode intake --listen 127.0.0.1:7100 --out fleet.raw/ring-in --schema senml.v1
cog-ring --mode output --in fleet.state/gw --out fleet.durable --schema senml.v1
cog-ring --once --dir <ring-dir>
```

`--dir` defaults to `$COGNITUM_COG_DATA_DIR/ring`. The settings are in `cog.toml` and in
`cog-ring --help`. The ones that matter for sizing are `--slots` (default 8) and
`--slot-kib` (default 1024), and `--when-full backpressure|drop-oldest`. The ring's size
is the product, taken from disk at the first start. See the sizing rules in the guide.

One process owns a ring directory. The cog holds an exclusive lock on `ring.lock` there, and
the core holds `writer.lock`. A second process on the same directory exits with an error.

### Health

The cog prints a health line to stdout every `--interval` seconds, writes it to
`status.json` in the ring directory, and publishes `telemetry/<name>`. `--once` reads the
status and the lock: it exits 0 when a running ring holds the directory and 1 otherwise.

| Field | Meaning |
|---|---|
| `cursor`, `head`, `durable_head`, `backlog` | The ring's positions and the unpublished count |
| `in_flight` | Published and not yet passed by the cursor |
| `readers` | Whether the gated topics have their readers now |
| `received`, `published` | Counts since start |
| `lost_full` | Bus inputs dropped because the ring was full (relay and output) |
| `dropped_oldest` | Records dropped by `drop-oldest` |
| `replayed_at_open` | Records found past the cursor when the ring opened |
| `rewinds`, `broker_drop_events` | Times the ring replayed because a reader dropped |
| `publish_errors`, `bus` | The last problems talking to the broker |

Alert on `dropped_oldest` and `lost_full` rising, on `backlog` near the ring's capacity, and
on `cursor` standing still while `head` moves.

## Evidence

- Core crash tests: SIGKILL at append, commit, publish, cursor write and cursor sync.
- The gate and configuration tests in `src/cogs/ring/tests`.
- A kill-in-turn proof, `src/cogs/ring/proof/kill_in_turn.py`: a producer, ring-in, a plain
  gateway, ring-out and a plain collector on a real broker (WeftOS
  `crates/weftos-cogbus/examples/ring_chain.rs`). The gateway, the collector, ring-in and
  ring-out are each killed in turn. The result recorded in ADR-122 section 15 is no loss,
  and every replay starting at cursor + 1. That run is outside this repository and was not
  repeated for this guide.

SIGKILL keeps the page cache, so all of this proves the protocol and not fsync against power
loss.
