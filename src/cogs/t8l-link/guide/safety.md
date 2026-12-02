# What can change the radio

> Four commands write to the T8L. Each needs an explicit command line.

Nothing in the default run writes to the radio. These commands do, and only when a `radio.t8l.cmd` asks:

| Command | What it sends | Checked afterwards |
|---|---|---|
| `write_settings` | one frame per setting (volume, stick mode, key modes, warnings, power-on time, voltage-warning delay and offset, dynamic-power key) | the cog reads the radio back and compares; up to three tries, then `not_confirmed` |
| `trim_reset` | all four trims set to zero | the cog reads the trims back |
| `bind` | the ELRS bind start frame, a 2 s wait, then the end frame | none: the radio does not acknowledge it |
| `calibrate` | the stick calibration, three identical frames 500 ms apart, at step `done` | none: the radio does not acknowledge it |

Calibration is stepwise: `centre` reads the stick centres (hold the sticks at centre), `sweep` starts tracking each stick's travel, `done` writes the result only if every stick moved well past centre both ways, and `reset` clears the tracking and writes nothing. `calibrate done` is refused until the sweep is ready.

## Not offered on purpose

- Firmware update.
- Factory reset.
- Channel map, direction and travel writes, slide-mid, the trim-reset flags and the voltage-warning value: their wire layout or meaning is not established.
- Any raw frame.

A refused command comes back as an event with `status: "error"` and a `reason`; nothing is sent.
