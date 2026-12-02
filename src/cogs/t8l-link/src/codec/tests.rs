//! Spec vectors V1..V14, round trips, and the refusals.

use super::command::{CALIBRATION_TAIL, MAX_RAW_ARGS};
use super::decoder::{max_len, min_len, KNOWN_IDS};
use super::response::{DeviceInfo, DEVICE_INFO_DATA_LEN};
use super::*;
use crate::vectors::*;

fn decode_all(bytes: &[u8]) -> Vec<Frame> {
    Decoder::new().push(bytes)
}

/// Decode `hex` as exactly one device frame and check it re-encodes to the same bytes.
fn one_response(hex_str: &str) -> Frame {
    let bytes = hex(hex_str);
    let frames = decode_all(&bytes);
    assert_eq!(frames.len(), 1, "{hex_str}");
    let f = frames.into_iter().next().unwrap();
    assert_eq!(encode_response(f.cmd, &f.data).unwrap(), bytes);
    f
}

fn identity_map() -> [u8; 16] {
    std::array::from_fn(|i| i as u8 + 1)
}

// ---- device to host: V1..V5, V14 ----

#[test]
fn v1_short_response() {
    let f = one_response(V1);
    assert_eq!((f.cmd, f.data), (0x45, vec![0x01]));
}

#[test]
fn v2_empty_payload_response() {
    let f = one_response(V2);
    assert_eq!((f.cmd, f.data.len()), (0x45, 0));
    assert_eq!(crc8(&[]), 0x00);
}

#[test]
fn v3_max_length_response_is_encodable_but_not_a_plausible_frame() {
    // The widest frame the wire format can carry: LEN = 0xFF, 254 data bytes.
    let data: Vec<u8> = (0..=253).collect();
    let mut bytes = vec![0x44, 0xFF];
    bytes.extend_from_slice(&data);
    bytes.push(0x3B);
    assert_eq!(bytes.len(), 257);
    assert_eq!(crc8(&data), 0x3B);
    assert_eq!(encode_response(0x44, &data).unwrap(), bytes);
    // 255 data bytes would need LEN = 256.
    assert!(encode_response(0x44, &[0u8; 255]).is_err());
    // The decoder caps LEN per id (see `max_len`), and a channel map is nowhere near 255 long,
    // so this is read as a stray `44` followed by noise: no frame comes out of it.
    let mut d = Decoder::new();
    assert!(d.push(&bytes).is_empty());
    assert_eq!(d.stats().frames, 0);
    // The same payload under an id with a wider cap (`FF`, up to 189) is cut off at the cap:
    // 254 data bytes do not fit it either.
    assert!(max_len(0xFF).unwrap() < 255);
}

#[test]
fn v4_channel_map() {
    let f = one_response(V4);
    assert_eq!(f.cmd, 0x44);
    let Response::ChannelMap(m) = Response::parse(&f).unwrap() else {
        panic!("not a channel map");
    };
    assert_eq!(m.map, identity_map());
    assert_eq!((m.left, m.right), ([0; 16], [0; 16]));
    assert_eq!((m.direction, m.channel_count, m.stick_mode), (0, 10, 2));
}

#[test]
fn v5_trim_and_centre() {
    let f = one_response(V5);
    let Response::TrimCentre(t) = Response::parse(&f).unwrap() else {
        panic!("not a trim/centre frame");
    };
    assert_eq!(t.centre, [0; 4]);
    assert_eq!(t.trim, [1, -1, 0, 0]);
}

fn v14_info() -> DeviceInfo {
    let f = one_response(V14);
    assert_eq!((f.cmd, f.data.len()), (0xFF, DEVICE_INFO_DATA_LEN));
    let Response::DeviceInfo(i) = Response::parse(&f).unwrap() else {
        panic!("not device info");
    };
    i
}

