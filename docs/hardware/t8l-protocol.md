# RadioMaster T8L — USB VCP serial protocol

Spec for a Rust codec. Reverse-engineered from the vendor's public web configurator, not from firmware, captures or a datasheet. Nothing here was tested against hardware.

## Source and provenance

| Item | Value |
|---|---|
| Page | `https://radiomaster-rc.github.io/RM-Web-Page/Connection.html` |
| Fetched | 2026-12-02 |
| Page version string | `Version 2.0.6` (footer of the page) |
| Scripts loaded | One inline `<script>` (13,363 lines, starts at line 1551 of the HTML). The page loads no external JS file. |
| Also fetched | `bin/files.json` (firmware catalog, read by the page's "load local bin" button). Firmware `.bin` files were not downloaded. |

Evidence labels used below:

- **JS** = read directly from the inline script. Cited as `function`, with line numbers relative to the extracted script (HTML line minus 1550).
- **Inferred** = reasoned from JS behaviour, not stated by it.
- **Not established** = see the last section.

The page is a generic RadioMaster tool for several devices (MT8, MT6, T8L, sensors, ELRS modules). Only the T8L paths are documented. T8L is identified by `devName == "RadioMaster T8L"` in the device-info packet (JS `getDeviceUIMode`, line 10066).

## Serial settings

| Setting | Value | Evidence |
|---|---|---|
| Baud rate | 460800 | JS `connectToSerialPort` (line 801) |
| Windows | tries 420000 first, falls back to 460800 | JS `connectToSerialPort` |
| macOS and other | 460800 only ("420000 not supported") | JS `connectToSerialPort` |
| Data bits, parity, stop bits | not set by the page. Web Serial defaults are 8N1. | Inferred (JS passes only `{ baudRate }`) |
| Flow control | none; not set by the page. Web Serial default is `"none"`. | Inferred |
| Port filter | none. `requestPort()` has no VID/PID filter; the page stores the last VID/PID in `localStorage` for auto-reconnect. | JS `connectBtn.onclick` (line 966) |
| Baud switch | close the port, reopen at the new rate | JS `switchBaudRate` (line 1062) |

Write behaviour that matters for a codec:

- Each frame is written with a single `writer.write(Uint8Array)`. Frames are never split.
- A comment in `fwEnterUpdateBtn.onclick` (around line 4180) says the firmware matches a command against "the whole packet" and that two frames merged into one USB packet fail. Send one frame per write and let the write queue drain before the next (the page waits 120 ms before a critical command). This is the page author's statement, JS comment.
- Writes are not acknowledged. The page repeats a write 2 to 4 times instead (see Timing). Whether the firmware de-duplicates is not established.

## Frame layout

Three frame shapes exist. All multi-byte integers are little-endian unless stated.

### A. Host to device, fixed-length command (most commands)

```
off  size  field
0    1     0xA5   sync 1
1    1     0x55   sync 2
2    1     CMD    command id
3    n     ARGS   command-specific, fixed length per CMD, may be 0
3+n  1     0x0D   CR
4+n  1     0x0A   LF
```

No length byte and no checksum. The terminator is always `0D 0A`. Argument bytes can legally equal `0x0D` or `0x0A`, so a receiver must frame by the per-command length, not by scanning for `0D 0A` (inferred; JS never frames host frames).

### B. Host to device, length-prefixed command with CRC (only `0x0C`)

```
off  size  field
0    1     0xA5
1    1     0x55
2    1     0x0C   CMD
3    1     LEN    = 52 (payload 51 bytes + 1 CRC byte)
4    51    PAYLOAD
55   1     CRC    crc8 over bytes 3..54 (LEN byte plus the 51 payload bytes, 52 bytes)
56   1     0x0D
57   1     0x0A
```

Total 58 bytes. JS `buildChannelConfigPacket` (line 8748) and `confirmBtn.onclick` (line 8392) both build it this way. The CRC call is `crc8tab_js(tmpData.slice(3, 55), 52)`, so the LEN byte is inside the CRC. This differs from device-to-host frames, where the length byte is outside the CRC.

### C. Device to host response

```
off  size  field
0    1     CMD    response id (no 0xA5 0x55 header)
1    1     LEN    = DATA length + 1 (counts the CRC byte, not CMD or LEN)
2    L-1   DATA
1+L  1     CRC    crc8 over DATA only (bytes 2 .. L, i.e. L-1 bytes)
```

Total length `LEN + 2`. There is no `0D 0A` trailer on these responses. Evidence: JS `tryParseChannelMapPacket` (8854), `tryParseTrimAndMidPacket` (8959), `tryParseOrigChannelPacket` (9262): `crc = buf[len+1]`, `calcCrc = crc8tab_js(buf.slice(2, 2+len-1), len-1)`.

Receive framing as the page does it (JS, `Array.prototype.push` override, line ~9380): the page appends every received byte to one buffer, scans each position for a known response id, reads `LEN`, waits until `LEN + 2` bytes are present, checks the CRC, and splices the packet out. A packet that fails its CRC is skipped and scanning moves on. Generic `tryParseDevAttrBuffer` (line 1349, unused: its call is commented out) rejects `LEN < 1` and `LEN + 2 > 4000` and flushes the buffer on a CRC error.

One exception in the host-to-device direction: the single byte `0x34` (no `A5 55`, no terminator) exits the bootloader. See Firmware.

One exception in the device-to-host direction: the LED-mode echo `A5 55 35 <mode> 0D 0A` comes back in shape A (JS `tryParseLedModePacketAt`, line 5240). It is only parsed for MT8 per its log text, so a T8L is not expected to send it (inferred).

## Checksum

The only checksum on the T8L command path is CRC-8 with table lookup (JS `crc8tab_js`, line 4868).

| Parameter | Value |
|---|---|
| Name | CRC-8/DVB-S2 (same as CRSF CRC-8) |
| Polynomial | `0xD5` (normal form) |
| Init | `0x00` |
| Reflect in / out | no / no |
| XorOut | `0x00` |
| Algorithm | `crc = table[crc ^ byte]` per byte, table of 256 entries |
| Table check | table[1] = `0xD5`; `crc8("123456789") = 0xBC` (computed with the extracted function, matches the published DVB-S2 check value) |
| Coverage, device to host | `DATA` only (not CMD, not LEN) |
| Coverage, `0x0C` host to device | `LEN` byte plus the 51 payload bytes |
| Coverage, shape A frames | none; no checksum |
| Empty input | `0x00`, so an empty-payload response is `CMD 01 00` |

A second function, `crc8(arr)` (line 13232), uses polynomial `0x07`. It is called only in `parseDeviceStats` with the comparison commented out (line 13170, `//if (buf[len+1] !== tmp) return 0;`). It does not agree with the table CRC. Treat the `0x11` packet CRC as not verified by the page (see Not established).

YMODEM uses its own CRC-16/XMODEM (poly `0x1021`, init 0), JS `crc16` (line 4653), only inside the firmware transfer.

## Command table, host to device

Direction is host to device. "Resp" is the response id the page waits for. Evidence is JS unless marked. The pairings `01`/`11`, `02`/`22`, `04`/`33`, `1B`/`EE` and `22 04`/`34` are inferred from the flows (the page never states them); `0D`/`44`, `1F`/`12`, `2D`/`89` and `32`/`AB` are named in JS comments or log text.

| ID | Frame | Name | Args | Resp | Notes / source |
|---|---|---|---|---|---|
| `01` | A | status poll | none | `11` | sent every 1000 ms on pages other than net/fw/calib (`startGlobalStatusTimer`, 13152) |
| `02` | A | read raw channels | none | `22` | polled every 20 ms on config and calib pages (`startTimers`, 12007) |
| `04` | A | read ADC (calibration) | none | `33` | polled every 20 ms while sweeping sticks (line 3599) |
| `0A` | A | write calibration | 28 bytes, see below | none seen | `A5 55 0A` + 28 + `0D 0A` = 33 bytes. Sent 3 times, 500 ms apart |
| `0C` | B | write channel config | 51 bytes, see below | none seen (page re-queries `0D`) | map, direction, travel, stick mode |
| `0D` | A | read channel map | `00 00` | `44` | `A5 55 0D 00 00 0D 0A`; retried every 500 ms until `44` arrives |
| `0E` | A | factory reset | none | none | behind a confirm dialog (`factoryResetBtn`, 10252). Effect beyond the label: Not established |
| `0F` | A | write trims | 4 x int16 LE | none seen | page uses it only to zero one trim; sends the other three from its cache |
| `10` | A | set stick mode | 1 byte, 1..4 (M1..M4) | none seen | `mode-select.onchange` (7120) |
| `19` | A | set volume | 1 byte, 0..25 | none | sent 4 times (0, 100, 200, 300 ms) |
| `1A` | A | write centre (sub-trim) | 4 x int16 LE | none seen | value = round(percent * 512 / 100), percent -100..100 (`sendCenterCommand`, 12418) |
| `1B` | A | read output channels | none | `EE` | alternative to `02` when the UI data source is "output" |
| `1D` | A | read device info | none | `FF` | `A5 55 1D 0D 0A`; the first thing sent after connect |
| `1F` | A | read trim and centre | none | `12` | sent after `44` arrives |
| `21` | A | set button modes | SA SB SC SD SE `07` (6 bytes) | none | keyModel; sent 3 times at 500 ms. The trailing `07` is hard-coded in JS |
| `22` | A | read centre ADC | `04` | `34` | request for the 4 stick centre values. Same id as the `22` response; different direction |
| `24` | A | slide-mid / pot-centre | flag, value lo, value hi | none | T8L form (3 args). Value 1000..8000. Meaning: Not established |
| `25` | A | RX-loss warning on/off | 1 byte 0/1 | none | checkbox `check_warning` |
| `26` | A | link scan | none | `67`, `45` (inferred) | `linkSacn` (13323). Sent when entering attr/net/calib pages |
| `27` | A | low-power warning on/off | 1 byte 0/1 | none | checkbox `check_lowpower` |
| `2A` | A | enter pass-through mode | none | none | button hidden by default (10217) |
| `2B` | A | exit pass-through mode | none | none | button hidden by default |
| `2C` | A | write rate/expo | `ch swSrc dirGear rateL rateR expoL expoR` (7 bytes) | none seen | ch is 1-based wire id; rate/expo are int8 -100..100 |
| `2D` | A | read rate/expo | `ch` (1-based) | `89` | `sendExpoQueryBurst` (5294): up to 4 tries, 300 ms apart |
| `2E` | A | read DR channel | `ch` | `9A` (inferred) | only in commented-out code (9894); the `9A` parser exists |
| `30` | A | trim-reset flags | `left right` (2 bytes, 0/1) | none | checkboxes "Left/Right trim reset function". Persistent flag or one-shot action: Not established |
| `31` | A | restore channel map | none | none | sent after the page rewrites CH5-10 to `[9,5,6,7,8,10]`, then it sends `0D` again (8497). Exact effect: inferred |
| `32` | A | read flight mode | none | `AB` | 4 tries, 300 ms apart (`sendFlightModeQuery`, 5464) |
| `33` | A | write flight mode | devSwitch + 2 bytes per channel | none | variable length (4 + 1 + 2N + 2 bytes in the builder, N channels). T8L use: Not established |
| `34` | A | set LED brightness | 1 byte 0..100 | none | MT8-only per UI; sent 4 times |
| `35` | A | set LED mode | 1 byte 1..16 | none | MT8-only per UI |
| `36` | A | RX voltage warning | flag, value u16, freq u16 (5 bytes) | none | value in 0.1 V, freq in Hz |
| `37` | A | power-on time | 1 byte | none | UI shows value/10 seconds |
| `38` | A | RX voltage warning delay | 1 byte, seconds | none | |
| `39` | A | THR/STE lock | `chan(1\|2) value` | none | MT8/MT6 only; not shown for T8L |
| `3A` | A | RX voltage offset | 1 byte int8 | none | UI value/10 V |
| `3B` | A | dynamic-power key | 1 byte 0..6 | none | 0 none, 1 THR CUT, 2..5 SW1..SW4, 6 CH5 |

Other host frames in the `A5 xx` family (note: `A5` followed by something other than `55`):

| Frame | Name | Notes |
|---|---|---|
| `A5 66 01 0D 0A` | enter firmware update (radio itself) | "remote" device type; sent 3 times, 150 ms apart, after a 120 ms wait |
| `A5 66 02 0D 0A` | enter firmware update (ELRS TX module) | "transmitter" device type |
| `A5 66 05 0D 0A` / `A5 66 06 0D 0A` | enable / disable WiFi | buttons hidden by default |
| `A5 11 00 0D 0A` | read ELRS TX Lua settings | net page |
| `A5 22 00 0D 0A` | read ELRS RX Lua settings | net page |
| `A5 12 id val 0D 0A` | set ELRS parameter (older helper `sendParameterSet`) | |
| `A5 33 mode param val 0D 0A` | ELRS Lua parameter write / command; `mode` = `11` (TX) or `22` (RX) | used for Bind |

The count of `A5 55` command ids above is 37. The `A5 66` and `A5 11/12/22/33` frames form a separate Lua/firmware family and are not decoded further here.

### Payload layouts, host to device

`0x0C` channel config (51 bytes at frame offset 4):

| Offset in payload | Size | Field |
|---|---|---|
| 0 | 16 | map: output slot i takes source channel `map[i]` (1-based); unused slots 0 |
| 16 | 2 | direction bitmask, **big-endian**: byte 16 = bits 15..8, byte 17 = bits 7..0; bit i = channel i reversed |
| 18 | 16 | left travel reduction, percent (UI shows `100 - v`) |
| 34 | 16 | right travel reduction, percent (UI shows `100 - v`) |
| 50 | 1 | stick mode 1..4 (clamped by the builder) |

The device-to-host `44` reply stores these in a different order and the direction word little-endian (see below). The page builds 0x0C exactly as shown (JS `buildChannelConfigPacket`). Whether the firmware really expects big-endian here, or the page has a latent bug that happens to work with its own round trip, is Not established.

`0x0A` calibration (28 bytes at frame offset 3), four sticks x 6 bytes then a 4-byte tail:

| Offset | Size | Field |
|---|---|---|
| `i*6` | 2 | stick i max ADC, u16 LE |
| `i*6+2` | 2 | stick i min ADC, u16 LE |
| `i*6+4` | 2 | stick i centre ADC, u16 LE (from the `34` reply) |
| 24 | 2 | pot max = 4096 (`00 10`) |
| 26 | 2 | written as `00 00` then overwritten with `00 08` (2048) by the page (frame bytes 29..30) |

The page comments say the fifth channel is a pot with "zero fixed at 2048". The final bytes show max 4096 and a value 2048 in the min slot, so the actual field order of the tail is uncertain. Copy the bytes as the page writes them (JS, calibration confirm handler, line 3616 onward).

`0x0F` trims: 4 x int16 LE, in the same order as the `12` reply.

`0x1A` centres: 4 x int16 LE; `v = round(percent * 512 / 100)`.

`0x2C` rate/expo (7 bytes): `ch` (1..4 = AIL, ELE, THR, RUD in UI order), `switchChannel` (0 = always on), `dirGear` (T8L, 1..3; the page defaults to 2 when the device sends anything else), `rateL`, `rateR`, `expoL`, `expoR` (each int8; the page writes left = right).

## Response table, device to host

| ID | Name | Min `LEN` | Layout of DATA (offsets within DATA, i.e. `buf[2+n]`) | Source |
|---|---|---|---|---|
| `FF` | device info | 173 | see below | `parseDeviceInfoPacket` (5723) |
| `11` | status | >= 13 (page requires frame >= 15 bytes) | `[0]` bound flag (1 = linked), `[1]` downlink RSSI (u8, shown as 0xFF - v), `[2]` uplink RSSI, `[3..4]` RX battery V (u16), `[5..6]` RX battery current (u16), `[7]` unused, `[8..9]` TX battery ADC (u16), `[10]` TX battery percent | `parseDeviceStats` (13163) |
| `22` | raw channels | frame >= 28 | `buf[2..7]` unknown; `buf[8 + 2i .. 9 + 2i]` = channel i raw, u16 LE, i = 0..9 (1000..2000 us style values, page uses 988/1500/2012 as min/mid/max) | `tryParseOrigChannelPacket` (9262) |
| `EE` | output channels | frame >= 28 | same layout as `22`, post-mixing | `tryParseOutputChannelPacket` (9125) |
| `44` | channel map | 53 | `[0..15]` map, `[16..31]` left, `[32..47]` right, `[48..49]` direction word **LE**, `[50]` channel count, `[51]` stick mode 1..4 | `tryParseChannelMapPacket` (8854) |
| `12` | trim and centre | >= 10 | `[0..7]` 4 x int16 LE centre (UI = v*100/512), `[8..15]` 4 x int16 LE trim (-130..130 in the UI) | `tryParseTrimAndMidPacket` (8959) |
| `55` | trim push | >= 9 | `[0..7]` 4 x int16 LE trim, `[8]` must be `01` or the page drops it | `tryParseTrimPacket` (12296). Which command triggers it: Not established |
| `33` | ADC live | 50 | `[0..9]` 5 x u16 LE ADC (4 sticks + pot), `[10]` calibrated flag, `[11..14]` per-stick reverse flags, `[15..18]` ADC map, `[19..48]` 5 x (max, min, mid) u16 LE | `tryParseAdcPacketCalib` (11534) |
| `34` | stick centres | >= 9 | `[0..7]` 4 x u16 LE centre ADC | `tryParseMidAdcPacketCalib` (11672) |
| `89` | rate/expo | 8 | `[0]` ch (1-based), `[1]` switch/enable, `[2]` dirGear, `[3]` rateL, `[4]` rateR, `[5]` expoL, `[6]` expoR (int8 each) | `tryParseDRPacket` (11772) |
| `9A` | DR channel values | >= 6 | `[0]` ch (1-based), `[1..2]` changed value u16 LE, `[3..4]` original value u16 LE | `tryParseDRChannelPacket` (11714) |
| `AB` | flight mode | 66 by offsets; the page only requires frame >= 37 | `[0]` devSwitch, `[1..32]` surface 0 (16 x 2 bytes), `[33..64]` surface 1. The page does not check the CRC (commented out). | `tryParseFlightModePacket` (5688); T8L relevance: Not established |
| `67` | link stats | 12 | `[0]` uplink RSSI ant1, `[1]` ant2, `[2]` uplink LQ, `[3]` uplink SNR (int8), `[4]` active antenna, `[5]` RF mode, `[6]` TX power, `[7]` downlink RSSI, `[8]` downlink LQ, `[9]` downlink SNR (int8), `[10]` connect flag (1 = connected) | `linkStats` (11898) |
| `45` | ELRS status | 2 | `[0]`: 0 = ELRS firmware present, 1 = missing ("restart device") | `tryNetError` (11957) |
| `23` | Lua progress | 3 | `[0]` percent, `[1]` source (1 TX, 2 RX, 3 error) | `tryParseNetProgress` (11521); net page only |

The generic frame-C shape and `0xFF` identification of the device-info packet are shown in the next section. On the net page the response framing differs (a separate buffer with a 2-byte big-endian length, an optional leading `56`, a CRC at `len - 3` that covers everything before it, then `0D 0A`; JS `readLoop`, lines 1427-1560). That Lua tunnel is not specified further.

Response count: 15 distinct response ids.

### `FF` device info, T8L layout

Offsets are into the whole received frame `buf` (`buf[0] = 0xFF`, `buf[1] = LEN`). CRC at `buf[LEN + 1]` covers `buf[2 .. LEN]`.

| Offset | Size | Field | Type |
|---|---|---|---|
| 2 | 1 | volume | u8 (0..25; UI shows x4) |
| 3 | 20 | serial number | NUL-padded ASCII |
| 23 | 20 | ELRS firmware | NUL-padded ASCII |
| 43 | 10 | device firmware version | NUL-padded ASCII |
| 53 | 50 | ELRS name | NUL-padded ASCII |
| 103 | 20 | company | NUL-padded ASCII |
| 123 | 20 | device name (`RadioMaster T8L`) | NUL-padded ASCII |
| 143 | 1 | send packet speed | u8 |
| 144 | 1 | return speed | u8 |
| 145 | 1 | calibration flag | u8 |
| 146 | 1 | connect protocol | u8 |
| 147 | 1 | channel count | u8 |
| 148 | 1 | secret key | u8 |
| 149 | 1 | power | u8 |
| 150 | 1 | remote control class | u8 |
| 151 | 1 | mixed control | u8 |
| 152 | 6 | key modes SA, SB, SC, SD, SE, +1 | u8 each: 1 two-state, 2 double-click, 3 single-click, 4 three-state, 6 trigger |
| 158 | 1 | slide-mid enable | u8 |
| 159 | 2 | slide-mid value | u16 LE, 1000..8000 |
| 161 | 1 | RX-loss warning | u8 0/1 |
| 162 | 1 | low-power warning | u8 0/1 |
| 163 | 1 | left trim reset flag | u8 0/1 |
| 164 | 1 | right trim reset flag | u8 0/1 |
| 165 | 1 | RX voltage warning enable | u8 0/1 |
| 166 | 2 | RX voltage threshold | u16 LE, 0.1 V |
| 168 | 2 | beep frequency | u16 LE, Hz |
| 170 | 1 | power-on time | u8, 0.1 s |
| 171 | 1 | RX voltage warning delay | u8, s |
| 172 | 1 | RX voltage offset | u8 (the page does not sign-convert it for T8L; it does for MT8) |
| 173 | 1 | dynamic-power key | u8 0..6 |

Offsets 143 onward are `offset + n` in the JS with `offset = 143` after the strings (T8L branch of `parseDeviceInfoPacket`, lines 5747-5832). The T8L branch gates the warning fields on `buf.length >= 170`. MT8/MT6 devices add a `offset = offset + 2` shift and extra fields that T8L does not use.

The 6-byte key-mode field: the T8L UI shows five (SA..SE); the sixth is read but unused. The write command `21` always sends `07` there.

## Sequences

All timings are from the JS. "Resp" means the page waits for the named response id.

### Connect and handshake

1. `requestPort()` (no filter) or reuse a previously granted port (matched by saved VID/PID); open at 460800 (Windows tries 420000 first).
2. `onSerialConnected` (8680): clear the buffer, clear device info, `autoSendDevAttr`.
3. Send `A5 55 1D 0D 0A`; wait 2000 ms for `FF`. If none arrived, retry. Maximum 3 attempts.
4. On the attribute page the page also sends `26` after 200 ms and three more `1D` after 200 ms (all four `setTimeout(…, 200)`, so effectively one burst).
5. While idle on pages other than net, fw and calib, send `01` every 1000 ms and parse `11`.
6. On `FF`, `devName` decides which UI to show. No explicit version negotiation exists.

### Read settings (device attributes and configuration)

- Attributes: send `1D`, parse `FF`. A "query device attributes" button re-sends `1D` and disables itself for 2000 ms.
- Config page: send `0D 00 00` every 500 ms until `44` arrives (max 3 tries on the `requestChannelMap` path with a 2000 ms timer, then a refresh button appears). On `44`, send `1F` (guarded so only one is in flight). On `12`, start polling `02` (or `1B`) every 20 ms.
- Rate/expo: send `2D ch`; up to 4 tries 300 ms apart until `89` arrives with a matching channel; replies for a different channel are discarded (JS `sendExpoQueryBurst`, `tryParseDRPacket`).

### Write settings

- Single-value settings (`19`, `21`, `24`, `25`, `27`, `30`, `34`..`3B`): one frame on change (slider `change`, not `input`), repeated as noted. No reply is parsed; the page updates its local copy optimistically. To confirm a write, re-read with `1D`.
- Channel config: send `0C` on "confirm" or when a map selector changes. The page then keeps its local copy. A later `0D` read shows what the device stored.
- Reset channel direction and travel: set direction 0, left and right 0, then send `0C`.
- Restore channel map for CH5..CH10: the page sets local map slots 4..9 to `[9,5,6,7,8,10]`, sends `31`, then `0D`.

### Bind

Bind is an ELRS parameter command, not an `A5 55` command (JS, parameter "COMMAND" button handler, line 6064 onward):

1. Refresh TX parameters with `A5 11 00 0D 0A` (inferred as the first step: the page needs the parameter whose name matches `/bind/i` and its `paramNum` from the decoded Lua list).
2. Send `A5 33 11 <paramNum> 01 0D 0A` (mode byte `11` for TX).
3. Wait 2000 ms, then send `A5 33 11 <paramNum> 06 0D 0A` and close the dialog.

Parameter value 1 starts the command and 6 ends the bind dialog; 4 and 5 are the stop values used by the generic and Enable-WiFi dialogs (page dialog code). The Lua parameter listing format (CRSF) is not decoded here.

### Trim reset

- Two checkboxes ("Left trim reset function", "Right trim reset function") send `30 left right`, hidden for MT8/MT6, shown for T8L. Whether these are persistent options or perform a reset: Not established.
- The per-axis clear buttons write zero. For trim: set the cached trim for that axis to 0, then send `0F` with all four cached trims (3 unchanged + 1 zero). For centre: set that centre to 0, then send `1A` with all four.
- Trim values are normally pushed by the radio (`55`) and shown only; the page never sends a non-zero trim.

### Calibration (T8L, JS `renderCalibPage` 2843, `calibBtn.onclick` 3589)

1. Enter the page: `26`, then `0D 00 00` every 500 ms until `44`, then poll `02` every 20 ms (`initCalibPage`, 9956).
2. "Start" (idle to centre): stop the poll timer. The user holds sticks at centre.
3. "Confirm centre": send `22 04` once (reply `34` with four centre ADC values), then switch the poll to `04` every 20 ms (reply `33`).
4. The page tracks per-stick max and min from `33`, accepting only ADC values with `100 < v < 4000`. It enables "done" when, for all four sticks, `max - centre > 400` and `centre - min > 400`.
5. "Done": send `0A` (33 bytes, built from the tracked max/min and the stored centres) three times, 500 ms apart; then resume polling `1B` or `02` every 20 ms.
6. "Reset": clears the tracked extremes (local only).

MT8/MT6 use a different car-style calibration page and an extra `33`/`22` handling. Not covered.

### Firmware and version

- Version: `FF` carries device firmware version (10-byte string) and ELRS firmware (20-byte string). There is no dedicated version command.
- Firmware list: the page reads `bin/files.json`, keyed by `devName` (`"RadioMaster T8L"`: type `ctl`, model `T8L`, five `.bin` names `T8L_V1_5` through `T8L_V1_9`). Files live under `bin/<type>/<model>/`. `files.json` also lists an `RM ERS Sensor` entry (type `sensor`) and a generic `Radio` entry (type `radio`).
- Update (type "remote"):
  1. Wait 120 ms, then send `A5 66 01 0D 0A` three times, 150 ms apart.
  2. The radio resets into a bootloader menu on the same port. The page sends the single byte `0x31` ("1", menu item "download internal flash") every 500 ms.
  3. The bootloader answers with `0x43` ("C") repeatedly. The page treats 3 consecutive `C` (or 3 within a 16-byte window) as ready. (The Windows 460800/420000 switching every 3000 ms during the wait applies only to the "sensor" device type, not to "remote".)
  4. YMODEM transfer (below). On success the radio reboots and the port disappears; the page expects the disconnect.
- Exit the bootloader without flashing: write the single byte `0x34`. For T8L, MT8 and MT6 the page repeats it every 100 ms until the port drops, with a 5000 ms timeout.

YMODEM, JS `ymodemSend` (4640), 128-byte header block and 1024-byte data blocks, CRC-16/XMODEM:

- Wait for `C`, up to 7 tries of 3000 ms.
- Block 0: `01 00 FF <name> 00 <size ASCII decimal> 00 ...` zero-padded to 128 bytes, CRC-16 big-endian.
- Data blocks: `02 <n> <255-n> <1024 bytes> <crc hi> <crc lo>`, padded with `0x1A`. `n` starts at 1 and wraps modulo 256. Wait for `06` ACK; `15` NAK resends; `18` aborts. 8000 ms timeout and 7 retries per block.
- `04` EOT, wait for ACK, then an empty block 0 (`01 00 FF` + 128 zero bytes + CRC), wait for ACK, then 100 ms.
- Before each send the page clears its receive buffer so a stale ACK is not counted.

## Timing summary

| Where | Value |
|---|---|
| Status poll `01` | 1000 ms |
| Channel poll `02`/`1B`/`04` | 20 ms (50 Hz); MT8 calibration uses 50 ms |
| Device-info retry | 2000 ms, 3 tries |
| Map request retry | 500 ms loop, or 2000 ms timer with 3 tries |
| Rate/expo and flight-mode query | 300 ms, 4 tries |
| Single-setting repeat | writes at 0/100/200/300 ms for volume, LED, key-mode; two writes at the same 500 ms mark for the checkboxes |
| Calibration write `0A` | 3 sends, 500 ms apart |
| Firmware enter command | 120 ms wait, 3 sends, 150 ms apart |
| Bootloader menu key `0x31` | 500 ms |
| Bootloader exit `0x34` | 100 ms, 5000 ms timeout |
| YMODEM block timeout | 8000 ms, 7 retries |
| Bind | 2000 ms between start and end |

## Test vectors

Computed in Node with the page's own `crc8tab_js`, copied verbatim into a separate scratch directory with the runner (the runner builds frames exactly as the JS builders do). Inputs marked "synthetic" are chosen values, not captures: no real device traffic was seen. The reproducer (`crc8tab_js.js` and `vectors.js`) is kept outside the repo; rerunning `node vectors.js` prints every line below.

CRC check: `crc8("123456789") = 0xBC`.

Device-to-host responses (CRC over DATA only):

| ID | Description | Frame (hex) |
|---|---|---|
| V1 | short: cmd `45`, data `01` | `45 02 01 D5` |
| V2 | empty payload: cmd `45`, no data | `45 01 00` |
| V3 | max length: cmd `44`, `LEN = FF`, DATA = bytes `00 .. FD` (254), 257 bytes | `44 FF 00 01 02 … FC FD 3B` (CRC = `3B`) |
| V4 | synthetic `44` map: identity map, travel 0, dir 0, 10 channels, mode 2 | `44 35 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 0A 02 47` |
| V5 | synthetic `12`: centre 0 x4, trim +1, -1, 0, 0 | `12 11 00 00 00 00 00 00 00 00 01 00 FF FF 00 00 00 00 5D` |
| V14 | synthetic `FF` device info (T8L layout, `LEN = AD`, 175 bytes; serial `SERIAL-0001`, ELRS `ELRS-3.5.0`, firmware `V1.9`) | see block below |

```
FF AD 0A 53 45 52 49 41 4C 2D 30 30 30 31 00 00 00 00 00 00 00 00 00 45 4C 52 53 2D 33 2E 35 2E
30 00 00 00 00 00 00 00 00 00 00 56 31 2E 39 00 00 00 00 00 00 54 38 4C 2D 45 4C 52 53 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 52 61 64 69 6F 4D 61 73 74 65 72 00 00 00 00 00 00 00 00 00 52 61 64 69 6F
4D 61 73 74 65 72 20 54 38 4C 00 00 00 00 00 01 02 01 03 0A 00 04 00 00 06 04 04 06 01 07 00 D0
07 00 00 00 00 01 2C 01 D0 07 14 05 00 00 0F
```

The final byte `0F` is the CRC. Decoding V14 with the JS offsets gives `devName = RadioMaster T8L`, keys `6,4,4,6,1,7`, slide-mid 2000, threshold 300, beep 2000 Hz, power time 20, last field index 173.

Host-to-device frames:

| ID | Description | Frame (hex) |
|---|---|---|
| V6 | `0C`, identity map, direction 0, travel 0, mode 1 (JS fallback values), CRC `54` | `A5 55 0C 34 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 54 0D 0A` |
| V7 | `0C`, CH5..10 map `[9,5,6,7,8,10]`, CH3 reversed, mode 2, CRC `7C` | `A5 55 0C 34 01 02 03 04 09 05 06 07 08 0A 0F 10 00 00 00 00 00 04 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02 7C 0D 0A` |
| V8 | `1D` query device info (no CRC) | `A5 55 1D 0D 0A` |
| V9 | `0D` query channel map | `A5 55 0D 00 00 0D 0A` |
| V10 | `0F` trims all zero (trim reset) | `A5 55 0F 00 00 00 00 00 00 00 00 0D 0A` |
| V11 | `1A` centres 10, -10, 0, 0 percent | `A5 55 1A 33 00 CD FF 00 00 00 00 0D 0A` |
| V12 | `0A` calibration, synthetic max 3600, min 300, centre 2048 on all four sticks | `A5 55 0A 10 0E 2C 01 00 08 10 0E 2C 01 00 08 10 0E 2C 01 00 08 10 0E 2C 01 00 08 00 10 00 08 0D 0A` |
| V13 | `2C` ch 1, switch 0, dirGear 2, rate 50/50, expo -20/-20 | `A5 55 2C 01 00 02 32 32 EC EC 0D 0A` |

In V6 and V7 the CRC sits at frame offset 55, covers frame bytes 3..54 (`34 …` through the mode byte), and is followed by `0D 0A`. For V6 the `LEN` byte `34` is 52 decimal.

V1, V2 and V3 are the codec's boundary cases for the response parser. `LEN = 0` is rejected by the page (`len > 0` / `len < 1` checks).

## Not established

- **USB identity.** VID and PID of the T8L VCP, and the USB product string. The JS has no filter.
- **Serial framing and flow control.** Data bits, parity, stop bits and flow control are never set (Web Serial defaults assumed).
- **Real device traffic.** No capture exists, so response lengths other than those implied by the parse offsets are unverified. The `FF` frame length is at least 175 bytes for T8L; the true length is not stated.
- **Direction word endianness.** `0C` writes it big-endian; `44` reads it little-endian. Firmware behaviour is unknown. Test against hardware before trusting either.
- **`0A` tail layout.** The pot fields in the last four bytes conflict with the page's own comments (see the payload note).
- **`0E`** (factory reset): what is cleared, and whether the device reboots.
- **`24`** (slide-mid): what "slide mid" controls physically on a T8L; unit of the 1000..8000 value.
- **`30`** (trim-reset flags): persistent option versus one-shot action; semantics of each byte.
- **`31`** restore channel map: exact effect beyond the surrounding code.
- **`33` / `AB` flight mode** on T8L: the UI code is shared with MT-series devices.
- **`55` trim push**: which request produces it, or whether the radio emits it on its own when a trim button moves.
- **`11` status CRC.** The page does not check it. Its helper uses CRC-8 with polynomial `0x07`; the table CRC is polynomial `0xD5`. Which one the firmware uses for `11` is unknown.
- **`22` / `EE` header bytes** `buf[2..7]`.
- **Acknowledgement.** No write command gets a typed reply. Whether the firmware ignores bad CRCs silently on `0C`, or answers with anything, is unknown.
- **De-duplication.** Whether repeated writes (3 to 4 copies) are required or only the page's habit.
- **Key mode enum values** other than 1, 2, 3, 4, 6 as labelled by the page.
- **Rate/expo mapping** to channels depends on the stick mode (`physicalMap`, line 6253); the wire channel id is only the UI order.
- **ELRS Lua tunnel** (`A5 11 / 12 / 22 / 33`, response `23`, big-packet framing on the net page): only the pieces needed for Bind are described. The CRSF parameter list format is not decoded.
- **`2E` DR channel request** and its `9A` reply: only inferred from commented-out code.
- **Bootloader.** The menu text, the item numbering beyond `1`, and what `0x34` does when not in the bootloader are inferred from labels, not documented.
- **Firmware images.** Format, versioning and signing are not examined; `.bin` files were not fetched.
