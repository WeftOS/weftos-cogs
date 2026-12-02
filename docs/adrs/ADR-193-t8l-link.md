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

**1. Library and binary.** `cog_t8l_link` (`rlib` and `cdylib`) holds everything except the port: the codec, a sans-IO session, the JSON-lines handling, the simulator and a `Transport` trait. It never opens a port, reads a clock or starts a thread, and it builds for `wasm32-unknown-unknown` (profile `release-wasm`). The `cog-t8l-link` binary supplies `serialport`, stdin and stdout, the cogbus and the clock. On wasm the host implements `Transport`: Web Serial in a browser, the native app's USB serial elsewhere. `serialport` is a dependency only where the target is not wasm32.

**2. Codec (pure).** CRC-8/DVB-S2 (`0xD5`, check value `0xBC` for `123456789`). Host frames: shape A (`A5 55 CMD ARGS 0D 0A`), shape B (`0x0C`, with LEN and CRC over LEN plus payload) and the `A5 33` Lua-parameter frame that bind uses. Device frames (`CMD LEN DATA CRC`, CRC over DATA) come out of a streaming decoder that follows the vendor page: scan for a known response id, read LEN, wait for LEN+2 bytes, check the CRC, and on a mismatch skip one byte and keep scanning. Input is taken in chunks of at most 256 bytes and a frame is at most 257, so the buffer stays under 512 bytes. All 14 spec vectors are unit tests, with round trips, truncation, bad CRC and garbage between frames.

Known limit of that decoder: a stray response-id byte followed by a large LEN holds the decoder for up to 257 bytes, until the CRC check rules it out. The real frames inside are recovered, but late. A payload containing `FF FF` after a corrupt frame does exactly this. The vendor page behaves the same way.

**3. Typed and raw.** Typed commands are the ones the spec establishes: the reads (`01`, `02`, `04`, `0D`, `1B`, `1D`, `1F`, `22 04`, `2D`, `26`), the writes `0A` (calibration), `0C` (channel config), `0F` (trims), `1A` (centres), `2C` (rate/expo), `10`, `19`, `21`, `25`, `27`, `37`, `38`, `3A`, `3B`, and the Lua parameter write. Typed responses are `FF`, `11`, `44`, `12`, `34`, `33`, `22`/`EE`, `89`, `67`, `45`. The responses `55`, `9A`, `AB` and `23` are decoded as frames and handed through as raw bytes. `Command::Raw` encodes any other `A5 55` frame, but the JSON interface never reaches it. The commands the spec marks not established (`0E` factory reset, `24` slide-mid, `30` trim-reset flags, `31`, `33` flight mode, `36` voltage-warning value, the firmware family `A5 66`) are not typed and not exposed. Firmware flashing is not implemented.

**4. Writes only on command.** The session sends nothing on construction. `start` queues the read-only startup (`1D`, `0D`, `1F`); after that the only traffic is the status read (`01`) every second and the commands the host passes in. The default run therefore reads the version and settings and writes nothing. The console allows only `--help` and `--once` runs.

**5. What each command does.**

| Command | Wire | Check |
|---|---|---|
| `version` | `1D` | reply `FF` |
| `read_settings` | `1D`, `0D`, `1F` | replies `FF`, `44`, `12`; 3 tries each (2000 ms for `1D`, 500 ms for the others) |
| `write_settings` | one frame per field, 120 ms settle, `1D` (and `0D` for stick mode) | the radio's value must equal the written one; up to 3 tries, then `not_confirmed` |
| `trim_reset` | `0F` with four zero trims (spec vector V10) | `1F` read-back |
| `bind` | `A5 33 11 <param> 01`, 2000 ms, `A5 33 11 <param> 06` | none: unacknowledged |
| `calibrate` | `centre`: `22 04`; `sweep`: `04` polled every 20 ms while tracking; `done`: `0A` three times, 500 ms apart; `reset`: local | `done` is refused unless every stick moved more than 400 counts either side of its centre |

