# ADR-191: Gamepad mapping cog

**Status**: Proposed
**Date**: 2026-12-02
**Cog**: `gamepad-map` 0.1.0

## Context

The T8L radio manager (plan: `docs/plans/t8l-radio-cogs.md`) is built as single-purpose cogs chained over topics. One of them applies a deadzone, a response curve, calibration and a per-game profile to the frames of any joystick, so that a radio or a pad matches what a simulator expects. It does not read hardware and does not present a device to the operating system; the cogs before and after it do.

The cog has to run in three places: on Windows, where the cogbus does not exist; on macOS and Linux, where it does; and on Android, iOS and in a browser as WebAssembly.

## Decision

**Contract.** Input `input.gamepad.frame` (`gamepad.frame.v1`: `axes` in -1..1, `buttons`, `hats` as `[x, y]`, `t_ns`, `provenance`, and a `device` the mapper ignores) and `input.gamepad.profile` (`gamepad.profile.v1`: `op` select or replace). Output `input.gamepad.mapped` (`gamepad.mapped.v1`): `lx ly rx ry` in -1..1, `lt rt` in 0..1, `buttons` as the XInput `wButtons` mask, the active `profile`, `t_ns`, and `provenance` passed through unchanged.

**Pipeline per axis.** Calibrate (the raw min, centre and max map to -1, 0 and 1; outside the range clamps), invert, deadzone with the remainder rescaled to full travel, then a power curve on the magnitude. A trigger does the same, then rescales -1..1 to 0..1 ahead of the deadzone and curve. An output with no mapping is 0.

**Buttons.** A button map entry has exactly one source: a frame button, a hat direction, or a raw axis above or below a threshold. The last lets the switches of an RC radio press buttons. Entries for one target are ORed.

**Profiles.** One TOML file per game, `<user config dir>/weftos/gamepad-profiles/<name>.toml`. The name is the file stem and is checked before it reaches a path: no separators, no `..`, no leading dot, no trailing dot or space, no Windows device names, 64 bytes at most. Unknown keys are refused at every level, numbers are range-checked and calibration needs `min < center < max`. Saving writes a synced temporary file in the same directory and renames it over the target. A profile may store a launch command as `program` plus `args[]`. This cog never executes it; a front end runs it on an explicit user action and never through a shell.

**A frame the profile cannot be applied to is refused.** If the profile reads axis 6 and the frame has four axes, the whole frame is dropped and counted as `unmappable`. A missing input is not replaced by zero, because a made-up centre value would move a simulated aircraft.

**Malformed input.** A line that is not JSON, not a frame or profile message, or has a bad body is counted as `malformed` and skipped. A line over 64 KiB is counted as `oversized`. Neither ends the cog. The counters are printed as one summary line on stderr when the cog ends.

**Transport.** JSON lines on stdin and stdout on every platform, so `cog-gamepad-in | cog-gamepad-map | cog-virtual-pad-out` works on Windows. Where the cogbus exists (`cfg(unix)`) the cog also subscribes and publishes, using the same client file as the `asr` cog. stdout carries only mapped frames. With a bus configured the cog stays up when stdin ends; without one it exits.

**Structure.** A library plus a thin binary. The library holds the profile schema and validation, the mapper, the wire types and the JSON-lines engine, and does no I/O. It builds for `wasm32-unknown-unknown` (`cargo rustc --lib --crate-type cdylib --target wasm32-unknown-unknown --profile release-wasm`). The crate type is given on the command line, not in `Cargo.toml`: a `cdylib` + `rlib` library under the ADR-001 release profile (LTO, one codegen unit) fails to link in `cargo test --release --all-targets`, which the cog gate runs. Profile persistence on a file system is native only; on wasm the host supplies profile TOML text and stores profiles itself, through a small `wasm-bindgen` surface that holds no logic.

**Dependencies** are added to this cog only: `toml` for profiles, `dirs` for the config directory (native), `wasm-bindgen` (wasm), `libc` for the bus client (Unix).

## Consequences

- Any pad or radio reuses the cog; nothing in it is specific to the T8L.
- The refusal of short frames means a profile written for a 6-channel radio does nothing useful with a 4-channel stream, and says so in the counters.
- `hats` is defined here as `[x, y]` pairs. The `gamepad-in` cog must emit that shape.
- The wasm binding is built in CI but has not been run in a browser or on a phone.
- Profile files are not locked. Two writers race by last rename, and no reader sees a half-written file.

## Not decided

Hot reload of a profile edited on disk, and a profile list message for front ends, are left to the companion app's needs.
