# Set up

> List the device, read a frame, choose between several controllers.

## List and read

```
cog-gamepad-in --list
cog-gamepad-in --once
cog-gamepad-in --once --device t8l
```

`--device` takes part of the device name or its uuid, in any case. If the text matches two devices the cog refuses to choose and says which two; use more of the name or the uuid. With no `--device`, the lowest-numbered device is used.

## Run continuously

`cog-gamepad-in` prints a line when the reading changes and at least once a second. `--rate` sets how often it polls (1 to 250 a second, default 30).

On macOS and Linux, with a cogbus broker, give `--bus <socket>` or set `WEFTOS_COGBUS` and the frames are also published on `input.gamepad.frame/<source>` (`--source`, default `default`). On Windows frames go to stdout only: pipe them into the next cog.

## Linux

The controller is read from `/dev/input/event*`. Your user needs read access to it, which most distributions grant to the logged-in user; otherwise add a udev rule. Building the cog needs `pkg-config` and the udev development files (`libudev-dev` on Debian).

## Windows

Windows Gaming Input only delivers input to a process that has a window in focus, so a console-only process can see no events. If a controller lists but stays silent, that is the first thing to check. See the ADR for the XInput alternative.

## Browsers, Android and iOS

The wasm build reads the browser Gamepad API. A browser shows a controller only after a button is pressed while the page has focus.
