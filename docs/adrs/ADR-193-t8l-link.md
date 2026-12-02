# ADR-193: t8l-link, the RadioMaster T8L serial link

**Status:** Proposed
**Date:** 2026-12-02
**Cog:** `t8l-link` 0.1.0
**Board card:** `f2e6fc8c` (T8L radio manager, built as cogs; plan in `docs/plans/t8l-radio-cogs.md`)

## Context

The owner wants to configure a RadioMaster T8L without the vendor's browser page, and to use the T8L as a game controller. The plan splits that into single-purpose cogs chained over mesh topics. `t8l-link` has one job: talk to the radio over its USB VCP serial port.

The protocol spec is `docs/hardware/t8l-protocol.md`. It was reverse-engineered from the vendor's public web configurator, not from firmware, captures or a datasheet. Nothing in it has been tried on hardware. This ADR records how the cog is built on that spec and where it stops.

Android and iOS are in scope for the card and run the cog as WASM, so the cog is a library plus a thin native binary.

## Decision

**1. Library and binary.** `cog_t8l_link` (an `rlib`; the wasm module is built from it with `cargo rustc --lib --crate-type cdylib`) holds everything except the port: the codec, a sans-IO session, the JSON-lines handling, the simulator and a `Transport` trait. It never opens a port, reads a clock or starts a thread, and it builds for `wasm32-unknown-unknown` (profile `release-wasm`). The `cog-t8l-link` binary supplies `serialport`, stdin and stdout, the cogbus and the clock. On wasm the host implements `Transport`: Web Serial in a browser, the native app's USB serial elsewhere. `serialport` and `cog-sensor-sources` (the binary's `--help` handling, which carries TCP and UDP code) are dependencies only where the target is not wasm32, so neither is in the wasm graph; Cargo cannot mark a dependency bin-only, so the library simply does not use `cog-sensor-sources`.

**2. Codec (pure).** CRC-8/DVB-S2 (`0xD5`, check value `0xBC` for `123456789`). Host frames: shape A (`A5 55 CMD ARGS 0D 0A`) and shape B (`0x0C`, with LEN and CRC over LEN plus payload). The `A5 33` Lua-parameter frame is not encoded at all (see decision 5, bind). Device frames (`CMD LEN DATA CRC`, CRC over DATA) come out of a streaming decoder that follows the vendor page: scan for a known response id, read LEN, wait for LEN+2 bytes, check the CRC, and on a mismatch skip one byte and keep scanning. `LEN` is capped per response id: the spec's minimum `LEN` for the id plus 16 (`max_len`), so a candidate with a larger `LEN` is a stray byte and is skipped at once. Input is taken in chunks of at most 256 bytes and a frame is at most 191 (the `FF` cap), so the buffer stays under 512 bytes. All 14 spec vectors are unit tests, with round trips, truncation, bad CRC and garbage between frames.

Why the cap: without it a stray response-id byte followed by a large LEN held the decoder for up to 257 bytes (about 18 s at the 1 Hz status rate) before the CRC check ruled it out, and the vendor page behaves that way. With it a stray byte holds at most one frame's worth of the id it imitates (at most 84 bytes for every id but `FF`, 191 for `FF`). The spec gives minimum lengths, not true ones (`FF` is "at least 175 bytes, true length not stated"), so the 16-byte slack is a guess; a radio whose frames run longer than the minimum plus 16 would not decode, and the counters would show `skipped_bytes` rising. Test vector V3 (`44 FF ...`, 254 data bytes) is still a legal encoding but is no longer accepted as a channel map.

**3. Typed and raw.** Typed commands are the ones the spec establishes: the reads (`01`, `02`, `04`, `0D`, `1B`, `1D`, `1F`, `22 04`, `2D`, `26`), the writes `0A` (calibration), `0C` (channel config), `0F` (trims), `1A` (centres), `2C` (rate/expo), `10`, `19`, `21`, `25`, `27`, `37`, `38`, `3A`, `3B`. Typed responses are `FF`, `11`, `44`, `12`, `34`, `33`, `22`/`EE`, `89`, `67`, `45`. The responses `55`, `9A`, `AB` and `23` are decoded as frames and handed through as raw bytes. `Command::Raw` encodes any other `A5 55` frame. The whole `Command` type is crate-private, so neither `Raw` nor the unchecked write variants can be built outside the crate; the JSON interface reaches only the validated commands below. The commands the spec marks not established (`0E` factory reset, `24` slide-mid, `30` trim-reset flags, `31`, `33` flight mode, `36` voltage-warning value, the firmware family `A5 66`) are not typed and not exposed. Firmware flashing is not implemented.

