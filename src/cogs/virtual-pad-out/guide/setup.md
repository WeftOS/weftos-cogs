# Set up

> Install the driver, run the chain, and check the pad in Windows.

## 1. Install the ViGEmBus driver

1. Download the ViGEmBus setup program from the project's GitHub releases page, the file named like `ViGEmBus_1.22.0_x64_x86_arm64.exe`. The project is archived, so this is the final release, version 1.22.0. Use no other source.
2. Run it as an administrator and follow the prompts. It installs a kernel-mode driver, so Windows asks for approval.
3. Run the setup a second time if the first run reports success but the device is missing. The retired project notes that an in-place upgrade can need two runs.
4. Restart Windows if the installer asks.

The older installers added an automatic updater that contacted a domain the author no longer controls. The final release removed it. If you have an older install, run the installer for 1.22.0 over it.

## 2. Check the backend

```
cog-virtual-pad-out --probe
```

One JSON line. `"available":true` means the driver answered. `"error":"no_backend"` with a reason means it did not. → see **Troubleshoot**

## 3. Run the chain

```
cog-gamepad-in | cog-gamepad-map | cog-virtual-pad-out
```

On start the cog plugs in a virtual controller and prints `{"event":"ready",...}`. Windows plays its device-connect sound. When the cog stops, the controller is removed and Windows plays the disconnect sound.

To try it without the other cogs, paste a frame on standard input:

```
{"lx":1.0,"ly":0,"rx":0,"ry":0,"lt":0,"rt":0,"buttons":4096,"profile":"test","t_ns":0}
```

`buttons` is the XInput bit mask; 4096 (0x1000) is the A button.

## 4. Check the pad in Windows

1. Press the Windows key, type `joy.cpl` and press Enter. This opens "Set up USB game controllers".
2. Select **Controller (XBOX 360 For Windows)** and choose **Properties**.
3. Move the controls. The crosshairs for the two sticks, the trigger bar and the button lights should follow the input. While frames are flowing the pad is live. Stop the input and, after the timeout, everything returns to centre and every button light goes off.

If the entry is absent, see **Troubleshoot**.

## Options

| Option | Meaning |
|---|---|
| `--timeout-ms N` | Neutralise after N ms without a valid frame. 20 to 10000, default 250. |
| `--dry-run` | Print the XInput report for each frame and send nothing. Works on any platform. |
| `--probe` | Report whether a backend is present, then exit. |
| `--source NAME`, `--bus PATH` | Unix only: read the cogbus topic `input.gamepad.mapped/NAME`. `NAME` is one source id (1 to 64 letters, digits, `.`, `_`, `-`; default `gamepad0`, what `gamepad-map` publishes as). A wildcard is refused: only the source you name can keep the pad live. `PATH` is an absolute socket path. |