#[test]
fn the_secret_key_byte_is_reported_as_present_or_not_and_never_as_a_value() {
    let mut f = one_response(V14);
    for (byte, present) in [(0u8, false), (1, true), (0xA7, true)] {
        f.data[146] = byte;
        let Response::DeviceInfo(i) = Response::parse(&f).unwrap() else {
            panic!("not device info");
        };
        let v = serde_json::to_value(&i).unwrap();
        assert_eq!(v["secret_key_present"], present, "byte {byte:#x}");
        assert!(v.get("secret_key").is_none(), "byte {byte:#x}: {v}");
    }
}

#[test]
fn v14_device_info() {
    let i = v14_info();
    assert_eq!(i.serial, "SERIAL-0001");
    assert_eq!(i.elrs_firmware, "ELRS-3.5.0");
    assert_eq!(i.firmware_version, "V1.9");
    assert_eq!(i.elrs_name, "T8L-ELRS");
    assert_eq!(i.company, "RadioMaster");
    assert_eq!(i.device_name, "RadioMaster T8L");
    // The spec's own decode of V14.
    assert_eq!(i.key_modes, [6, 4, 4, 6, 1, 7]);
    assert_eq!(i.slide_mid_value, 2000);
    assert_eq!(i.rx_voltage_threshold, 300);
    assert_eq!(i.beep_freq_hz, 2000);
    assert_eq!(i.power_on_time, 20);
    assert_eq!(i.dynamic_power_key, 0);
}

// ---- host to device: V6..V13 ----

fn assert_encodes(cmd: Command, vector: &str) {
    assert_eq!(cmd.encode().unwrap(), hex(vector));
}

#[test]
fn v6_channel_config_identity() {
    let cfg = ChannelConfig {
        map: identity_map(),
        direction: 0,
        left: [0; 16],
        right: [0; 16],
        stick_mode: 1,
    };
    assert_encodes(Command::WriteChannelConfig(cfg), V6);
    let frame = hex(V6);
    assert_eq!((frame.len(), frame[3]), (58, 52));
    // The CRC covers the LEN byte and the payload, frame bytes 3..=54.
    assert_eq!(crc8(&frame[3..55]), 0x54);
}

#[test]
fn v7_channel_config_reversed_ch3_mode2() {
    let mut map = [0u8; 16];
    map[..12].copy_from_slice(&[1, 2, 3, 4, 9, 5, 6, 7, 8, 10, 15, 16]);
    let cfg = ChannelConfig {
        map,
        direction: 0x0004,
        left: [0; 16],
        right: [0; 16],
        stick_mode: 2,
    };
    assert_encodes(Command::WriteChannelConfig(cfg), V7);
    assert_eq!(crc8(&hex(V7)[3..55]), 0x7C);
}

#[test]
fn v8_read_device_info() {
    assert_encodes(Command::ReadDeviceInfo, V8);
}

#[test]
fn v9_read_channel_map() {
    assert_encodes(Command::ReadChannelMap, V9);
}

#[test]
fn v10_trims_all_zero() {
    assert_encodes(Command::WriteTrims([0; 4]), V10);
}

#[test]
fn v11_centres_10_and_minus_10_percent() {
    let c = [
        centre_from_percent(10).unwrap(),
        centre_from_percent(-10).unwrap(),
        0,
        0,
    ];
    assert_eq!(c, [51, -51, 0, 0]);
    assert_encodes(Command::WriteCentres(c), V11);
}

#[test]
fn v12_calibration() {
    let s = StickCal {
        max: 3600,
        min: 300,
        centre: 2048,
    };
    assert_encodes(
        Command::WriteCalibration(Calibration { sticks: [s; 4] }),
        V12,
    );
    assert_eq!(&hex(V12)[27..31], &CALIBRATION_TAIL);
}

#[test]
fn v13_rate_expo() {
    let r = RateExpo {
        channel: 1,
        switch_channel: 0,
        dir_gear: 2,
        rate_left: 50,
        rate_right: 50,
        expo_left: -20,
        expo_right: -20,
    };
    assert_encodes(Command::WriteRateExpo(r), V13);
}

