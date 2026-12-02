# T8L radio manager as cogs

Status: implemented 2026-12-02; hardware test pending. Approved 2026-12-02 (split, dependencies, test hosts). Branch `feat/t8l-radio-cogs`.

Date: 2026-12-02

Board card: `f2e6fc8c` "T8L radio manager: egui app for RadioMaster T8L config and Windows game-controller compatibility" (WeftOS board).

## Purpose

Configure a RadioMaster T8L over its USB VCP serial port without the browser Web Serial page, and make the T8L usable as a game controller in Windows simulators with per-game profiles.

The card was written as one crate (`crates/weftos-t8l`, binary `weft-t8l`). The owner asked on 2026-12-02 for it to be built as single-purpose cogs instead: one cog does one job, the cogs are chained over mesh topics, and the egui app is a companion that subscribes and sends commands. This plan replaces the single-crate scope. The card's acceptance criteria still apply.

## Cogs

| Cog | One job | In | Out | Runs on |
|---|---|---|---|---|
| `t8l-link` | Talk to the T8L over USB VCP serial: the `0xA5 0x55` frame codec, read and write settings, bind, trim reset, calibration, firmware and version | serial port; `mesh.radio.t8l.v1.cmd` | `mesh.radio.t8l.v1.state`, `.v1.event` | the node the T8L is plugged into |
| `gamepad-in` | Read any HID joystick (the T8L in USB joystick mode, or any other pad): axes, buttons, hats | HID (gilrs) | `mesh.input.gamepad.v1.frame` | the node the controller is plugged into |
| `gamepad-map` | Apply deadzone, calibration and a per-game profile (axis and button mapping) | `mesh.input.gamepad.v1.frame`; profiles (TOML, user config dir); `mesh.input.gamepad.v1.profile` | `mesh.input.gamepad.v1.mapped` | anywhere |
| `virtual-pad-out` | Present the mapped frames to Windows as a virtual controller that sims can see (ViGEm) | `mesh.input.gamepad.v1.mapped` | a virtual XInput or DS4 device | the Windows node running the sim |

The egui companion is `crates/cog-t8l-scope`, in the style of the existing `cog-*-scope` crates. It has three tabs:
- **Device:** drives `t8l-link`.
- **Controller:** shows `gamepad-in` and `gamepad-map` live, and edits deadzone and calibration.
- **Games:** edits and selects profiles, including each profile's launch command.

It owns no hardware, so it can run on any node.

`gamepad-in`, `gamepad-map` and `virtual-pad-out` are not T8L-specific on purpose. Any controller can reuse them.

Each cog gets a `cog.toml`, an ADR-104 guide (`guide/guide.toml` plus Markdown) and a topic contract. Topics follow the `mesh.<domain>.v1.*` pattern.

## Lanes

1. **Protocol spec (no new dependencies).** Reverse-engineer the `0xA5 0x55` frame family from the public page `https://radiomaster-rc.github.io/RM-Web-Page/Connection.html`. Write `docs/hardware/t8l-protocol.md`, covering every frame, field and CRC, plus test vectors computed with the page's own JS.
2. **`t8l-link`.** Codec round-trip tests for every documented frame, including the CRC vectors. Serial transport on `serialport = { version = "4", default-features = false }`, which `ld6002-radar`, `ld6004-radar` and `ld2450-radar` already use.
3. **`gamepad-in`.** Adds the new dependency `gilrs`.
4. **`gamepad-map`.** Profile schema, persist and reload tests.
5. **`virtual-pad-out`.** Adds the new dependency `vigem-client`. Windows only.
6. **`cog-t8l-scope`.** egui companion.
7. **Docs.** `docs/guides/t8l-radio-manager.md` and the per-cog guides.

Each lane builds in its own worktree. Builds and tests run on the CI host, not the Mac. Rust lanes load `rust-best-practices`, and reviews use `rust-review`. Windows code is checked with `cargo check --target x86_64-pc-windows-msvc`.

## Decisions (owner, 2026-12-02)

1. **Split approved** as in the table above.
2. **Dependencies approved where a cog introduces them.** Cogs are standalone crates outside the workspace (`exclude = ["src/cogs/*"]`), so `gilrs` goes only into `gamepad-in/Cargo.toml` and `vigem-client` only into `virtual-pad-out/Cargo.toml`, under a Windows target. Nothing is added to the workspace `Cargo.toml`.
3. **Test hosts:** Windows, macOS, Android and Apple (macOS and iOS). Android and iOS are in scope and run the cogs as WASM (see Transport).
4. **Hardware check:** the owner connects the T8L when the cogs are ready to test.