**4. Writes only on command.** The session sends nothing on construction. `start` queues the read-only startup (`1D`, `0D`, `1F`); after that the only traffic is the status read (`01`) every second, the raw-channel read (`02`) when `--channels` is on, and the commands the host passes in. The default run therefore reads the version and settings and writes nothing.

**Writes need an identified radio.** `write_settings`, `trim_reset` and `calibrate done` are refused with `not_identified`, and nothing is sent, until the session's snapshot holds a device info whose `device_name` contains `T8L` (case-insensitive). The check runs when the command starts, so a write queued behind the startup read waits for it. A reply that fails to parse clears its snapshot field (a corrupt `FF` removes the device info), so a failed or garbled read leaves writes refused until `version` or `read_settings` succeeds, and a write cannot verify against stale data. The console allows only `--help` and `--once` runs.

**5. What each command does.**

| Command | Wire | Check |
|---|---|---|
| `version` | `1D` | reply `FF` |
| `read_settings` | `1D`, `0D`, `1F` | replies `FF`, `44`, `12`; 3 tries each (2000 ms for `1D`, 500 ms for the others) |
| `write_settings` | one frame per field, 120 ms settle, `1D` (and `0D` for stick mode) | the radio's value must equal the written one; if it does not, the whole write (frames, settle, read-back) is sent again, up to 2 more times, so a setting can be written 3 times before `not_confirmed` |
| `trim_reset` | `0F` with four zero trims (spec vector V10) | `1F` read-back; the same re-send rule, up to 3 writes |
| `bind` | nothing: refused (`refused`) | none |
| `calibrate` | `centre`: `22 04`; `sweep`: `04` polled every 20 ms while tracking; `done`: `0A` three times, 500 ms apart; `reset`: local | `done` is refused unless every stick moved more than 400 counts either side of its centre |

**Bind is refused.** The page binds by decoding the ELRS Lua parameter list (CRSF), taking the entry whose name matches `/bind/i` and writing `A5 33 11 <paramNum> 01`, then `06` two seconds later (spec, "Bind"). The parameter number belongs to the radio: values 4 and 5 on the wrong parameter open the Enable-WiFi dialog. An earlier version took `param_num` from the caller and wrote it, which let any bus peer write any ELRS parameter. The spec does not describe the parameter list's format ("The CRSF parameter list format is not decoded"), and there is no vector or capture, so the cog cannot read the list or pick Bind by name. So `bind` takes no argument (`param_num` is refused as an unexpected field), writes no `A5 33` frame, and answers `refused` with the reason. It will be built when a capture of the parameter list exists; the rule then is: read the list first, take the parameter whose name is Bind, and refuse if there is none or more than one.

`trim_reset` zeroes all four trims. The spec establishes `0F` as the way the page clears a trim and does not establish the `30` flag command, so `30` is not used.

**6. Contracts.** `radio.t8l.state` (`t8l.state.v1`), `radio.t8l.event` (`t8l.event.v1`) and `radio.t8l.cmd` (`t8l.cmd.v1`) as in the plan. Every command carries an `id` (non-empty string up to 128 bytes, or an integer) that the event echoes. A line with no usable id is refused with `missing_id` and an event whose id is null. Refusals are events with a stable `reason`: `bad_command`, `missing_id`, `wrong_topic`, `unknown_command`, `invalid_argument`, `refused`, `busy`, `not_connected`, `not_identified`, `timeout`, `not_confirmed`. Unknown fields are refused, not ignored. The cogbus topics are `<topic>/<name>` for the outputs (default name `t8l0`). The input is `radio.t8l.cmd/<source>` for the one source named by `--cmd-source`; there is no wildcard, a delivered message from any other source is dropped, and with no `--cmd-source` the cog takes no commands from the bus (stdin still works). The plan does not say which source id the scope publishes commands under, so there is no default: whoever deploys the cog names it. Bus commands are a write path to a physical radio, which is why any publisher on `radio.t8l.cmd/*` is not enough.

**7. Transport.** JSON lines on stdin and stdout on every platform. On unix the cog also joins the cogbus (`src/bus.rs` is the file `asr` carries, unchanged), with a background thread that reconnects. Windows uses pipes only, and `--bus` is refused there. A closed stdin does not stop the cog. The 64 KiB-class limits: a command line is capped at 16 KiB and the reader never buffers more than that.

