# T8L radio manager

Configure a RadioMaster T8L over its USB serial port, and use it as a game controller in Windows
simulators with a profile per game. Board card f2e6fc8c. Plan: `docs/plans/t8l-radio-cogs.md`.

It is four cogs and one app:

| Part | Does one thing |
|---|---|
| `t8l-link` | talks to the T8L over USB serial: reads and (on request only) writes settings, streams the live channels |
| `gamepad-in` | reads any HID pad |
| `gamepad-map` | applies deadzone, curve, calibration and a per-game profile |
| `virtual-pad-out` | presents the mapped result to Windows as an Xbox 360 controller (ViGEmBus) |
| `weft-t8l-scope` (`crates/cog-t8l-scope`) | the app: starts the cogs, shows them, sends commands |

The chain for flying a sim on Windows is:

```
radio --USB serial--> cog-t8l-link --channels --> cog-gamepad-map --> cog-virtual-pad-out --> the sim
```

The scope starts those three as child processes and relays between them, so you run one program.

## Setup

You need the scope and the cog binaries in one folder, or the scope told where they are with
`--cogs-dir`. They are built from this repository (there is no installer yet):

```
cargo build --locked --release -p cog-t8l-scope --bin weft-t8l-scope
cargo build --locked --release --manifest-path src/cogs/t8l-link/Cargo.toml
cargo build --locked --release --manifest-path src/cogs/gamepad-in/Cargo.toml
cargo build --locked --release --manifest-path src/cogs/gamepad-map/Cargo.toml
cargo build --locked --release --manifest-path src/cogs/virtual-pad-out/Cargo.toml
```

Copy `weft-t8l-scope`, `cog-t8l-link`, `cog-gamepad-in`, `cog-gamepad-map` and
`cog-virtual-pad-out` (all with `.exe` on Windows) into one folder.

### Try it with no radio

```
weft-t8l-scope --simulate
```

This runs the whole chain on a simulated radio. The virtual pad only prints reports; it does not
present a controller to the system. Every value is marked `simulated`.

### macOS

1. Put the T8L in USB serial (VCP) mode and plug it in.
2. The port is `/dev/cu.usbmodemXXXX` (`ls /dev/cu.usbmodem*`). Pick it in the bar under
   **T8L on a serial port**, or start with `weft-t8l-scope --device /dev/cu.usbmodemXXXX`.
3. Close the vendor web page and any other serial tool: only one program can hold the port.
4. Press **Start**. The Device tab fills in once the radio answers.

There is no virtual pad on macOS (`virtual-pad-out` presents a controller on Windows only). The
bar offers a dry run, which prints the reports and sends nothing.

### Windows

1. Put the T8L in USB serial mode and plug it in. The port is `COMn` (Device Manager, Ports).
2. Install the ViGEmBus driver (see the note below), then check it:
   `cog-virtual-pad-out --probe` should print `"available":true`.
3. Start `weft-t8l-scope`. Pick the `COMn` port, tick **stream channels**, set **virtual pad** to
   **live**, and press **Start**.
4. In `joy.cpl` (Set up USB game controllers) the virtual Xbox 360 controller appears. The
   moving bars on the Controller tab should move the pad there.

The scope reads the radio's channels through `t8l-link --channels` rather than `gamepad-in`,
because the Windows input layer `gamepad-in` uses (Windows Gaming Input) delivers input only to
a window that has focus, and a sim has focus, not the scope. `gamepad-in` is still there for any
other HID pad.

### ViGEmBus is retired

`virtual-pad-out` depends on the ViGEmBus kernel driver and the `vigem-client` crate. Both are
frozen. The driver's project is archived; its last release is 1.22.0 (2023-11-02) and it will get
no security fixes. `vigem-client` was last released in 2022. They still work. Install only the
final release from the project's GitHub releases page, and no other source. If you only need a
HID joystick (a T8L in USB joystick mode already looks like one to Windows), you do not need
`virtual-pad-out` at all. The backend sits behind a trait so another one can replace it. Details
and sources: `docs/adrs/ADR-192-virtual-pad-out.md`.

## The three tabs

### Device

Shows the radio's identity (name, firmware, ELRS firmware, serial), its link state and the
settings it reports. If the link is simulated it says so.

- **Settings.** Edit the form. A table previews exactly what **Apply...** would write (setting,
  what the radio has, the new value). Apply holds the write in a confirm bar; nothing is sent
  until you press **Confirm write**. Esc cancels. The cog then reads the radio back and compares;
  the result appears under Command results and in the status line.
- **Trims.** **Trim reset...** is a write and needs the same confirm click.
- **Stick calibration.** Hold the sticks at centre and press **1 Read centres**. Press **2 Start
  sweep** and move every stick through its full travel. Press **3 Write calibration...** (enabled
  when every stick has moved far enough) and confirm. **Reset sweep** clears the tracking and
  writes nothing.