## Contracts

Topic names and schemas follow the existing cog convention (`[[inputs]]` and `[[outputs]]` in `cog.toml`, for example `audio.pcm` with schema `pcm.s16le.v1`).

| Topic | Schema | Writer | Readers | Class |
|---|---|---|---|---|
| `radio.t8l.state` | `t8l.state.v1` | `t8l-link` | scope | reading: connection, firmware/version, settings snapshot |
| `radio.t8l.event` | `t8l.event.v1` | `t8l-link` | scope | event: command result (`ok` or an error), bind/calibration progress |
| `radio.t8l.cmd` | `t8l.cmd.v1` | scope (the one source named by `t8l-link --cmd-source`) | `t8l-link` | command: `read_settings`, `write_settings{...}`, `bind` (refused for now: no argument, writes nothing), `trim_reset`, `calibrate{step}`, `version`; each has a client `id` that is echoed in the event. Writes are refused (`not_identified`) until the radio has identified itself as a T8L |
| `input.gamepad.frame` | `gamepad.frame.v1` | `gamepad-in`, or `t8l-link --channels` | `gamepad-map`, scope | reading: `device{id,name,uuid}`, `axes[]` in -1.0..1.0 (`null` for not-a-number), `axis_codes[]`, `buttons[]` as bool, `button_codes[]`, `hats[]`, `health`, `t_ns` |
| `input.gamepad.profile` | `gamepad.profile.v1` | scope | `gamepad-map` | command: select or replace the active profile |
| `input.gamepad.mapped` | `gamepad.mapped.v1` | `gamepad-map` | `virtual-pad-out`, scope | reading: XInput-shaped `lx,ly,rx,ry,lt,rt` plus a `buttons` bitmask, the active `profile`, `t_ns` |

**Frame stream timing.** `gamepad.frame.v1` is a **stream at 10 Hz or faster** while a device is connected: `gamepad-in` sends a frame whenever the reading changes and never more than 100 ms (nominal, monotonic clock) after the previous one, and its `--rate` is at least 10. A consumer treats **more than 250 ms without a frame as a dead source** and fails safe: `virtual-pad-out` neutralises the pad after 250 ms. A held switch is therefore re-sent every 100 ms and never released by the timeout. Reports with no reading (`no_device`, `no_source`, `ambiguous`) are sparse (about 1 Hz) and not published on the bus.

**Element addressing.** Each axis and button in a frame carries its platform code (`axis_codes`, `button_codes`, same order and length as the values). A profile (`gamepad-map`) names an input by **code**, which stays the same when other axes appear; the **index** into the array is a fallback for senders without codes and shifts if the sender lists a different set. A `null` value is neutral for the profile entries that read it only; a frame whose `health` is not `ok` is dropped, not mapped.

**Source ids.** One rule for `gamepad-in --source`, `gamepad-map --name` and `--source`, and `virtual-pad-out --source`: 1 to 64 ASCII letters, digits, `.`, `_` or `-`. `virtual-pad-out` subscribes to one source (default `gamepad0`, what `gamepad-map` publishes as), never `*`. `--bus` is an absolute socket path.

**Channel stream from `t8l-link` (`--channels`, off by default).** Windows Gaming Input delivers only to focused windows, so `t8l-link` can publish the radio's live channels itself: it polls command `02` (read raw channels, a read) at `--channels-hz` (default 50, as the vendor page does every 20 ms) and publishes each reply as `input.gamepad.frame` in `gamepad-in`'s shape:
- `device` is `{id:"t8l", name:"RadioMaster T8L", uuid:"t8l"}`.
- `axes` always has 10 entries (channels 0 to 9) with `axis_codes` `[0..9]`, so positions are stable. Each is `(raw - 1500) / 512` clamped to -1..1, from the page's 988 / 1500 / 2012 min, mid and max. A missing or implausible channel is `null`.
- `buttons`, `button_codes` and `hats` are empty.
- `provenance` is `live` or `simulated`. `health` is `ok`, or `no_device` / `no_source` with null values and a `hint` when no reading arrived for 500 ms, repeated every 500 ms.
- Frames pause while a command or the calibration sweep runs. The poll never writes. Details in ADR-193, decision 11.

**Command source.** The cogbus `radio.t8l.cmd/<source>` is read for exactly one source, set with `t8l-link --cmd-source <id>`; there is no wildcard, and without the option the cog takes no commands from the bus (stdin still works). The scope must publish its commands under that id.