**8. The port.** `--device` is required unless `--simulate`. On unix it must be `/dev/tty*`, `/dev/cu.*` or `/dev/serial/by-id/*` (one path component after the prefix, not just `/dev/tty`), with no `..` and only printable ASCII, so a disk, memory or pty device is refused; on Windows it must be `COM1` to `COM999` (optionally `\\.\COM12`). It goes to `serialport` and never to a shell. Settings are 8N1, no flow control, which the page does not set and Web Serial defaults to. `--baud` accepts only 460800 and 420000. With no `--baud` Windows tries 420000 and falls back to 460800 when the open fails, as the page does; elsewhere 460800. The port is held exclusively. Each frame is one write followed by a drain, with at least 20 ms between frames (the cog's own choice; the page gives 120 ms only before the firmware-enter command).

**9. Fail honest.** A missing port publishes `connected: false` with the reason and retries every 2 s; commands get `not_connected`. A silent radio gives a `timeout` event, not an empty reading. The state carries counters (frames, CRC errors by response id, skipped bytes, responses by id) so "frames arrive but fail" is visible. The status reply `11` is checked with the table CRC like every other reply; the page does not check it and uses a different routine, so if the firmware uses another checksum the status stays empty and `crc_errors_by_cmd` shows it.

**10. Simulation.** `--simulate` runs a fake T8L behind the same `Transport` trait. It answers `1D`, `0D` and `1F` with the spec's vectors V14, V4 and V5, applies the writes the cog can send so a write and read-back round trip, and builds the status, centre-ADC, live-ADC and raw-channel replies itself (no spec vector exists for them). All of it is decoded by the real decoder and every output says `simulated: true`.

**11. Channel stream (`--channels`, off by default).** Windows Gaming Input delivers events only to a focused window, so a headless `gamepad-in` cannot see the T8L while a sim has focus. The radio reports its live channels over the same serial port (command `02`, response `22`, polled by the vendor page every 20 ms), so `t8l-link` can feed the gamepad chain itself. With `--channels` the idle session reads `02` at `--channels-hz` (default 50, range 1 to 50; the 20 ms frame spacing is the ceiling) and publishes each reply as `input.gamepad.frame` (`gamepad.frame.v1`, source `<name>`), the shape `gamepad-in` publishes:

- `device` is `{"id":"t8l","name":"RadioMaster T8L","uuid":"t8l"}`. The id is a string (`gamepad-in` numbers its devices); the cog cannot read a USB uuid, so it repeats the id rather than invent one.
- `axes` is always 10 entries, channels 0 to 9, with `axis_codes` `[0..9]`, so an axis keeps its position. Each is `(raw - 1500) / 512`, clamped to -1..1, from the page's 988 / 1500 / 2012 min, mid and max (spec, response `22`). A channel the reply did not carry, or a raw value more than 100 outside 988..2012, is `null`, never full deflection.
- `buttons`, `button_codes` and `hats` are empty: the radio reports channels.
- `provenance` is `live` or `simulated`; `health` is `ok` for a live reading. When no reading has arrived for 500 ms the cog publishes a frame with null `axes`, `health` `no_device` (radio connected but silent, a command running, or a calibration sweep using the poll slot) or `no_source` (serial link down), and a `hint`, repeated every 500 ms. `seq` and `t_ns` (monotonic since the cog started) only go forward.
- The poll is a read and never writes. It yields to commands and to the calibration sweep, so frames pause while a command or a sweep runs; the consumer's own stall timeout is what neutralises output then.
- What the six header bytes of `22` mean, and whether the channel values are pre- or post-mixing, are not established (spec, "Not established"); the cog publishes channels 0 to 9 of `22` as received.

**12. What the bus carries.** The state's `device_info` omits the `secret_key` byte and says only `secret_key_present: true|false`: the cog has no use for it and every bus subscriber reads the state. The `serial` is kept: it is the hardware serial printed on the product and shown by the vendor page, an identifier and not a credential, and a support or inventory view needs it. It does identify one unit to every subscriber of the topic; a deployment that does not want that can leave the bus off and use stdin. This is a judgement, not something the spec settles.

**13. `--once` exit code.** `--once` exits 0 only when the startup read succeeded. A radio that never answered, a missing port or a lost link exits 1 (argument errors exit 2). The state is still printed.

## Spec correction

The V14 block in the spec was one `00` byte short of its own LEN (174 bytes against LEN+2 = 175, and its CRC only matches with the byte restored). The byte is restored in the ELRS-name padding and the spec block corrected, in the same change.

## Not done

- No HTTP export, which the plan mentions for other cogs. The scope reads the bus or the pipe.
- No `--replay`. There are no captures to replay.
- No bind (decision 5): it needs the ELRS parameter list decoded.
- No catalog entry; the cog is not registered in `cog-market`.
- Nothing has run against a real T8L. The first hardware run is the test of every "not established" item in the spec.

## Consequences

The library is reusable on phones and in a browser; the only platform code is a small `Transport`. The scope sees one stable event shape for every outcome. The cost is that several spec items stay unusable until hardware shows them: channel map writes (direction endianness), slide-mid and the trim-reset flags.
