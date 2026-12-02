# What can change the radio

> Three commands write to the T8L. Each needs an explicit command line, and only once the radio has identified itself.

Nothing in the default run writes to the radio, and reading the channels (`--channels`) is a read. These commands do write, and only when a `radio.t8l.cmd` asks. Each is refused with `not_identified`, and nothing is sent, until the radio has answered the device-info read and reported a name containing `T8L`.

| Command | What it sends | Checked afterwards |
|---|---|---|
| `write_settings` | one frame per setting (volume, stick mode, key modes, warnings, power-on time, voltage-warning delay and offset, dynamic-power key) | the cog reads the radio back and compares. If the value is not there, it sends the whole write again, up to two more times, so a setting can be written up to three times before `not_confirmed` |
| `trim_reset` | all four trims set to zero | the cog reads the trims back, with the same re-send (up to three writes) |
| `calibrate` | the stick calibration, three identical frames 500 ms apart, at step `done` | none: the radio does not acknowledge it |

Calibration is stepwise: `centre` reads the stick centres (hold the sticks at centre), `sweep` starts tracking each stick's travel, `done` writes the result only if every stick moved well past centre both ways, and `reset` clears the tracking and writes nothing. `calibrate done` is refused until the sweep is ready.

## Not offered on purpose

- Bind. It must write the ELRS parameter named Bind, read from the radio's parameter list, and that list's format is not decoded. The command is refused and sends nothing; the cog never writes a parameter number a caller supplies.
- Firmware update.
- Factory reset.
- Channel map, direction and travel writes, slide-mid, the trim-reset flags and the voltage-warning value: their wire layout or meaning is not established.
- Any raw frame.

A refused command comes back as an event with `status: "error"` and a `reason`; nothing is sent.
