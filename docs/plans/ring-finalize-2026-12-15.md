# Durable ring: finalize note, 2026-12-15

Branch `lane/ring-finalize`, based on `main` at `e526397d7` (main has no commits that the
branch lacks, so the merge is a fast-forward or a clean merge). The branch holds four
commits. This note records what changed, what was run and what was not, the review
findings, and the steps the owner takes to merge.

Related: the design and operations guide is `docs/guides/durable-ring.md`, the consumer
chapter is `docs/guides/durable-ring-consumer.md`, the cog guide is `docs/cogs/ring.md`,
and the decision record is `docs/adrs/ADR-197-ring.md`. The WeftOS-side predecessor is
ADR-122 section 15 in the WeftOS repository (`docs/adrs/` there).

## Owner decisions (answered 2026-12-15)

1. **P001: allow `cog-ring-core` as a shared path.** Done. In `scripts/cog_lint.py` the
   single constant `SHARED_CRATE_PATH` (only `../../../crates/cog-sensor-sources`) became a
   tuple `SHARED_CRATE_PATHS` with two entries, `../../../crates/cog-sensor-sources` and
   `../../../crates/cog-ring-core`. The `--strict-portable` check now reports P001 only for
   a path not in that tuple, and its message lists both. Nothing else in lint policy
   changed: workspace inheritance is still rejected, and any other path is still rejected.
   The lint has a test file directory (`tests/`), so `tests/test_cog_lint_portable.py` was
   added: both shared crates pass, another path fails with a message naming both, and every
   cog in this repository passes P001. `scripts/gate.sh` step 6 now passes without `--skip`.
2. **Intake endpoint comes from the placement, no hard-coded bind.** Done in the cog. The
   `[config.listen]` default in `cog.toml` is now empty (it was `0.0.0.0:7100`). Intake binds
   only an endpoint it is given with `--listen`; with none, or an empty one, it exits with
   status 2 and `intake has no endpoint: --listen HOST:PORT must be supplied by the
   placement config (this cog binds no default address)`, before the ring directory is
   created. Relay and output are unaffected. `docs/cogs/ring.md`,
   `docs/guides/durable-ring.md` (new "The intake endpoint" section), ADR-197, and
   CHANGELOG say that the endpoint and its authentication are to come from the mesh
   placement (ADR-099, via `docs/platform-contracts/README.md`) and the governance layer
   (ADR-122 section 15 is the broker-side predecessor). They describe the contract the cog
   has today (one `HOST:PORT` taken as given, no authentication in the cog, every accepted
   connection may append) and mark the mesh and governance integration as the next step,
   with what it needs: a way to hand the endpoint over at place time, a governance rule for
   who may open it and who may connect, and a decision on where authentication terminates.
   No placement or governance API is invented. Tests: `src/cogs/ring/tests/config.rs`
   (no endpoint or an empty one is refused; an explicit one is taken as given; relay needs
   none) and `src/cogs/ring/tests/intake_endpoint.rs` (the real binary exits 2 with nothing
   created when given no endpoint, and with an explicit loopback endpoint it listens and
   answers `bad` to a non-JSON line).
3. **ADR-197 and `hardware_requirement`:** accepted as they are.

Still open, not blocking the merge: the repository URL mismatch (workspace says
`weave-logic-ai/weftos-cogs`, `origin` says `WeftOS/weftos-cogs`), which matters only for a
publish.

## What changed

Commits on top of `main` (the tip is in `git log`):

| Commit | Subject |
|---|---|
| `6195411` | feat(ring-core): add cog-ring-core, a durable ordered ring over a Storage trait |
| `40af8be` | feat(ring): add the ring cog, a durable buffer for a cog's input or output |
| `ff770aa` | fix(ring-core): never reuse a slot generation, refuse oversize records first, lock the directory |
| `0a1bb0d` | docs(ring): crate README, design and consumer guides, cog guide, ADR-197 |
| `176f120` | docs(ring): finalize note with review table, checks run and owner merge steps |
| `ed066cc` | build(lint): allow cog-ring-core as a shared path dependency under --strict-portable |
| later | feat(ring): intake binds no default address; the placement supplies the endpoint |

