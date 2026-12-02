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
| `t_ns` | number | wall clock, nanoseconds since the Unix epoch |
| `device` | object or null | `id`, `name`, `uuid` (32 hex digits; empty in a browser) |
| `axes` | array or null | numbers in -1.0 to 1.0, or `null` for a value that was not a number |
| `axis_codes` | array or null | the platform code of each axis, ascending |
| `buttons` | array or null | `true` when down |
| `button_codes` | array or null | the platform code of each button, ascending |
| `hats` | array or null | `[x, y]` each -1, 0 or 1 |
| `hint` | string | only when `health` is not `ok`: the reason |

When `health` is not `ok`, `device`, `axes`, `buttons`, `hats` and the code arrays are all `null`.

## List `gamepad.list.v1`

`--list` prints `health`, `count` and `devices[]` (`id`, `name`, `uuid`).

## Options

`--once`, `--list`, `--device`, `--rate`, `--source`, `--bus`, `--simulate`, `--help`. A bad or unknown option exits 2 and prints nothing on stdout.