#[test]
fn every_vector_has_a_valid_crc_or_none() {
    for v in [V1, V2, V4, V5, V14] {
        let b = hex(v);
        let len = usize::from(b[1]);
        assert_eq!(b.len(), len + 2, "{v}");
        assert_eq!(crc8(&b[2..=len]), b[len + 1], "{v}");
    }
}

// ---- round trips ----

#[test]
fn every_known_id_round_trips_at_its_minimum_and_maximum_length() {
    for &id in &KNOWN_IDS {
        let min = usize::from(min_len(id).unwrap()) - 1;
        // LEN counts the CRC byte, so the longest DATA the decoder accepts is max_len - 1.
        let max = usize::from(max_len(id).unwrap()) - 1;
        for n in [min, min + 1, max] {
            let data: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
            let wire = encode_response(id, &data).unwrap();
            let frames = decode_all(&wire);
            assert_eq!(frames, vec![Frame { cmd: id, data }], "id {id:#x} n {n}");
        }
    }
}

#[test]
fn back_to_back_frames_split_at_every_byte_still_decode() {
    let mut stream = hex(V1);
    stream.extend(hex(V4));
    stream.extend(hex(V2));
    stream.extend(hex(V14));
    for cut in 0..=stream.len() {
        let mut d = Decoder::new();
        let mut got = d.push(&stream[..cut]);
        got.extend(d.push(&stream[cut..]));
        assert_eq!(got.len(), 4, "cut {cut}");
        assert_eq!(d.pending(), 0, "cut {cut}");
    }
}

#[test]
fn one_byte_at_a_time_decodes() {
    let mut d = Decoder::new();
    let mut n = 0;
    for b in hex(V14) {
        n += d.push(&[b]).len();
    }
    assert_eq!(n, 1);
}

// ---- refusals and resync ----

#[test]
fn truncated_frame_is_held_not_emitted() {
    let wire = hex(V4);
    let mut d = Decoder::new();
    assert!(d.push(&wire[..wire.len() - 1]).is_empty());
    assert_eq!(d.pending(), wire.len() - 1);
    assert_eq!(d.push(&wire[wire.len() - 1..]).len(), 1);
}

#[test]
fn bad_crc_is_dropped_and_counted() {
    let mut wire = hex(V1);
    *wire.last_mut().unwrap() ^= 0x01;
    let mut d = Decoder::new();
    assert!(d.push(&wire).is_empty());
    let s = d.stats();
    assert_eq!((s.frames, s.crc_errors), (0, 1));
    assert_eq!(s.crc_errors_by_cmd.get(&0x45), Some(&1));
}

#[test]
fn bad_crc_does_not_hide_the_next_good_frame() {
    let mut bad = hex(V5);
    *bad.last_mut().unwrap() ^= 0xFF;
    let mut stream = bad;
    stream.extend(hex(V1));
    // The bad frame's own payload holds `FF FF`, which looks like a frame start with a long
    // LEN, so the decoder waits (as the vendor page does) until enough bytes arrive to rule
    // it out. A steady stream supplies them; here they are filler.
    stream.extend([0x00; 260]);
    let frames = decode_all(&stream);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].cmd, 0x45);
}

#[test]
fn garbage_between_frames_is_skipped() {
    let mut stream = vec![0x00, 0x13, 0x37, 0x01];
    stream.extend(hex(V1));
    stream.extend([0xDE, 0xAD, 0xBE, 0xEF, 0x02]);
    stream.extend(hex(V2));
    stream.extend([0x7E]);
    let mut d = Decoder::new();
    let frames = d.push(&stream);
    assert_eq!(
        frames.iter().map(|f| f.cmd).collect::<Vec<_>>(),
        [0x45, 0x45]
    );
    assert_eq!(d.stats().skipped_bytes, 10);
}