The history was rebuilt from the earlier "wip pre-CI" commit, so no commit says wip and none
carries a Co-Authored-By trailer. The progress note is added in a later commit on top (see
`git log` for the tip).

Code fixes found in review, each with a test (`crates/cog-ring-core/tests/ordered.rs`):

- A reused slot could bring back records from its earlier life. After a slot was retired
  and the ring reopened twice with no records, the next open could give a generation that
  an older, still-valid record in the file also carried, and recovery then failed with
  `Corrupt("position 5 follows 14")`. Retired headers now remember the last generation
  (bytes 16 to 24), and the next generation is always above every one seen. Test:
  `a_reused_slot_never_resurrects_records_of_its_earlier_life`.
- A record larger than a slot was reported as `Full`, and under `DropOldest` it dropped a
  slot before failing. The size check now runs first and returns `TooLarge`. Test:
  `an_oversized_record_is_too_large_even_when_the_ring_is_full_and_drops_nothing`.
- Two writers on one directory were not refused. `FileStorage::new` now takes an exclusive
  `writer.lock`. Test: `a_second_writer_on_the_same_directory_is_refused_until_the_first_is_gone`.
- The slot header is now fsynced before records follow it, and the directory entry of the
  cursor files is fsynced when they are created. `record_bytes` saturates instead of
  overflowing.
- The ring cog needed manifest and CLI changes to pass `scripts/gate.sh`: `interfaces`
  is `["none"]`, `hardware_requirement` is set, `allowed_commands` lists `--help` and
  `--once`, `help_text()` exists, and a bare `--once` with no directory reports
  `no_source` and exits 0.

Public API changes in `cog-ring-core`: none to signatures. Added behaviour only:
`FileStorage::new` can now return `io::ErrorKind::WouldBlock` when the directory is in use,
and `TooLarge` is returned in one case that previously returned `Full`. Both are described
in the docs.

Documentation added: crate README (its code blocks run as doctests), full crate rustdoc
with `#![warn(missing_docs)]`, the design guide, the consumer guide, the cog guide, ADR-197,
a README section, and a CHANGELOG entry.

## Commands and results

Core crate (`cog-ring-core`), run on macOS (aarch64):

| Check | Result |
|---|---|
| `cargo fmt -p cog-ring-core --check` | exit 0 |
| `cargo clippy -p cog-ring-core --all-targets --locked -- -D warnings` | exit 0 |
| `cargo test -p cog-ring-core --locked` | exit 0, 42 passed: unit 7, consumer 6, crash 6, ordered 17, slots 2, doctests 4 |
| `cargo doc -p cog-ring-core --no-deps --locked` with `RUSTDOCFLAGS=-D warnings` | exit 0, no warnings |
| `cargo check -p cog-ring-core --locked --target wasm32-unknown-unknown` | exit 0 |
| `cargo doc` for `wasm32-unknown-unknown` with `-D warnings` | exit 0 |
| `cargo check -p cog-ring-core --locked --target x86_64-pc-windows-gnu` | exit 0 (compile only) |

Ring cog (`src/cogs/ring`): fmt `--check` clean; clippy release with `-D warnings` exit 0;
`cargo doc --no-deps` with `-D warnings` exit 0; tests exit 0, 20 passed (unit 8, config 5,
gate 5, intake_endpoint 2, lib 0).

Repo gate steps run by hand against the ring cog (system python3.9 lacks `tomllib`, so
python 3.14 was put first on PATH):

- unittest: 8 tests, OK (the 5 earlier plus 3 new lint tests).
- `cog_lint.py --root . --strict-portable --fail-on warning` (no `--skip`, as `gate.sh`
  step 6 runs it): exit 0, 30 cogs, 0 errors, 0 warnings, 30 infos. P001 passes.
