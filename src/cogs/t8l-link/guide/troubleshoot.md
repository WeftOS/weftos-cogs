# Troubleshooting

> Match what you see to a cause.

**`connected: false` and an error naming the port.** The port does not exist, belongs to another program, or you lack permission. On Linux add your user to the `dialout` group. Check the port name, close other serial tools, and unplug and replug the radio.

**Connected, but the startup event says `timeout`.** The port opened but no device-info frame came back after three tries. Is the radio in USB serial mode rather than joystick-only mode? Is it the T8L (other RadioMaster devices use the same page)? On Windows try `--baud 460800`.

**`device_info` is filled but `status` stays empty.** The cog checks every reply's CRC. The vendor page does not check the status reply's CRC and uses a second CRC routine for it, so a radio may use a different checksum there. `counters.crc_errors_by_cmd` under `0x11` rising while `status` is null is this case; please report it.

**A write comes back `not_identified`.** The radio has not told the cog it is a T8L: the start-up read failed, or a later device-info reply was unreadable. Nothing was sent. Run `version` or `read_settings`; if it times out, see the startup `timeout` above. A name that is not a T8L (another RadioMaster device) is refused on purpose.

**`bind` is refused.** Bind is not available yet: it needs the radio's parameter list, which the cog cannot decode. Nothing was sent.

**A write comes back `not_confirmed`.** The radio did not show the new value after the write and two re-sends. The detail says which field and what the radio reported. The radio may apply writes only on some condition that is not known yet.

**Counters show `skipped_bytes` rising.** Bytes that were not part of a frame. A few after plugging in are normal. A steady climb means the wrong baud rate or another program writing to the port.

**Commands are refused with `missing_id`.** Every command needs an `id`.