**Transport.** The cogbus (ADR-122) is a Unix socket with `SCM_RIGHTS` and shared memory, so it does not exist on Windows. Every cog in this set must therefore support two transports:
- The cogbus where it is present (macOS, Linux).
- JSON lines on stdin and stdout everywhere, Windows included.

On Windows the chain is a pipe: `cog-gamepad-in | cog-gamepad-map | cog-virtual-pad-out`. The scope either joins the bus or starts the chain as child processes and talks to them over their stdin and stdout. JSON lines on stdout is already how cogs report. Reading stdin is new and is shared by all five crates.

**WASM (Android, iOS, browser).** Each cog is a library plus a thin native binary. The library holds everything except platform I/O: the codec, the mapper, the frame builders and the JSON-lines handling. It compiles to `wasm32-unknown-unknown` (profile `release-wasm`, as the egui scopes already do) and to `wasm32-wasip2` for the WeftOS WASM host (ADR-100's `wasm/<id>.wasm` artifact).

On wasm the host supplies I/O:
- `gamepad-in` reads the browser Gamepad API (`web-sys`).
- `t8l-link` takes a host-supplied byte stream. That stream is Web Serial where the browser has it, or the native app's USB serial otherwise, so the codec never depends on the transport.
- `gamepad-map` has no I/O.
- `virtual-pad-out` is Windows-only by nature. Its wasm build is the report-conversion core only.

Every lane's CI run includes a `wasm32-unknown-unknown` build of its library.

**Writes to the radio.** Only `t8l-link` opens the serial port, and it holds the port exclusively while it runs. Settings writes, bind, trim reset and calibration happen only on an explicit `radio.t8l.cmd`; nothing writes at start. The HTTP export stays read-only and loopback by default, as in the other cogs. Firmware flashing is deferred to a follow-up card unless the protocol spec shows a safe, documented flow.

**Profiles.** Each profile is a TOML file in the user config directory (`<config>/weftos/gamepad-profiles/<game>.toml`). It holds the axis and button map, deadzone, curve and the launch command. The launch command is a fixed program path plus an argument list. It is never passed through a shell, and the scope runs it only when the user presses Launch.

## Open

- On Windows, gilrs's default Windows Gaming Input backend delivers events only to a process that owns a focused window (gilrs 0.11.2 README). A headless `gamepad-in` in a pipe will therefore not see the T8L while a sim has focus. Resolved for the T8L: `t8l-link --channels` reads the live channels over serial (command `02`) and publishes them as gamepad frames, so the Windows chain does not depend on window focus. Other controllers on Windows still need `gamepad-in` hosted in a focused window (the scope app) or a raw HID backend.
- gilrs lists Android as unsupported and does not list iOS. On mobile, `gamepad-in` uses the browser Gamepad API (WASM). Whether Android and iOS web views expose that API is not established.
- `vigem-client` relies on the ViGEmBus driver. ViGEmBus is retired upstream (archived, last release 2023-11, no successor; ADR-192). The cog uses it behind a `VirtualPad` trait so a replacement backend can be added. A T8L in USB joystick mode already appears to Windows as a HID joystick, so `virtual-pad-out` is needed only for sims that require XInput or a remapped layout.

## Status (2026-12-02)

| Item | State |
|---|---|
| Protocol spec | `docs/hardware/t8l-protocol.md`, from the vendor page only |
| `t8l-link`, `gamepad-in`, `gamepad-map`, `virtual-pad-out` | built; the cog gate (`--fast`), the WASM library build and `x86_64-pc-windows-msvc` checks pass for each |
| `cog-t8l-scope` | built; clippy, tests, the WASM build and the Windows check pass |
| End-to-end (simulate) | `scripts/t8l-chain-e2e.sh`: `t8l-link --simulate --channels` into `gamepad-map` into `virtual-pad-out --dry-run`, mapped reports arrive |
| rust-review | one pass over the four cogs; every Must fix and Should fix item is fixed, with tests |
| Hardware | not run: no T8L connected, and the virtual pad has not run on Windows |
| Bind | refused until the ELRS parameter list format is decoded (needs a capture) |
| WASM I/O | Web Serial is a stub; the browser Gamepad API source has not run in a browser |

## Done when

- `t8l-link` reads the settings from a real T8L in VCP mode.
- A Windows sim sees the mapped controller.
- Profiles persist and reload.
- The protocol and guide docs exist.
- Every cog is clippy-clean.
