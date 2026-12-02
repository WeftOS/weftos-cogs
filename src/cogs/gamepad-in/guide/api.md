# API reference

> The frame, the list report, the options and the bus topic.

## Frame `gamepad.frame.v1`

One JSON line on stdout, and on the bus as `input.gamepad.frame/<source>` when a bus is configured (only frames with a device are published).

| Field | Type | Meaning |
|---|---|---|
| `schema` | string | `gamepad.frame.v1` |
| `provenance` | string | `live`, or `simulated` with `--simulate` |
| `health` | string | `ok`, `no_device`, `no_source`, `ambiguous` |
| `seq` | number | counts polls since start |
| `t_ns` | number | wall clock, nanoseconds since the Unix epoch (a timestamp only; the cadence is kept on a monotonic clock) |
| `device` | object or null | `id`, `name`, `uuid` (32 hex digits; empty in a browser) |
| `axes` | array or null | numbers in -1.0 to 1.0, or `null` for a value that was not a number |
| `axis_codes` | array or null | the platform code of each axis, ascending. Map by code: the list is fixed for a connected device on Linux (every axis the device declares), and on Windows and macOS grows only as the device reports a new axis |
| `buttons` | array or null | `true` when down |
| `button_codes` | array or null | the platform code of each button, ascending |
| `hats` | array or null | `[x, y]` each -1, 0 or 1 |
| `hint` | string | only when `health` is not `ok`: the reason |

**Cadence.** While a device is connected the stream is 10 Hz or faster: a frame whenever the reading changes and never more than 100 ms (nominal) between frames. A consumer should treat more than 250 ms without a frame as a dead source. Reports with no reading repeat about once a second.

When `health` is not `ok`, `device`, `axes`, `buttons`, `hats` and the code arrays are all `null`.

## List `gamepad.list.v1`

`--list` prints `health`, `count` and `devices[]` (`id`, `name`, `uuid`).

## Options

`--once`, `--list`, `--device`, `--rate`, `--source`, `--bus`, `--simulate`, `--help`. A bad or unknown option exits 2 and prints nothing on stdout.
