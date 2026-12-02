# API

> Topics, command lines and what is not established.

## Topics

| Topic | Schema | Direction |
|---|---|---|
| `radio.t8l.state` | `t8l.state.v1` | published on change and every 5 s |
| `radio.t8l.event` | `t8l.event.v1` | published, one per command |
| `radio.t8l.cmd` | `t8l.cmd.v1` | subscribed, from the one source named by `--cmd-source` (stdin always works) |
| `input.gamepad.frame` | `gamepad.frame.v1` | published only with `--channels` |

On stdout each body is wrapped as `{"topic","schema","source","t_ms","body"}`. On stdin a command is either that envelope or just the body.

## Commands

Every command has an `id` (a non-empty string or an integer) that the event echoes.

```
{"id":"a","cmd":"version"}
{"id":"b","cmd":"read_settings"}
{"id":"c","cmd":"write_settings","settings":{"volume":10,"stick_mode":2}}
{"id":"d","cmd":"trim_reset"}
{"id":"e","cmd":"bind"}
{"id":"f","cmd":"calibrate","step":"centre"}
```

`write_settings` accepts: `volume` 0..25, `stick_mode` 1..4, `key_modes` (five values, each 1, 2, 3, 4 or 6, for SA to SE), `rx_loss_warning`, `low_power_warning`, `power_on_time` 0..255 (0.1 s), `rx_voltage_delay_s` 0..255, `rx_voltage_offset` -128..127, `dynamic_power_key` 0..6. Any other key is refused.

`bind` takes no argument and is refused for now: it has to write the ELRS parameter named Bind, found by reading the radio's parameter list, and that list's format is not decoded. The cog never writes a parameter number a caller names, so `param_num` is refused as an unexpected field and nothing is sent.

Write commands (`write_settings`, `trim_reset`, `calibrate` step `done`) are refused with `not_identified`, and nothing is sent, until the radio has answered the device-info read and reported a name containing `T8L`. Run `version` or `read_settings` first if the start-up read failed.

## Events

```
{"id":"c","cmd":"write_settings","status":"ok","detail":{...},"simulated":false}
{"id":"c","cmd":"write_settings","status":"error","reason":"not_confirmed","detail":"volume: wrote 12, radio reports 10","simulated":false}
```

Reasons: `bad_command`, `missing_id`, `wrong_topic`, `unknown_command`, `invalid_argument`, `refused`, `busy`, `not_connected`, `not_identified`, `timeout`, `not_confirmed`. The start-up read reports as `cmd: "startup"` with a null `id`.

## State

`connected`, `simulated`, `device`, `baud`, `error`, `device_info` (the radio's `secret_key` is not published, only `secret_key_present`; the hardware `serial` is), `channel_map`, `trim_centre`, `status`, `calibration`, and `counters` (frames, CRC errors by response id, skipped bytes, parse errors, responses seen by id).

## Channel stream

With `--channels` the cog also reads the radio's raw channels (command `02`, a read) 50 times a second (`--channels-hz`, 1 to 50) and publishes each as `input.gamepad.frame`, the same shape `gamepad-in` publishes, so a Windows pipe `cog-t8l-link --channels | cog-gamepad-map | ...` works without Windows Gaming Input (which only delivers to a focused window):

```
{"schema":"gamepad.frame.v1","provenance":"live","health":"ok","seq":812,"t_ns":16240000000,
 "device":{"id":"t8l","name":"RadioMaster T8L","uuid":"t8l"},
 "axes":[0.0,-0.51,1.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0],"axis_codes":[0,1,2,3,4,5,6,7,8,9],
 "buttons":[],"button_codes":[],"hats":[]}
```

`axes` always has 10 entries (channels 0 to 9) and `axis_codes` is fixed, so an axis never changes position. Each value is `(raw - 1500) / 512`, clamped to -1..1, from the vendor page's 988 / 1500 / 2012. A missing or implausible channel is `null`. If no reading arrives for 500 ms you get a frame with `health: "no_device"` (or `"no_source"` when the port is down), null values and a `hint`, every 500 ms. Frames pause while a command or a calibration sweep runs. Channel values are as the radio sends them; whether they are before or after mixing is not established.

## Not established

The radio's USB identity, whether the direction word is big- or little-endian on the channel-config write, the meaning of the calibration tail, what the factory reset clears, what slide-mid and the trim-reset flags do, whether repeated writes are needed, and which checksum the status reply uses. These come from the protocol spec in the repository (`docs/hardware/t8l-protocol.md`).
