# ADR-197: ring, a durable buffer for a cog's input or output

**Status:** Proposed
**Date:** 2026-12-15
**Cog:** `ring` 0.1.0, and the library `cog-ring-core`
**Predecessor:** WeftOS `docs/adr/adr-122-cog-data-plane-broker.md`, section 15

## Context

The cogbus broker keeps no history (WeftOS ADR-122, section 6): a reading topic is `drop-oldest`, and a reader that is not there receives nothing. A fleet spike on 2026-12-11 lost messages while a gateway cog was down or being replaced, and while a collector was down. ADR-122 section 15 decided that durability is a cog at the edge and not a change to the broker, and that the core of that cog lives in this repository because cogs do not link WeftOS crates.

Another consumer, a bot host, needs the same ring without the broker: a keyed, ordered, bounded queue that survives a restart, with a durable cursor.

A search of the decision store for earlier records on this topic returned nothing (the decisions index was unavailable), so this record does not claim to have checked prior decisions beyond ADR-122.

## Decision

1. **A library and a cog.** `crates/cog-ring-core` is the ring, with two dependencies (`sha2`, `thiserror`), no async runtime and no `unsafe`. `src/cogs/ring` is the cog that connects it to the bus and to a TCP intake. Neither depends on WeftOS.
2. **Storage behind a trait.** All disk access goes through `Storage`. `FileStorage` (Unix, with an advisory writer lock) and `MemoryStorage` are provided. The library builds for `wasm32-unknown-unknown`.
3. **Format.** Preallocated slot files with a `WRING002` header and a generation; records with their generation and SHA-256; two alternating fsynced cursor copies that also hold the last seq of every topic. A retired slot keeps its last generation so a number is never reused. The layout is in [the durable ring guide](../guides/durable-ring.md).
4. **Semantics.** One writer. Records get a ring-wide position and a per-topic seq. `commit` makes a batch durable and is the point at which a writer may acknowledge. `advance` moves one ring-wide cursor. Delivery is at least once. A full ring either refuses the append (`Backpressure`) or retires its oldest slot and counts the loss (`DropOldest`).
5. **One cursor per ring.** A stream that needs its own pace has its own ring directory. Putting a record back at the end is append, commit, advance, and works on the head only. A single-step requeue needs a format change and is not part of this decision.
6. **Delivery in the cog.** The broker does not acknowledge a reader's receipt, so the cog gates on reader counts, holds a published message above the cursor for a hold time, and rewinds when a reader drops. [The ring cog](../cogs/ring.md) describes the contract and the two cases it does not cover.
7. **Publishing.** `cog-ring-core` is `publish = false`. Other repositories take it as a git dependency pinned by revision.

## Consequences

- A producer or a consumer can crash or be replaced without losing what the ring acknowledged. It can see a message twice, and has to key its work on something in the record.
- The ring's disk use is fixed at `slots x slot_bytes` from the first start.
- The kill tests use SIGKILL. They do not prove behaviour under power loss.
- The cog has no default bind address. Intake opens a listener only when its placement config supplies an endpoint, and refuses to start without one. The endpoint and its authentication are to be defined by the mesh placement (ADR-099, linked from `docs/platform-contracts/README.md`) and governed by the governance layer; that integration (ADR-122 section 15 is the broker-side predecessor) is the next step and is not built. Until it is, the cog does no authentication and treats every accepted connection as allowed to append.
- One ring per bot and kind costs disk and file descriptors; sizes have to be chosen per ring.
- The `[[inputs]]` and `[[outputs]]` of a cog are fixed in the signed `cog.toml` (WeftOS ADR-100), so each edge is its own package of the same binary. A place-time topic parameter would need an amendment to that ADR.

## Verification

- `cog-ring-core`: unit tests for the record and cursor formats, integration tests for ordering, recovery, corruption, the two full-ring policies, generation reuse across restarts, the writer lock, and the consumer example; SIGKILL crash tests at append, commit, publish, cursor write and cursor sync; doctests, including the README.
- The cog: configuration and gate tests, and its own unit tests.
- A kill-in-turn proof on a real broker, recorded in WeftOS ADR-122 section 15. It is not repeated in this repository's gate.
- Checked, and not run: `cog-ring-core` compiles for `wasm32-unknown-unknown` and for `x86_64-pc-windows-gnu`.
