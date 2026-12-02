# API reference

> Lines in, lines out, and the cogbus topics.

## stdin and stdout

One JSON object per line. Lines longer than 64 KiB are dropped and counted.

**Frame in** (`gamepad.frame.v1`):

```json
{"schema":"gamepad.frame.v1","device":{"id":0,"name":"T8L","uuid":"..."},
 "axes":[0.1,-0.2,0.0,0.0,-1.0,-1.0],"buttons":[true,false],"hats":[[0,1]],
 "t_ns":1790713871540000000,"provenance":{"kind":"hid"}}
```

`axes` are -1 to 1. A hat is `[x, y]` with each of -1, 0, 1; x is positive to the right and y positive up. `schema` may be left out when `axes` is present. `device` is not used by the mapper.

**Profile message in** (`gamepad.profile.v1`):

```json
{"schema":"gamepad.profile.v1","op":"select","name":"flight-sim-4ch"}
{"schema":"gamepad.profile.v1","op":"replace","name":"flight-sim-4ch","profile":{"axes":{"lx":{"source":3}}},"persist":true}
```

`select` loads a stored profile. `replace` validates the body, stores it (unless `persist` is false) and makes it active. A refused message leaves the active profile alone.

**Mapped frame out** (`gamepad.mapped.v1`):

```json
{"schema":"gamepad.mapped.v1","lx":0.0,"ly":0.0,"rx":0.1,"ry":0.2,"lt":0.0,"rt":0.0,
 "buttons":4096,"profile":"flight-sim-4ch","t_ns":1790713871540000000,"provenance":{"kind":"hid"}}
```

`provenance` is passed through unchanged, or `null` when the frame had none.

## Diagnostics

stderr carries short messages and, when the cog ends, one summary line with the counters: `mapped`, `malformed`, `oversized`, `unmappable`, `profile_switches`, `profile_errors`.

## Cogbus (Unix)

| Direction | Topic | Schema |
|---|---|---|
| in | `input.gamepad.frame` | `gamepad.frame.v1` |
| in | `input.gamepad.profile` | `gamepad.profile.v1` |
| out | `input.gamepad.mapped` | `gamepad.mapped.v1` |

## Flags

`--once`, `--frames N`, `--simulate`, `--rate-hz`, `--profile`, `--profiles-dir`, `--bus`, `--name`, `--source`, `--help`.

## WebAssembly

The library builds for `wasm32-unknown-unknown`. The host calls `set_profile_toml(name, text)`, `select_profile(name)`, `handle_line(line)` and reads `profile_toml(name)` to store a replaced profile. The library does no I/O there.