- `check_contracts.py`: ok. Smoke (`--help`, `--once`): ok. `check_decision_ids.py`: ok (all re-run after the owner answers).
- `scripts/cross-build.sh ring` (armv7 and aarch64 in the repo's container image): exit 0, re-run after the intake change.
  `cog-ring-arm` is 535,696 bytes and `cog-ring-arm64` is 529,152 bytes, both under the 1 MB
  warning threshold.

Linux: the same core tests, core clippy and cog tests were run inside an aarch64 Linux
container on the macOS host. Core tests exit 0 with the same 42 passed (including the
SIGKILL crash tests, which use `fork`-style child processes), clippy exit 0, cog tests exit 0
with 17 passed (before the intake change; not re-run in Linux after it).

## Review table (rust-review)

Reviewed: the `cog-ring-core` crate as a library, and the ring cog as an application.
Edition 2024, MSRV 1.95. Clippy and tests were run.

### Must fix (fixed, with tests)

| # | Finding | Where | Rule |
|---|---|---|---|
| 1 | Slot generation reuse made a ring unopenable | `crates/cog-ring-core/src/format.rs` (`retired_header`, `scan_slot`), `slots.rs` (`max_generation`, `retire`) | Recovery soundness: a generation identifies one life of a slot |
| 2 | Oversize record reported as `Full`; under `DropOldest` it dropped a slot first | `crates/cog-ring-core/src/ordered.rs` `store` | Errors that callers can act on; no side effect before a failing precondition |
| 3 | Cog failed the repo gate (L004, L007, L009, L015, smoke, missing ADR) | `src/cogs/ring/cog.toml`, `config.rs`, `main.rs`, `docs/adrs/` | Repo gate rules |

### Should fix (fixed)

| # | Finding | Where | Rule |
|---|---|---|---|
| 4 | No writer exclusion on a directory | `crates/cog-ring-core/src/storage.rs` `FileStorage::new` | Single-writer invariant enforced, not assumed |
| 5 | Cursor file directory entry not fsynced | `ordered.rs` `with_storage` | Durability of creates |
| 6 | Slot header not fsynced before records follow it | `slots.rs` `open_free_slot` | Write ordering |
| 7 | `record_bytes` and `pad8` could overflow on huge lengths | `format.rs` | Reachable overflow on outside input |
| 8 | Public items undocumented; no examples | whole crate | Docs (`missing_docs`, doctests) |

### Consider (not changed; decide before a publish or a wider rollout)

| # | Finding | Where | Note |
|---|---|---|---|
| 9 | `pause_point` / `RING_PAUSE_AT` test hook is compiled into production code | `crates/cog-ring-core/src/hook.rs:20` | A feature gate would remove the footgun |
| 10 | Public structs lack `#[non_exhaustive]` (`Stats`, `Appended`, `Entry`, `RingConfig`, `OrderedConfig`) | `ordered.rs`, `slots.rs`, `crates/cog-ring-core/src/lib.rs` | API Guidelines C-STRUCT-PRIVATE; decide before publishing |
| 11 | `FileId::Cursor(n)` with n above 1 maps to copy b | `crates/cog-ring-core/src/storage.rs:29` | Narrow the type or reject |
| 12 | Lowering `slots` on a populated ring silently loses records in the extra files | `slots.rs` open | Documented as a setting that must not change; no detection |
| 13 | Bit rot mid-slot silently ends replay of that slot; no counter | `format.rs` scan | Add a `Stats` counter |
| 14 | `unpublished` returns `Gone` again on a bad record; no skip API | `ordered.rs` | Workaround: `advance` past it; documented |
| 15 | Cursor file rewritten whole on each advance; cost grows with topic count | `ordered.rs` cursor | Fine for few topics |
| 16 | No `#[must_use]` on getters | whole crate | clippy `must_use_candidate` |
| 17 | Cog intake does no authentication; the mesh and governance integration that supplies the endpoint and auth is not built | `src/cogs/ring/cog.toml:28` | Owner decision 2 (next step) |
| 18 | `bus.rs` is 1263 lines, vendored client, `#![allow(dead_code)]`; `Map::new` trusts a broker-supplied length | `src/cogs/ring/src/bus.rs` | Bounds-check the length |
| 19 | Relay mode drops bus input when the ring is full | `src/cogs/ring/src/main.rs` | Documented in `docs/cogs/ring.md` |
| 20 | Only a root MIT `LICENSE`; crate declares MIT OR Apache-2.0 and ships no license files | `crates/cog-ring-core/Cargo.toml` | Needed for a publish |

### What is already good

- `#![forbid(unsafe_code)]` in the core crate; two small dependencies (`sha2`, `thiserror`).
- A `#[non_exhaustive]` `thiserror` error enum with a distinct `Poisoned` state after a
  failed fsync, and `Corrupt` carrying the failing value.
- The recovery design: per-record SHA-256 plus a generation, order by (generation,
  offset), and refuse non-increasing positions instead of guessing.
- A two-copy, fsynced, hashed cursor.
- Real SIGKILL crash tests with a child process, and corruption tests.
- The `Storage` trait keeps the core buildable for wasm32 and testable in memory.

## What could not be verified

- **Power loss.** No power-cut or fsync-fault test was run. The kill tests use SIGKILL,
  which keeps the OS page cache, so they prove ordering and recovery after process death,
  not durability after losing power. The docs say so.
- **The xpc Linux recipe.** `ssh` to the x86-64 host timed out ("Operation timed out"), so
  that route was not used. The Linux evidence is the aarch64 container run described above.
  No x86-64 Linux run exists.
- **wasm32 and Windows execution.** Both are compile checks only.
- **Full `scripts/repo-gate.sh`.** Not run in full (it includes the explorer npm steps and
  the whole workspace). Only the ring-relevant steps above were run.
- **The WeftOS side.** The kill-in-turn proof on a real broker belongs to the WeftOS repo.
- **NFS, large rings, long soak.** Not tested.

## Merge steps for the owner

Run from the main checkout of the cogs repo, not from the lane worktree. Replace nothing;
the commands are plain.

```
git fetch origin
git log --oneline main..lane/ring-finalize
git diff --stat main..lane/ring-finalize
git push origin lane/ring-finalize
gh pr create --base main --head lane/ring-finalize --title "Durable ring: cog-ring-core and the ring cog" --body-file docs/plans/ring-finalize-2026-12-15.md
```

Merge the pull request in the GitHub UI, or locally:

```
git switch main
git pull --ff-only origin main
git merge --no-ff lane/ring-finalize
git push origin main
```

Then take the merged commit for downstream use:

```
git rev-parse main
```

P001 is resolved on the branch, so `scripts/gate.sh` step 6 passes for the ring cog.

## Dependency options for downstream consumers

`cog-ring-core` has `publish = false` and uses the workspace version `0.8.3`.

- **A. Git dependency pinned by revision (recommended once merged).**
  ```
  cog-ring-core = { git = "https://github.com/WeftOS/weftos-cogs", rev = "<merged commit>" }
  ```
  Cargo finds the crate inside the workspace by name. It pulls the whole repository, so
  use a `rev`, never a branch. The repo is public, so no credentials are needed.
- **B. Path dependency.** Works for a local checkout only. Not suitable for CI of another
  repository.
- **C. Vendored copy.** About 2,000 lines of source and the tests, plus the licence
  notice. It removes the cross-repository link but forks the code. It is also the way to
  satisfy P001 without a lint change.
- **D. crates.io.** Needs `publish = false` removed. The full list:
  1. Remove `publish = false` from `crates/cog-ring-core/Cargo.toml`.
  2. Add `readme`, `keywords`, `categories` and a `description` review.
  3. Give the crate its own version instead of the workspace 0.8.3, and keep it at 0.x
     while the API is unsettled.
  4. Check that the name `cog-ring-core` is free on crates.io.
  5. Add `LICENSE-MIT` and `LICENSE-APACHE` inside the crate directory (the manifest
     says MIT OR Apache-2.0, the repo has only an MIT `LICENSE`).
  6. Fix the `repository` URL mismatch (owner decision 5).
  7. Decide the `#[non_exhaustive]` question (Consider 10) and the test hook (Consider 9),
     since both are breaking to change later.
  8. Run `cargo publish --dry-run -p cog-ring-core`.
  The owner publishes; this lane did not.

For a bot host that consumes the ring, use option A. The consumer chapter,
`docs/guides/durable-ring-consumer.md`, shows the usage: one ring directory per principal,
a nonce inside each record, `append` then `commit` before acknowledging, and `advance`
only after delivery. `FileStorage` is Unix-only, so a Windows host implements `Storage`.