- **Bind** is shown but disabled: parameter list format not decoded yet. The cog refuses it too,
  and sends nothing.

Writes are refused until the radio has identified itself as a T8L (`not_identified`). Reads are
sent at once. Nothing writes at start.

### Controller

Left, the raw input (`gamepad.frame.v1`): one bar per axis, labelled by its platform code, and
the buttons and hats. Right, what the mapper produced (`gamepad.mapped.v1`): the two sticks, the
two triggers and the XInput buttons. Three badges say whether the source is alive (a source with
no frame for more than 250 ms is called dead, the same rule the virtual pad uses to let go of
buttons), whether the data is live or simulated, and whether the mapper is producing output.

If frames arrive but the mapper says it is silent, the active profile reads inputs the source
does not have. The built-in profile reads buttons and a hat, and the T8L channel stream has
neither, so it refuses every T8L frame. Starting the chain on a T8L therefore activates the
`t8l-starter` profile (channels 0 and 1 on the right stick, 2 and 3 on the left stick, 4 and 5 on
the triggers). It is a starting point; see below.

Under the bars, the active profile's axes can be edited: source (platform code or index),
invert, deadzone, response curve and calibration min, centre and max. **Apply to mapper** changes
what the running mapper does and stores nothing. **Save** and **Save as** store it in the
profile library. Values the mapper would refuse (a deadzone of 1 or more, a curve outside
0.1 to 10, a calibration that is not min < centre < max) are refused before they are sent.

### Games

A list of profiles on the left, a TOML editor on the right. **New from T8L starter** and **New
from standard pad** create one. The editor tells you at once whether the text is a valid profile
and why not. **Save** writes it. **Make active** sends it to the mapper. **Delete...** asks
first.

Profiles are files, one per game: `<config dir>/weftos/gamepad-profiles/<name>.toml`
(`%APPDATA%\weftos\gamepad-profiles` on Windows, `~/Library/Application Support/weftos/gamepad-profiles`
on macOS), or `--profiles-dir`. They are read, validated and written by `gamepad-map`'s own code,
so a profile the scope saves is one the mapper loads. The mapper rewrites the file from the parsed
profile, so **comments in a hand-written profile are not kept** when the scope saves it. Example
profiles with comments are in `src/cogs/gamepad-map/guide/`.

A profile may carry a launch command:

```toml
[launch]
program = "C:/Sims/FlightSim/sim.exe"
args = ["--fullscreen"]
```

**Launch** runs the saved profile's program, as an absolute path, with each argument as a
separate argument, directly and never through a shell. It runs only when you press it, never at
start, and not when the editor has unsaved edits.

## Web and phones

The scope also builds for the browser (`wasm32-unknown-unknown`). There the cogs' pure libraries
run inside the page on a simulated radio, and the browser's Gamepad API is available as a source.
Launching programs and the virtual pad are not possible from a browser, and a real radio needs
Web Serial, which is not wired yet. Android and iOS are meant to run this build.

## What is not established yet

- **No real T8L has been connected.** Every radio value shown so far comes from the simulator,
  which is built from the protocol spec's test vectors. The first real read, and every write, is
  still to be done. The owner connects the radio for the hardware check.
- **What the channel values mean.** The channel stream is `(raw - 1500) / 512`, from the vendor
  page's 988, 1500 and 2012. Whether the radio reports channels before or after mixing, which
  stick drives which channel in your stick mode, and the direction of each channel are not
  established. The `t8l-starter` profile is a guess at a sensible layout; check it against the
  Controller bars and edit it.
- **Bind.** The ELRS parameter list format is not decoded, so Bind is disabled.
- **Not written at all:** firmware update, factory reset, channel map, direction and travel
  writes, slide-mid and the trim-reset flags. Their wire layout or meaning is not established
  (`docs/hardware/t8l-protocol.md`).
- **The virtual pad has never run.** `virtual-pad-out` is checked on Windows only by compiling
  for `x86_64-pc-windows-msvc`, and in dry-run mode on Linux. Nothing has presented a controller
  to a real Windows sim yet.
- **The scope has not been looked at on a screen.** It builds, passes its tests (including a
  headless draw of every tab in every state), and its child-process transport runs against the
  real cog binaries on the simulated radio. A person has not yet used the window.
- **Windows and macOS** runs of the scope are not done: Linux CI built and tested it, and
  Windows was compile-checked.
- **Android and iOS.** Whether their web views expose the Gamepad API is not established, and the
  browser build's Gamepad source has not been run in a browser.
- **Hard exit.** Children are stopped on a normal exit. If the scope is killed outright,
  `t8l-link` keeps running after its input closes (it is built to), so it can outlive the scope.
- **Cogbus transport** for the scope (Unix) is not written; the `Chain` trait is where it goes.
