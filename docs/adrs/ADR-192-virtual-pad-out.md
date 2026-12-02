# ADR-192: virtual-pad-out, a virtual Xbox 360 controller for mapped gamepad frames

**Status:** Proposed
**Date:** 2026-12-02
**Cog:** `virtual-pad-out` 0.1.0
**Plan:** `docs/plans/t8l-radio-cogs.md` (lane 5)

## Context

The T8L radio manager is built as single-purpose cogs. `gamepad-in` reads a controller, `gamepad-map` applies deadzone, calibration and a per-game profile and publishes `gamepad.mapped.v1`, and this cog presents those frames to Windows as a controller a simulator can see. A radio in USB joystick mode already appears as a HID joystick, so the cog matters for sims that need XInput or a remapped layout.

The cogbus (ADR-122) is a Unix socket and does not exist on Windows, so every cog in the set also reads and writes JSON lines on stdin and stdout. The owner also put Android, iOS and the browser in scope, with the cogs built as WASM libraries.

## Research: is the driver and its Rust client maintained?

Checked on 2026-12-02.

**ViGEmBus is retired.**

- The GitHub repository (`github.com/nefarius/ViGEmBus`) is archived. Its README opens with "THIS PROJECT HAS BEEN RETIRED". The last release is v1.22.0, published 2023-11-02, and the last commit on the default branch is dated 2023-09-08.
- The author's end-of-life statement (`docs.nefarius.at/projects/ViGEm/End-of-Life/`) says the driver and its client libraries "will no longer receive any updates and has been archived/retired", that existing installations are unaffected apart from the auto-updater, and that archived projects "will remain available". Asked why it was not rebranded and continued, the author answers that there is no time for it, that the work had been done alone for about seven years, and that no one else stepped in.
- The `vigem.org` domain was transferred to a new owner between 2023-12-21 and 2023-12-26. The old auto-updater pointed at that domain, which is why the final release removes the updater. A machine running an older ViGEmBus installer should be upgraded to 1.22.0.
- The author's Mastodon announcement, which the statement links, was not read.

**`vigem-client` is unmaintained but works.**

- crates.io: version 0.1.4, published 2022-08-01 (earlier: 0.1.3 on 2022-06-08, 0.1.0 on 2021-07-07), MIT, about 91,000 downloads. Source: `crates.io/crates/vigem-client`, repository `github.com/CasualX/vigem-client`.
- The repository is not archived, but the last commit is dated 2022-08-01 and no release has followed. It is a pure Rust client over `winapi`.
- It talks to the driver as it stands. Since the driver is frozen, a frozen client is a match for it.

**Successors.**

- No maintained replacement for the ViGEmBus driver was found. The author's documentation site lists a "VirtualPad" project in its navigation, but its page returned 404 and no repository by that name was found under the author's account, so it is not usable.
- A newer Rust client, `vigem-rust` (`github.com/arounre/vigem-rust`, crate 0.2.1 published 2026-11-16, Apache-2.0, created 2025-11-08), exists. It still drives ViGEmBus, so it does not remove the dependency on the retired driver. It is young and about 1,900 downloads. It is a candidate if `vigem-client` ever needs replacing, but it is not adopted here.

**Conclusion.** The driver is frozen at 1.22.0 and still installable. It is a signed kernel-mode driver that will receive no security fixes. The owner approved `vigem-client` for this cog only, so the cog uses it, with the risk made small and visible: a `VirtualPad` trait isolates it, the guide says the driver is retired, and the backend is the only Windows-specific code.

## Decision

