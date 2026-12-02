# weft-t8l-scope

The egui companion for the T8L radio cogs. It owns no hardware. It starts the cogs
(`t8l-link`, `gamepad-in`, `gamepad-map`, `virtual-pad-out`), shows what they report, and sends
them commands. Owner-facing guide: `docs/guides/t8l-radio-manager.md`.

## Run

```bash
# the scope and the cogs it starts; the cogs are standalone crates outside the workspace
cargo build --locked --release -p cog-t8l-scope --bin weft-t8l-scope
for c in t8l-link gamepad-in gamepad-map virtual-pad-out; do
  cargo build --locked --release --manifest-path src/cogs/$c/Cargo.toml --target-dir target
done

target/release/weft-t8l-scope --simulate          # the whole chain on a simulated radio
target/release/weft-t8l-scope --device /dev/cu.usbmodemXXXX
```

The scope looks for `cog-t8l-link`, `cog-gamepad-in`, `cog-gamepad-map` and
`cog-virtual-pad-out` (with `.exe` on Windows) next to its own executable, or in
`--cogs-dir`. Options: `--simulate`, `--device PORT`, `--cogs-dir DIR`, `--profiles-dir DIR`.
Anything else is refused.

`--simulate` runs `cog-t8l-link --simulate --channels`, `cog-gamepad-map`, and
`cog-virtual-pad-out --dry-run` (reports are printed, no controller is presented).

## Tabs

- **Device.** The radio's identity and state, the settings form with a diff preview, trim reset
  and the calibration steps. Every write is held by a confirm bar and sent only on **Confirm
  write** (Esc cancels). Bind is shown disabled: `parameter list format not decoded yet`.
- **Controller.** Raw `gamepad.frame.v1` bars and buttons beside the `gamepad.mapped.v1`
  output, health, provenance and mapper badges, and the active profile's deadzone, curve and
  calibration.
- **Games.** Profiles in `gamepad-map`'s TOML format: list, create, edit, delete, make active,
  and Launch (the profile's `launch.program` with its `args`, run directly and never through a
  shell, only when pressed).

## Transport

The chain sits behind the `Chain` trait (`src/chain.rs`).

| Build | Implementation | Status |
|---|---|---|
| native | `ProcessChain`: the cogs as child processes, JSON lines on stdin and stdout; the scope relays frames between them | works; checked end to end on the simulated radio |
| native, cogbus | not written (Unix only, optional) | the trait is the seam |
| wasm | `InProcChain`: the `t8l-link` session and the `gamepad-map` engine run in the page; the browser Gamepad API through `cog-gamepad-in` | compiles and runs on the simulated radio; the browser Gamepad source is built but not exercised in a browser |
| wasm, Web Serial | not wired (TODO in `src/inproc.rs`) | a real radio needs the native app |

A child that dies is shown as a status in the bar. Children are stopped when the window closes:
the source cogs are killed first so `gamepad-map` and `virtual-pad-out` see end of input and
neutralise the pad, and whatever is still alive after 500 ms is killed.

## Tests

```bash
cargo test -p cog-t8l-scope                # unit tests and a headless draw of every tab
scripts/t8l-chain-e2e.sh                   # builds the cogs, pipes the chain for 2 s, then runs
                                           # tests/process_chain.rs against the built binaries
```

The pipe test is a script because it exercises three standalone cogs and no scope code, and a
`cargo test -p` run does not build them. The scope's own transport is tested by
`tests/process_chain.rs` (ignored unless `COG_T8L_SCOPE_COGS_DIR` names the built cogs; the
script sets it).

The web build: `cargo build -p cog-t8l-scope --lib --target wasm32-unknown-unknown --profile
release-wasm` (`scripts/repo-gate.sh` does this), then wasm-bindgen into `www/pkg` and serve
`www/`.
