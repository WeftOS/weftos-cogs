# Changelog

Product tags of this repository. Crate versions are not required to match the tag.
The import marker remains `weftos-0.8.3-import.1`. Wire protocol remains `weftos.cog.v1`.

## Unreleased

Durable ring:

- New library `cog-ring-core`: a durable, ordered ring buffer over a `Storage` trait (`FileStorage` on Unix, `MemoryStorage` everywhere, builds for `wasm32-unknown-unknown`). Keyed append, group commit, durable cursor, replay after a restart, bounded with `Backpressure` or `DropOldest`. `publish = false`. See `crates/cog-ring-core/README.md` and `docs/guides/durable-ring.md`.
- New cog `ring` (ADR-197): a durable buffer in front of or behind another cog, with a TCP intake, relay and output modes, and a gate on reader counts. See `docs/cogs/ring.md`.
- Fixed before release: a slot retired and reopened after two restarts could reuse a generation number, so old records that lined up on a record boundary were read back and the ring refused to open. A retired slot now keeps its last generation, and a new slot header is fsynced before records follow it.
- Fixed before release: a record too large for any slot was reported as `Full`, and under `DropOldest` it first dropped a slot. It is now `TooLarge` and costs nothing.
- The ring cog's intake has no default bind address. It listens only on an endpoint its placement config supplies (`--listen`), and refuses to start without one. Authentication of its clients is left to the mesh placement and the governance layer, which are not wired yet.
- `cog_lint.py --strict-portable` also allows `../../../crates/cog-ring-core` as a shared path dependency.
- `FileStorage` takes an exclusive lock on `writer.lock`, so a second writer on one directory is refused with `WouldBlock`.
- The kill tests use SIGKILL; they do not prove behaviour under power loss.

## v0.1.1

- Sensor Explorer serves `GET /mcp`, a guide for people and agents: how to connect, the key scopes, the tool list, and how a proposal stays pending until a person approves it.
- New cog `bme280` for the catalog module `bme280` (Bosch BME280, I2C 0x76/0x77). Compensation follows Bosch driver v3.5.1 integer formulas. The catalog file is unchanged. Artifacts from the cross-build are unsigned.

## v0.1.0

Sensor Explorer MCP:

- `request_new_item` returns the Project, Module, and Chip schema (including BuyLink, DocLink, and Firmware) when asked, and stores a filled record as a pending contribution.
- A deterministic intake filter screens MCP tool arguments before they are stored or queried. It refuses prompt injection, sexual content, video links, spam, and oversized input, and the refusal does not repeat the submitted text.
- `add_part` and `promote_from_pool` stay pending and pass through the same filter.

Signed release artifacts are not part of this tag. The cog signing key is not in this repository.