#[test]
fn a_false_start_with_a_known_id_does_not_swallow_the_real_frames() {
    // `44 FE` looks like a 256-byte map frame. The cap for `44` rules it out at once (and `FE`
    // is not an id), so the two real frames behind it come out without waiting for any filler.
    // (With `44 FF` the second byte is itself a known id, and its candidate holds the frames
    // for as long as the cap for `FF` allows; see the test below.)
    let mut stream = vec![0x44, 0xFE];
    stream.extend(hex(V1));
    stream.extend(hex(V2));
    let frames = decode_all(&stream);
    assert_eq!(
        frames.iter().map(|f| f.cmd).collect::<Vec<_>>(),
        [0x45, 0x45]
    );
}

#[test]
fn a_stray_id_byte_with_a_huge_len_holds_real_frames_for_at_most_one_frames_worth() {
    // Every id: a stray id byte and LEN = 0xFE, then a real status frame (V5-sized frames and
    // the others are all shorter than the cap) and nothing else. Without the per-id cap the
    // decoder waits for 257 bytes and the real frame behind the stray byte is late.
    for &id in &KNOWN_IDS {
        let mut d = Decoder::new();
        let mut stream = vec![id, 0xFE];
        stream.extend(hex(V5));
        let got = d.push(&stream);
        assert_eq!(
            got.iter().map(|f| f.cmd).collect::<Vec<_>>(),
            [0x12],
            "stray {id:#04x}"
        );
        assert_eq!(d.pending(), 0, "stray {id:#04x}");
    }
}

#[test]
fn a_stray_ff_is_a_candidate_too_but_only_for_as_long_as_its_own_len_says() {
    // `44 FF`: the `44` is ruled out by its cap, but the `FF` is itself a known id and the
    // next byte (the first real frame's `45`, 69) is a plausible LEN for it, so it holds the
    // stream for 1 + 69 + 2 = 72 bytes, not 257. By byte 72 the CRC has ruled it out and
    // both real frames are out.
    let mut stream = vec![0x44, 0xFF];
    stream.extend(hex(V1));
    stream.extend(hex(V2));
    let real = stream.len();
    stream.resize(72, 0x00);
    assert!(real < 72);
    let mut d = Decoder::new();
    assert!(
        d.push(&stream[..71]).is_empty(),
        "still inside the candidate"
    );
    let frames = d.push(&stream[71..]);
    assert_eq!(
        frames.iter().map(|f| f.cmd).collect::<Vec<_>>(),
        [0x45, 0x45]
    );
}

#[test]
fn a_stray_byte_with_a_plausible_len_holds_at_most_the_cap() {
    // A stray status byte with the largest LEN its cap allows holds at most max_len + 2 bytes
    // of the stream; the real frame sits inside that and is recovered once the CRC rules the
    // false candidate out.
    let cap = max_len(0x11).unwrap();
    let mut stream = vec![0x11, cap];
    stream.extend(hex(V5));
    stream.extend(hex(V1));
    stream.extend([0x00; 32]);
    let frames = decode_all(&stream);
    assert_eq!(
        frames.iter().map(|f| f.cmd).collect::<Vec<_>>(),
        [0x12, 0x45]
    );
}

#[test]
fn every_cap_is_above_the_specs_minimum_and_below_a_whole_buffer() {
    for &id in &KNOWN_IDS {
        let (lo, hi) = (min_len(id).unwrap(), max_len(id).unwrap());
        assert!(hi > lo && hi < 255, "{id:#04x}: {lo}..{hi}");
    }
    assert_eq!(max_len(0x00), None);
}

#[test]
fn a_zero_length_is_not_a_frame() {
    let mut d = Decoder::new();
    assert!(d.push(&[0x44, 0x00, 0x01]).is_empty());
    assert_eq!(d.pending(), 0);
}

#[test]
fn the_buffer_stays_bounded_on_endless_garbage() {
    let mut d = Decoder::new();
    for _ in 0..4096 {
        d.push(&[0x44, 0xFF, 0x11, 0xFF, 0xEE, 0xFF, 0xFF, 0xFF]);
        assert!(d.pending() <= 512, "{}", d.pending());
    }
}

