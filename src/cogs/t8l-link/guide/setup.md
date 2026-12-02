# Set up

> Find the port, try a read-only run, then leave the cog running.

## Find the serial port

Put the T8L in its USB serial (VCP) mode and plug it in. The cog does not search for the port, so name it:

- Linux: usually `/dev/ttyACM0`. `ls /dev/ttyACM*` before and after plugging in shows which.
- macOS: `/dev/cu.usbmodemXXXX`.
- Windows: `COM3` (Device Manager, Ports).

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

This sends three reads (device info, channel map, trim and centre) and prints the result. It writes nothing. If the radio is not found you get a state with `connected: false` and the reason, and the exit code is still 0.

## Run it

```
cog-t8l-link --device /dev/ttyACM0
```

The cog keeps the port, publishes state, and waits for commands on stdin (JSON lines). On Linux and macOS it also joins the node's cogbus when `WEFTOS_COGBUS` or `--bus` names the socket. On Windows only stdin and stdout are used, so chain it with pipes.

The baud rate is 460800. On Windows, with no `--baud`, the cog tries 420000 first and then 460800, as the vendor page does.
