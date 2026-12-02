# Start here

> Turn a joystick or gamepad into frames that other cogs can read.

`gamepad-in` reads any HID joystick or gamepad and publishes one `gamepad.frame.v1` reading per change: the stick and trigger values, which buttons are down, and the hat switches. It reads and never writes to the controller.

## The short path

1. **Plug the controller in.** A RadioMaster T8L in USB joystick mode counts, as does any other pad. → see **Set up**
2. **List it.** `cog-gamepad-in --list` prints the connected devices. → see **Set up**
3. **Read it.** `cog-gamepad-in --once` prints one frame. Move a stick and run it again. → see **Set up**
4. **Chain it.** A mapping cog reads the frames; on a Unix node they are on the cogbus, elsewhere pipe stdout. → see **API**

You can test with no controller: `--once --simulate` prints a synthetic frame marked `simulated`.

## How the signal flows

```diagram
flow
```

## Honest limits

- An element (axis or button) is listed once the controller has reported it. A stick that has not moved since the cog started can be missing from the first frames. Each frame lists the platform code of every element it carries.
- A controller with no SDL mapping reports its hat as two axes, not as a hat.
- No controller means a `no_device` report with null values. The cog never invents input.
