# ADR-190: gamepad-in, HID joystick and gamepad input

**Status**: Proposed
**Date**: 2026-12-02
**Cog**: `gamepad-in` 0.1.0
**Plan**: `docs/plans/t8l-radio-cogs.md`, board card f2e6fc8c

## Context

The T8L radio manager is built as single-purpose cogs chained over mesh topics. One of them only reads a controller: a RadioMaster T8L in USB joystick mode, or any other HID joystick or gamepad. Later cogs map its frames (deadzone, calibration, per-game profile) and present them to a simulator. The reader must work on Windows and macOS, and, by the owner's scope change, on Android and iOS as WASM.

## Decision

1. **One job.** The cog reads a controller and publishes `gamepad.frame.v1` on `input.gamepad.frame`. It opens no serial port, writes nothing to the controller, and maps nothing.
2. **Frame.** `device{id,name,uuid}`, `axes[]` (-1.0 to 1.0), `buttons[]` (bool), `hats[]` (`[x,y]`, each -1, 0 or 1), `t_ns`, plus `provenance` (`live`, or `simulated` with `--simulate`), `health`, `seq`, and `axis_codes[]` and `button_codes[]` holding the platform code of each element. Elements are ordered by ascending code so a position is stable between frames. A value that is not a number is `null`; values outside the range are clamped.
3. **Library plus thin binary.** Everything except platform I/O is in the library `cog_gamepad_in` (frame building, normalisation, device selection, the simulator, argument parsing, JSON-lines reports). The binary and the wasm build share it. The input layer sits behind the `PadSource` trait, so the tests need no hardware.
4. **Input layers.** Native targets use `gilrs` 0.11, with its default event filters switched off so values are the device's own (dead zones belong to the mapping cog). On `wasm32` the source is the browser Gamepad API through `web-sys`. `gilrs` is a dependency of this cog only, under a non-wasm target table, and is not in the workspace manifest.
5. **Transport.** JSON lines on stdout always. On Unix (not wasm) frames are also published on the cogbus (ADR-122) with the `bus.rs` client every bus cog carries; Windows builds and runs without it. Only frames with a device are published, so the bus carries input or nothing. A frame is printed when its reading changes and at least once a second, so a quiet stick is told apart from a dead cog.
6. **Device selection.** With no filter the lowest-numbered device is used. `--device` is a case-insensitive substring of the name or the uuid and must match exactly one device; two matches give `health: "ambiguous"` and no values. `--list` prints the connected devices.
7. **Fail honest.** With no device the cog reports `no_device`; if the input layer cannot be opened, `no_source` with the reason. In both, `device`, `axes`, `buttons`, `hats` and the code arrays are `null` and `hint` says why. It exits 0 for these, as the other cogs do, and exits 2 for a bad argument.
8. **Simulation.** `--simulate` drives synthetic sticks, buttons and a hat through the same frame builder and marks every frame `simulated`. It advances by call count, not the clock, so runs repeat.
9. **Schema registration.** `gamepad.frame.v1` is not yet a schema the WeftOS broker registers (the same position `sdr.v1` was in for ADR-189). Not established: how the broker treats an unregistered schema id.

## Platform support

From the gilrs 0.11.2 README ("Supported features", fetched from the published crate; the backend is `gilrs-core` 0.6.8):

| Platform | Input | Hotplug | Source |
|---|---|---|---|
| Linux and BSD (evdev) | yes | yes | gilrs README |
| Windows | yes | yes | gilrs README |
| macOS | yes | yes | gilrs README |
| Wasm | yes | yes | gilrs README |
| Android | no | no | gilrs README table lists it as unsupported |
| iOS | not listed | not listed | the README does not mention it: not established |

Notes from the same README:
- **Linux** reads `/dev/input/event*`, so the user needs access to those files. Building needs `pkg-config` and the udev development files (`libudev-dev` on Debian).
- **Windows** defaults to Windows Gaming Input, which delivers events only to a process with a window in focus. The `xinput` feature (default features off) avoids that, with the XInput limits that implies. This cog keeps the default; a console-only run on Windows may therefore see no events. Not established: whether the T8L in joystick mode produces events without a window.
- **Wasm** in gilrs only produces events when polled.

Android and iOS: gilrs does not cover Android, and says nothing of iOS. For both, this cog's route is the wasm build reading the browser Gamepad API. Not established: whether the Android and iOS shells that host the WASM expose the Gamepad API in their web views, and whether a T8L is exposed to it. The wasm build is compiled in CI (`wasm32-unknown-unknown`, profile `release-wasm`) but has not been run in a browser.

The browser API has no UUID (`uuid` is empty), reports the device `id` string as the name, and gives no hat for a non-standard pad (it arrives as an axis); a standard-mapping pad reports its d-pad as buttons 12 to 15.

## Consequences

- An element is listed only once the controller has reported it, because gilrs fills its state cache from events. Early frames can omit a stick that has not moved; `axis_codes` and `button_codes` say what is present. Not established on hardware: whether Linux evdev delivers initial state at connect.
- A controller with no SDL mapping reports its hat as two axes, not in `hats`. gilrs's own mapping database decides which controllers are mapped; whether the T8L is among them is not established.
- The sign convention of hat Y is whatever gilrs reports. Not established against hardware.
- `interfaces` is `["none"]` in `cog.toml` because the interface vocabulary has no HID entry. That understates what the cog opens.

## Verification

Unit tests cover the frame builder (ordering, clamping, null for non-numbers, the serialised shape, null frames), hat quantisation, the change-and-heartbeat throttle, device selection (name, uuid, case, no match, ambiguous), `poll_frame` against a fake source (including the no-device, ambiguous and unavailable reports and provenance), the simulator, the reports and argument parsing including refusals. `tests/cli.rs` runs the binary: `--help`, argument refusal (exit 2, empty stdout), the simulated frame shape, `--list`, the device filter and its miss report, a live run with no controller, and a continuous run that stops cleanly when stdout closes. Not covered: a real controller, the T8L, the Windows backend and the wasm build at run time.
