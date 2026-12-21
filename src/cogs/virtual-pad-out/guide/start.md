# Start here

> Make a mapped controller show up in Windows as an Xbox 360 pad that games can see.

`virtual-pad-out` takes `gamepad.mapped.v1` frames, the output of the `gamepad-map` cog, and presents them to Windows as a virtual Xbox 360 controller. A simulator that only understands XInput, or that needs a remapped layout, then sees an ordinary pad.

You do not need this cog for every sim. A radio in USB joystick mode already appears to Windows as a HID joystick, and many sims read that directly. Use this cog when a sim ignores HID joysticks or when a profile remaps the controls.

## The short path

1. **Install the driver.** The virtual device needs the ViGEmBus driver. → see **Set up**
2. **Run the chain.** On Windows the cogs are joined by a pipe: `cog-gamepad-in | cog-gamepad-map | cog-virtual-pad-out`. → see **Set up**
3. **Check the pad.** Open Windows "Set up USB game controllers" and watch the controller move. → see **Set up**

## Safety

If frames stop for longer than the timeout (250 ms by default), or the input ends, the cog centres the sticks, releases the triggers and releases every button. A stalled pipe never leaves a button held. → see **API**

## Other platforms

The cog builds and runs on macOS and Linux, but there is no virtual device there. It says so, and `--dry-run` prints the XInput report each frame would produce, which is useful for checking a profile without Windows.

## The driver is retired

ViGEmBus is no longer maintained by its author. It keeps working, but it gets no fixes. → see **Set up**
