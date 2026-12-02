# Profiles

> One TOML file per game: which input drives which output, and how it feels.

Profiles live in `<user config dir>/weftos/gamepad-profiles/<name>.toml`. The user config directory is `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `~/.config` on Linux. `--profiles-dir` points the cog somewhere else.

The name is the file name without `.toml`. It may contain letters, digits, `-`, `_`, spaces and inner dots. Anything that could escape the directory is refused: path separators, `..`, a leading dot, and Windows device names.

## Reading an input: by code, or by position

`gamepad-in` sends every axis and button with its platform code in the frame's `axis_codes` and `button_codes`. A profile should name an input by that **code**: it is the same control however many other axes the controller has reported so far. Run `cog-gamepad-in --once` to see the codes of your controller.

The fallback is a **position**, the index into the frame's `axes` or `buttons` array. It is only as stable as the list the sender builds, so it can point at a different control if the sender lists a different set of elements. Use it for a sender that sends no codes (hand-written or simulated frames), and note that the built-in standard profile reads by position for that reason.

| Entry | By code (preferred) | By position (fallback) |
|---|---|---|
| axis map | `code = 3` | `source = 0` |
| button map | `button_code = 289` | `button = 0` |
| axis-threshold button | `axis_code = 5` | `axis = 5` |

Give exactly one. A profile that reads a code the frame does not have, or reads a code from a frame that lists no codes, refuses that frame (it is never matched by position instead). A hat is always read by position: the controller reports no code for it.

A `null` value in a frame (an axis the controller reported as not a number, or a button of unknown state) reads as neutral for the entries that use it, and for no others: a stick centres, a trigger and a button release. A frame whose `health` is not `ok` (no controller, no input layer) is dropped and counted as `no_reading`.

## Axes

Six outputs can be mapped: `lx`, `ly`, `rx`, `ry` (sticks, -1 to 1) and `lt`, `rt` (triggers, 0 to 1). An output you leave out is 0.

```toml
[axes.rx]
code = 3            # the platform code of the axis (or: source = 0, an index into the frame's axes)
invert = false
deadzone = 0.03     # fraction of travel treated as zero, 0 up to but not including 1
curve = 1.4         # 1 is linear; above 1 softens the centre
[axes.rx.calibration]
min = -0.97         # the raw values that mean full left, centre and full right
center = 0.01
max = 0.95
```

Order of work for a stick: calibrate (values outside the measured range clamp), invert, deadzone (the rest is rescaled to the full range), then curve on the magnitude. A trigger does the same on a -1 to 1 input and then rescales it to 0 to 1 before the deadzone and curve. Calibration needs `min < center < max`.

## Buttons

Each `[[buttons]]` entry presses one XInput button. Several entries for the same button are ORed.

```toml
[[buttons]]
target = "A"        # A B X Y START BACK LEFT_THUMB RIGHT_THUMB LEFT_SHOULDER RIGHT_SHOULDER GUIDE DPAD_UP DPAD_DOWN DPAD_LEFT DPAD_RIGHT
button_code = 289   # a frame button by code (or: button = 0, an index)

[[buttons]]
target = "B"
axis_code = 5       # a switch channel on an RC radio (or: axis = 5, an index)
threshold = 0.5     # the raw axis value, -1 to 1
when = "above"      # or "below"

[[buttons]]
target = "DPAD_UP"
hat = 0
direction = "up"    # up, down, left or right
```

The button bits are the XInput ones: A is `0x1000`, B `0x2000`, X `0x4000`, Y `0x8000`, and the d-pad is `0x0001` to `0x0008`.

## Launch command

```toml
[launch]
program = "C:/Sims/FlightSim/sim.exe"
args = ["--fullscreen"]
```

The cog only stores this. A front end runs it when the user presses Launch, with the program and arguments kept separate and never passed through a shell. `program` must be an absolute path (`/usr/bin/x`, `C:/Sims/sim.exe`, `C:\Sims\sim.exe` or a `\\server\share` path); a relative one is refused, because what it would run depends on where the front end happens to be started.

## Rules

A profile with a key the schema does not know is refused, so a typo is an error and not a silent no-op. Out-of-range numbers are refused. Profiles are written atomically: a temporary file is written and synced, then renamed over the old one.

## Examples

- `example-flight-sim-4ch.toml`: a 4-channel radio (aileron, elevator, throttle, rudder) on a flight simulator.
- `example-flight-sim-6ch-switches.toml`: the same plus two switch channels as buttons.
