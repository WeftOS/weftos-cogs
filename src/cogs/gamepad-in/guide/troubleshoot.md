# Troubleshoot

> What each report means and what to try.

| You see | It means | Try |
|---|---|---|
| `"health":"no_device"` | The input layer works and no (matching) device is connected | `--list`; replug; check `--device`; on Linux check you can read `/dev/input/event*` |
| `"health":"no_source"` | The input layer could not be opened; `hint` says why | On Linux check access to `/dev/input`; on Windows see **Set up** |
| `"health":"ambiguous"` | `--device` matched two or more devices | Use more of the name, or the uuid |
| Frames never change | The controller is silent or has no mapping | Move every control, then rerun with `--once` |
| An axis is `null` | The device reported a value that is not a number, or has not reported that axis yet | Move the control; the cog will not guess |
| A hat appears in `axes` | The controller has no SDL mapping, so its hat is two axes | Use the two axes as the hat |

A report with `"provenance":"simulated"` is from `--simulate` and says nothing about a real controller.