#[test]
fn short_data_for_a_typed_response_is_refused() {
    let f = Frame {
        cmd: 0xFF,
        data: vec![0; DEVICE_INFO_DATA_LEN - 1],
    };
    assert_eq!(
        Response::parse(&f),
        Err(ParseError::TooShort {
            cmd: 0xFF,
            need: DEVICE_INFO_DATA_LEN,
            got: DEVICE_INFO_DATA_LEN - 1
        })
    );
    let f = Frame {
        cmd: 0x44,
        data: vec![0; 51],
    };
    assert!(matches!(
        Response::parse(&f),
        Err(ParseError::TooShort { cmd: 0x44, .. })
    ));
}

#[test]
fn an_id_the_spec_does_not_list_is_refused_by_parse() {
    let f = Frame {
        cmd: 0x77,
        data: vec![],
    };
    assert_eq!(Response::parse(&f), Err(ParseError::UnknownCommand(0x77)));
}

#[test]
fn untyped_response_ids_pass_through_raw() {
    for id in [0x55u8, 0x9A, 0xAB, 0x23] {
        let f = Frame {
            cmd: id,
            data: vec![1, 2, 3],
        };
        assert_eq!(
            Response::parse(&f),
            Ok(Response::Raw {
                cmd: id,
                data: vec![1, 2, 3]
            })
        );
    }
}

#[test]
fn out_of_range_writes_are_refused_with_the_field_name() {
    let refused = |c: Command| c.encode().unwrap_err().to_string();
    assert!(refused(Command::SetVolume(26)).contains("volume"));
    assert!(refused(Command::SetStickMode(0)).contains("stick_mode"));
    assert!(refused(Command::SetStickMode(5)).contains("stick_mode"));
    assert!(refused(Command::SetDynamicPowerKey(7)).contains("dynamic_power_key"));
    assert!(refused(Command::SetKeyModes([1, 2, 3, 5, 1])).contains("key mode 5"));
    assert!(centre_from_percent(101).is_err());
    assert!(centre_from_percent(-101).is_err());
    let r = RateExpo {
        channel: 5,
        switch_channel: 0,
        dir_gear: 2,
        rate_left: 0,
        rate_right: 0,
        expo_left: 0,
        expo_right: 0,
    };
    assert!(refused(Command::WriteRateExpo(r)).contains("channel"));
    assert!(refused(Command::WriteRateExpo(RateExpo {
        channel: 1,
        dir_gear: 4,
        ..r
    }))
    .contains("dir_gear"));
    assert!(refused(Command::WriteRateExpo(RateExpo {
        channel: 1,
        rate_left: -101,
        ..r
    }))
    .contains("rate_left"));
}

#[test]
fn raw_refuses_the_length_prefixed_id_and_oversize_args() {
    let raw = |cmd, n| {
        Command::Raw {
            cmd,
            args: vec![0; n],
        }
        .encode()
    };
    assert!(raw(0x0C, 0).is_err());
    assert!(raw(0x20, MAX_RAW_ARGS + 1).is_err());
    assert_eq!(raw(0x20, 2).unwrap(), [0xA5, 0x55, 0x20, 0, 0, 0x0D, 0x0A]);
}

#[test]
fn small_writes_match_the_spec_forms() {
    assert_eq!(
        Command::SetVolume(25).encode().unwrap(),
        [0xA5, 0x55, 0x19, 25, 0x0D, 0x0A]
    );
    assert_eq!(
        Command::SetKeyModes([6, 4, 4, 6, 1]).encode().unwrap(),
        [0xA5, 0x55, 0x21, 6, 4, 4, 6, 1, 0x07, 0x0D, 0x0A]
    );
    assert_eq!(Command::SetRxVoltageOffset(-3).encode().unwrap()[3], 0xFD);
    assert_eq!(
        Command::ReadCentreAdc.encode().unwrap(),
        [0xA5, 0x55, 0x22, 0x04, 0x0D, 0x0A]
    );
}
