# API

> Topics, command lines and what is not established.

## Topics

| Topic | Schema | Direction |
|---|---|---|
| `radio.t8l.state` | `t8l.state.v1` | published on change and every 5 s |
| `radio.t8l.event` | `t8l.event.v1` | published, one per command |
| `radio.t8l.cmd` | `t8l.cmd.v1` | subscribed |

On stdout each body is wrapped as `{"topic","schema","source","t_ms","body"}`. On stdin a command is either that envelope or just the body.

## Commands

Every command has an `id` (a non-empty string or an integer) that the event echoes.

```
{"id":"a","cmd":"version"}
{"id":"b","cmd":"read_settings"}
{"id":"c","cmd":"write_settings","settings":{"volume":10,"stick_mode":2}}
{"id":"d","cmd":"trim_reset"}
{"id":"e","cmd":"bind","param_num":9}
{"id":"f","cmd":"calibrate","step":"centre"}
```

`write_settings` accepts: `volume` 0..25, `stick_mode` 1..4, `key_modes` (five values, each 1, 2, 3, 4 or 6, for SA to SE), `rx_loss_warning`, `low_power_warning`, `power_on_time` 0..255 (0.1 s), `rx_voltage_delay_s` 0..255, `rx_voltage_offset` -128..127, `dynamic_power_key` 0..6. Any other key is refused.

`bind` needs `param_num`, the ELRS parameter number of the Bind command. The cog does not decode the parameter list, so you supply it.

## Events

```
{"id":"c","cmd":"write_settings","status":"ok","detail":{...},"simulated":false}
{"id":"c","cmd":"write_settings","status":"error","reason":"not_confirmed","detail":"volume: wrote 12, radio reports 10","simulated":false}
```

Reasons: `bad_command`, `missing_id`, `wrong_topic`, `unknown_command`, `invalid_argument`, `refused`, `busy`, `not_connected`, `timeout`, `not_confirmed`. The start-up read reports as `cmd: "startup"` with a null `id`.

## State

`connected`, `simulated`, `device`, `baud`, `error`, `device_info`, `channel_map`, `trim_centre`, `status`, `calibration`, and `counters` (frames, CRC errors by response id, skipped bytes, parse errors, responses seen by id).

## Not established

The radio's USB identity, whether the direction word is big- or little-endian on the channel-config write, the meaning of the calibration tail, what the factory reset clears, what slide-mid and the trim-reset flags do, whether repeated writes are needed, and which checksum the status reply uses. These come from the protocol spec in the repository (`docs/hardware/t8l-protocol.md`).
