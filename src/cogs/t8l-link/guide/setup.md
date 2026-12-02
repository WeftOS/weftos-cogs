# Set up

> Find the port, try a read-only run, then leave the cog running.

## Find the serial port

Put the T8L in its USB serial (VCP) mode and plug it in. The cog does not search for the port, so name it:

- Linux: usually `/dev/ttyACM0`. `ls /dev/ttyACM*` before and after plugging in shows which.
- macOS: `/dev/cu.usbmodemXXXX`.
- Windows: `COM3` (Device Manager, Ports).

Only `/dev/tty*`, `/dev/cu.*`, `/dev/serial/by-id/*` and `COMn` (or `\\.\COMn`) are accepted; anything else is refused.

Only one program can hold the port. Close the vendor web page and any other serial tool first.

## Try it with no radio

```
cog-t8l-link --once --simulate
```

This runs a fake T8L through the same decoder and prints one event and the state, marked `simulated: true`.

## Read the real radio

```
cog-t8l-link --once --device /dev/ttyACM0
```

This sends three reads (device info, channel map, trim and centre) and prints the result. It writes nothing. If the radio is not found you get a state with `connected: false` and the reason, and the exit code is 1: `--once` exits 0 only when the radio answered.

## Run it

```
cog-t8l-link --device /dev/ttyACM0
```

The cog keeps the port, publishes state, and waits for commands on stdin (JSON lines). On Linux and macOS it also joins the node's cogbus when `WEFTOS_COGBUS` or `--bus` names the socket. On Windows only stdin and stdout are used, so chain it with pipes.

The baud rate is 460800. On Windows, with no `--baud`, the cog tries 420000 first and then 460800, as the vendor page does.

## Commands from the bus

On Linux and macOS the cog takes commands from the cogbus only from the one source you name: `--cmd-source scope0` subscribes to `radio.t8l.cmd/scope0`. With no `--cmd-source` the bus carries no commands to the cog; stdin still works.

## Use the radio as a controller

```
cog-t8l-link --device COM3 --channels
```

The cog reads the radio's channels 50 times a second and prints them as `input.gamepad.frame` lines next to the state and events. `--channels-hz` lowers the rate (1 to 50). It writes nothing to do this. See **API**.