1. **One job.** The cog turns `gamepad.mapped.v1` frames into a virtual Xbox 360 controller and does nothing else. It publishes nothing; its output is the device.
2. **A library and a thin binary.** `src/lib.rs` (crate type `cdylib` and `rlib`, as `cog-ecg-scope`) holds everything that is not platform I/O: the frame-to-report conversion (`report`), the neutralise-on-stall logic (`driver`), the `VirtualPad` trait (`pad`) and JSON-lines framing (`input`). It builds for `wasm32-unknown-unknown` under the `release-wasm` profile, where the report-conversion core is what Android, iOS and browser hosts can use. The virtual device itself stays Windows only. The binary holds the ViGEm backend (`vigem.rs`, `cfg(windows)`), the cogbus client (`bus.rs`, `cfg(unix)`, the file the `asr` cog carries) and the command line. The driver takes time as an elapsed `Duration` rather than `std::time::Instant`, which does not work at run time on `wasm32-unknown-unknown`.
3. **The backend seam.** `VirtualPad` has `backend()` and `update(&XusbReport)`. `vigem-client` is behind it under `[target.'cfg(windows)'.dependencies]` and is named in one file. Another backend replaces it by implementing the trait.
4. **Conversion.** Sticks are `round(v * 32767)` after clamping to -1..1, so -1 is -32767 and centre is exactly 0. Triggers are `round(v * 255)` after clamping to 0..1. A NaN axis reads as centred or released, never as a held value. Buttons are the XInput mask with the undefined bit 0x0800 cleared. Stick Y is not inverted, because the mapped frame is XInput-shaped.
5. **Refusals.** A frame that is not an object, has a wrong `schema`, lacks an axis or `buttons`, has a non-numeric axis, or has `buttons` that is not an integer in 0..=65535 is refused with a reason. Out-of-range axes are clamped, because that is a value problem, not a shape problem. A refused frame does not restart the stall timer, so a pipe of garbage still neutralises the pad. This holds only if the stall check runs when garbage arrives: the main loop runs `Driver::tick` after every event, not only when its wait times out (a review found it ran on timeout only, so refused frames arriving faster than the tick kept a button held). Lines over 4096 bytes are discarded.
6. **Neutralise.** The pad is centred and every button released when no valid frame arrives for `--timeout-ms` (default 250, range 20 to 10000), when stdin ends, and at shutdown. A failed neutralise is retried on every wake-up and reported once. The loop never writes to a pipe itself while the pad is live: stdout and stderr lines go to a bounded queue drained by a writer thread, which drops its oldest line when full, so a reader that stops draining cannot delay a release. The stall clock uses time of receipt, not the frame's `t_ns`, because the chain may span machines with different clocks. If the process is killed, the driver removes the virtual controller when the handle closes.
7. **Transport.** JSON lines on stdin always. Under `cfg(unix)` the cogbus too, when `WEFTOS_COGBUS` or `--bus` names a socket: `input.gamepad.mapped/<source>`, schema `gamepad.mapped.v1`, policy `drop-oldest`. The source is one configured id (default `gamepad0`, what `gamepad-map` publishes as), validated by the rule shared with `gamepad-in` and `gamepad-map` (1 to 64 ASCII letters, digits, `.`, `_`, `-`); a wildcard is refused, so no other source can keep a button held. `--bus` must be an absolute path. The run ends when every input has ended. The bus never ends by itself, so a bus run continues after stdin closes.
8. **Off Windows.** The cog builds and runs. `--probe` prints `{"available":false,"error":"no_backend","reason":...}` and exits 0. A normal run prints the same status and exits 3 without reading input. `--dry-run` uses a `VirtualPad` that prints each report, with the same stall and end-of-input behaviour, on any platform.
9. **Manifest.** `hardware_requirement` is `v0-appliance`, the only value `cog_lint.py` accepts besides `pi-zero-2w`; the cog does not run on an appliance and `interfaces` is `["none"]`. The catalog has no Windows host value, which is a gap in the lint, not a claim about the hardware.

## Consequences

- A Windows sim sees an XInput pad. A frame costs one `DeviceIoControl` call, well inside a 100 Hz frame rate.
- The driver is retired. The guide says so and tells the user to install only the final release from the project's releases page. A second backend can be written without touching the safety logic.
- `t_ns` and `provenance` ride along and are not used. A single-host chain could later drop frames by age against the local clock. That is not done because it would drop every frame across skewed clocks.
- Android and iOS get the conversion core as WASM, but nothing there can present a virtual gamepad. The `vpad_*` C exports are unmangled on `wasm32` only (`cfg_attr`); native builds keep the functions for the tests and export nothing.

## Verification

Unit tests cover the conversion (scaling, symmetry, clamping, NaN and infinities, the undefined button bit, each axis landing in its own field), every refusal by reason, the driver (first frame, stall releasing once, resume, end of input, garbage not keeping the pad alive, a failing neutralise retried and reported once, a failing update marking the state unknown) and line framing (over-long lines). `tests/cli.rs` runs the binary: usage refusals, the no-backend probe and the exit-3 run, the guide bundle, a dry run neutralising at end of input, and a dry run neutralising a stalled pipe while stdin stays open. The Windows backend is compile-checked for `x86_64-pc-windows-msvc`; running it needs the driver and is a native-Windows check.
