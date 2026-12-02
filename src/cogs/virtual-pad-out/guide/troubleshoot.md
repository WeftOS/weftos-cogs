# Troubleshoot

> What each failure looks like and what to do.

## `no_backend`

The cog printed `"error":"no_backend"` and exited with code 3, or `--probe` printed `"available":false`. The `reason` says why.

| Reason starts with | Meaning | Do this |
|---|---|---|
| `the virtual Xbox 360 device exists only on Windows` | You are not on Windows. | Run on the Windows machine that runs the sim, or use `--dry-run`. |
| `the ViGEmBus driver is not installed` | The driver is missing or not running. | Install it. → see **Set up** |
| `virtual pad rejected` | The driver answered and refused. | Restart Windows, then try again. Check that no other program holds all four controller slots. |

## The controller is not in "Set up USB game controllers"

The cog must be running and must have printed `ready`. The device exists only while the cog runs. A wired Xbox 360 pad is listed as **Controller (XBOX 360 For Windows)**.

## A frame was refused

The cog prints `refused frame: <reason>` on its error output and counts it in the final `ended` line. A refused frame does not hold the pad: the stall timer is not restarted by it. The usual reasons are a missing field, a non-numeric axis, or `buttons` that is not an integer from 0 to 65535.

## A button seems stuck

The cog releases everything after the timeout and when its input ends. If a button is held anyway, the cog was probably killed without running its shutdown. Windows removes the virtual controller when the process ends. If a ghost controller remains under "Devices and Printers", remove it there.

## The pad flickers to centre

The input is slower than the timeout. Raise `--timeout-ms`, or find why frames are delayed.
