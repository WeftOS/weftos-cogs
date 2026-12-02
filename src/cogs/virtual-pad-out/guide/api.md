# API reference

> The input frame, the report it becomes, the safety rules and the output lines.

## Input: `gamepad.mapped.v1`

One JSON object per line on standard input, or the cogbus topic `input.gamepad.mapped/<source>` on Unix (one configured source; default `gamepad0`).

| Field | Type | Meaning |
|---|---|---|
| `lx`, `ly`, `rx`, `ry` | number | Sticks, -1 to 1. Values outside the range are clamped. |
| `lt`, `rt` | number | Triggers, 0 to 1. Clamped. |
| `buttons` | integer | XInput bit mask, 0 to 65535. |
| `profile` | string, optional | Active profile name. Not used for the report. |
| `t_ns` | integer, optional | Frame time. Not used for the report. |
| `provenance` | any, optional | Carried by the chain. Not used for the report. |
| `schema` | string, optional | If present it must be `gamepad.mapped.v1`. |

A frame with a missing or mistyped required field is refused. The cog never substitutes a default pad state. A NaN axis reads as centred.

## The XUSB report

Sticks become signed 16-bit values scaled symmetrically (-1 is -32767, 0 is 0, 1 is 32767). Triggers become 0 to 255. Buttons are the XInput mask with the undefined bit 0x0800 cleared. Stick Y is not inverted: the mapped frame is already XInput-shaped.

## Safety

The pad is neutralised, meaning sticks centred, triggers released and all buttons released, when:

- no valid frame has arrived for `--timeout-ms` (default 250);
- standard input ends;
- the cog shuts down.

The stall check runs after every input line, not only when input goes quiet, so a stream of refused lines arriving faster than the check interval cannot hold the pad. A refused frame does not restart the timer.

The cog never waits on its own output while the pad is live: lines for standard output and standard error go through a bounded queue and a writer thread, and when a reader stops draining them the oldest lines are dropped (counted as `lines_dropped` in `ended`). The pad is released on time whatever the reader does.

The stall timer counts time since the last valid frame as received here. It does not compare `t_ns` to the local clock, because the chain can run across machines whose clocks differ.

## Output

JSON lines on standard output, each with an `event`:

| `event` | Fields |
|---|---|
| `ready` | `backend`, `timeout_ms` |
| `started` | the first valid frame was applied |
| `neutralised` | `reason`: `stale`, `input_ended` or `shutdown` |
| `pad_error` | `error` |
| `report` | `report` (only with `--dry-run`) |
| `ended` | `frames`, `refused`, `neutralised`, `pad_errors`, `lines_dropped` |
| `status` | `available`, `backend`, and on failure `error: "no_backend"` and `reason` |

## Exit codes

0 normal, 2 bad usage, 3 no backend (the `status` line says why).
