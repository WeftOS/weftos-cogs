# Start here

> Make a controller or an RC radio behave the way a particular game expects.

The `gamepad-map` cog sits between a controller reader and a virtual-pad writer. It takes the raw axes and buttons of any joystick, applies a deadzone, a response curve, calibration and the active per-game profile, and gives back an XInput-shaped frame: left and right sticks, two triggers and a button bitmask.

It has one job. It does not read hardware and it does not present a device to the operating system. It also never runs a game: a profile can store a launch command, but only a front end that the user clicks ever starts it.

## The chain

On Windows the cogs are joined by pipes:

```
cog-gamepad-in | cog-gamepad-map | cog-virtual-pad-out
```

On macOS and Linux the same cogs can also talk over the cogbus. The pipe form works everywhere, and a mobile or browser host uses the WebAssembly build of the same mapper.

## Try it without a controller

```
cog-gamepad-map --once --simulate
```

prints one `gamepad.mapped.v1` line made from a synthetic frame. The output is marked simulated in its `provenance`.

## Next

1. Copy an example profile from this guide into your profiles directory. See **Profiles**.
2. Start the cog with `--profile <name>`, or send a profile message while it runs. See **API**.
3. If frames disappear, see **Troubleshooting**.