`bind` needs `param_num` from the caller. The page finds it by decoding the ELRS Lua parameter list (CRSF), which the spec does not decode, so the cog does not guess it. The page's step 1 for bind (`A5 11 00`, refresh the parameter list) is inferred in the spec and is not sent.

`trim_reset` zeroes all four trims. The spec establishes `0F` as the way the page clears a trim and does not establish the `30` flag command, so `30` is not used.

**6. Contracts.** `radio.t8l.state` (`t8l.state.v1`), `radio.t8l.event` (`t8l.event.v1`) and `radio.t8l.cmd` (`t8l.cmd.v1`) as in the plan. Every command carries an `id` (non-empty string up to 128 bytes, or an integer) that the event echoes. A line with no usable id is refused with `missing_id` and an event whose id is null. Refusals are events with a stable `reason`: `bad_command`, `missing_id`, `wrong_topic`, `unknown_command`, `invalid_argument`, `refused`, `busy`, `not_connected`, `timeout`, `not_confirmed`. Unknown fields are refused, not ignored. The cogbus topics are `<topic>/<name>` for the outputs (default name `t8l0`) and `radio.t8l.cmd/*` for the input; the plan does not say which source id the scope publishes commands under, so the cog accepts any.

**7. Transport.** JSON lines on stdin and stdout on every platform. On unix the cog also joins the cogbus (`src/bus.rs` is the file `asr` carries, unchanged), with a background thread that reconnects. Windows uses pipes only, and `--bus` is refused there. A closed stdin does not stop the cog. The 64 KiB-class limits: a command line is capped at 16 KiB and the reader never buffers more than that.

**8. The port.** `--device` is required unless `--simulate`. On unix it must be under `/dev/`, with no `..` and only printable ASCII; on Windows it must be `COM1` to `COM999` (optionally `\\.\COM12`). It goes to `serialport` and never to a shell. Settings are 8N1, no flow control, which the page does not set and Web Serial defaults to. `--baud` accepts only 460800 and 420000. With no `--baud` Windows tries 420000 and falls back to 460800 when the open fails, as the page does; elsewhere 460800. The port is held exclusively. Each frame is one write followed by a drain, with at least 20 ms between frames (the cog's own choice; the page gives 120 ms only before the firmware-enter command).

**9. Fail honest.** A missing port publishes `connected: false` with the reason and retries every 2 s; commands get `not_connected`. A silent radio gives a `timeout` event, not an empty reading. The state carries counters (frames, CRC errors by response id, skipped bytes, responses by id) so "frames arrive but fail" is visible. The status reply `11` is checked with the table CRC like every other reply; the page does not check it and uses a different routine, so if the firmware uses another checksum the status stays empty and `crc_errors_by_cmd` shows it.

**10. Simulation.** `--simulate` runs a fake T8L behind the same `Transport` trait. It answers `1D`, `0D` and `1F` with the spec's vectors V14, V4 and V5, applies the writes the cog can send so a write and read-back round trip, and builds the status, centre-ADC and live-ADC replies itself (no spec vector exists for them). All of it is decoded by the real decoder and every output says `simulated: true`.

## Spec correction

The V14 block in the spec was one `00` byte short of its own LEN (174 bytes against LEN+2 = 175, and its CRC only matches with the byte restored). The byte is restored in the ELRS-name padding and the spec block corrected, in the same change.

## Not done

- No HTTP export, which the plan mentions for other cogs. The scope reads the bus or the pipe.
- No `--replay`. There are no captures to replay.
- No catalog entry; the cog is not registered in `cog-market`.
- Nothing has run against a real T8L. The first hardware run is the test of every "not established" item in the spec.

## Consequences

The library is reusable on phones and in a browser; the only platform code is a small `Transport`. The scope sees one stable event shape for every outcome. The cost is that several spec items stay unusable until hardware shows them: channel map writes (direction endianness), slide-mid and the trim-reset flags.
