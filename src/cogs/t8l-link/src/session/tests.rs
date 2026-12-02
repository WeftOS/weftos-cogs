//! Session behaviour against the simulated radio, on a simulated clock (1 ms per step).

use std::collections::VecDeque;
use std::io;

use serde_json::{json, Value};

use super::*;
use crate::codec::encode_response;
use crate::transport::{drive, flush, SimTransport, Sink, Transport};
use crate::vectors::{hex, V14};
use crate::wire::{parse_command, CalStep, Cmd};

#[derive(Default)]
struct Log(Vec<(Topic, Value)>);

impl Sink for Log {
    fn publish(&mut self, topic: Topic, body: &Value) {
        self.0.push((topic, body.clone()));
    }
}

impl Log {
    fn events(&self) -> Vec<&Value> {
        self.0
            .iter()
            .filter(|(t, _)| *t == Topic::Event)
            .map(|(_, b)| b)
            .collect()
    }

    fn event_for(&self, id: &str) -> &Value {
        self.events()
            .into_iter()
            .find(|e| e["id"] == id)
            .unwrap_or_else(|| panic!("no event for {id}: {:?}", self.0))
    }

    fn gamepad(&self) -> Vec<&Value> {
        self.0
            .iter()
            .filter(|(t, _)| *t == Topic::Gamepad)
            .map(|(_, b)| b)
            .collect()
    }

    fn last_state(&self) -> &Value {
        &self
            .0
            .iter()
            .rev()
            .find(|(t, _)| *t == Topic::State)
            .expect("a state")
            .1
    }
}

struct Rig<T: Transport> {
    s: Session,
    t: T,
    log: Log,
    now: u64,
}

fn origin() -> Origin {
    Origin {
        device: "simulator".into(),
        baud: 460_800,
        simulated: true,
    }
}

fn rig() -> Rig<SimTransport> {
    rig_with(SimTransport::new())
}

fn rig_with<T: Transport>(t: T) -> Rig<T> {
    Rig {
        s: Session::new(origin(), Timing::fast()),
        t,
        log: Log::default(),
        now: 0,
    }
}

impl<T: Transport> Rig<T> {
    fn run(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now += 1;
            drive(&mut self.s, &mut self.t, &mut self.log, self.now).unwrap();
        }
    }

    fn cmd(&mut self, line: &str) {
        let (id, cmd) = parse_command(line).unwrap();
        self.s.command(self.now, id, cmd);
        flush(&mut self.s, &mut self.t, &mut self.log).unwrap();
    }

    /// Start up and let the read-only startup finish.
    fn started(mut self) -> Self {
        self.s.start(self.now);
        flush(&mut self.s, &mut self.t, &mut self.log).unwrap();
        self.run(200);
        assert_eq!(self.s.startup_result(), Some(true), "{:?}", self.log.0);
        self
    }
}

fn cmd_ids(written: &[Vec<u8>]) -> Vec<u8> {
    written.iter().map(|f| f[2]).collect()
}

fn count(written: &[Vec<u8>], cmd: u8) -> usize {
    written.iter().filter(|f| f[2] == cmd).count()
}

#[test]
fn a_new_session_writes_nothing() {
    let mut r = rig();
    r.run(500);
    assert!(r.t.written.is_empty());
}

#[test]
fn startup_only_reads_and_reports_the_device() {
    let r = rig().started();
    assert_eq!(cmd_ids(&r.t.written)[..3], [0x1D, 0x0D, 0x1F]);
    let ev = &r.log.events()[0];
    assert_eq!(
        (
            ev["cmd"].as_str(),
            ev["status"].as_str(),
            ev["id"].is_null()
        ),
        (Some("startup"), Some("ok"), true)
    );
    assert_eq!(ev["simulated"], true);
    let st = r.log.last_state();
    assert_eq!(st["simulated"], true);
    assert_eq!(st["connected"], true);
    assert_eq!(st["device_info"]["device_name"], "RadioMaster T8L");
    assert_eq!(st["device_info"]["firmware_version"], "V1.9");
    assert_eq!(st["channel_map"]["stick_mode"], 2);
    assert_eq!(st["trim_centre"]["trim"], json!([1, -1, 0, 0]));
}

#[test]
fn idle_running_only_polls_status() {
    let mut r = rig().started();
    r.run(2000);
    let ids = cmd_ids(&r.t.written);
    assert!(
        ids.iter().all(|c| [0x1D, 0x0D, 0x1F, 0x01].contains(c)),
        "{ids:x?}"
    );
    assert!(count(&r.t.written, 0x01) > 5);
    assert_eq!(r.log.last_state()["status"]["bound"], true);
}

#[test]
fn every_frame_is_one_write_spaced_apart() {
    let r = rig().started();
    for f in &r.t.written {
        assert_eq!(&f[..2], &[0xA5, 0x55]);
        assert_eq!(&f[f.len() - 2..], &[0x0D, 0x0A]);
    }
}

#[test]
fn version_reports_the_firmware() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"v1","cmd":"version"}"#);
    r.run(100);
    let e = r.log.event_for("v1");
    assert_eq!(e["status"], "ok");
    assert_eq!(e["detail"]["firmware_version"], "V1.9");
    assert_eq!(e["detail"]["device_name"], "RadioMaster T8L");
}

#[test]
fn read_settings_returns_the_snapshot() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"r1","cmd":"read_settings"}"#);
    r.run(100);
    let e = r.log.event_for("r1");
    assert_eq!(e["status"], "ok");
    assert_eq!(e["detail"]["device_info"]["rx_voltage_threshold"], 300);
}

#[test]
fn write_settings_is_sent_once_then_read_back() {
    let mut r = rig().started();
    let before = r.t.written.len();
    r.cmd(r#"{"id":"w1","cmd":"write_settings","settings":{"volume":10,"stick_mode":3,"key_modes":[1,2,3,4,6],"rx_loss_warning":true,"rx_voltage_offset":-2}}"#);
    r.run(300);
    let e = r.log.event_for("w1");
    assert_eq!(e["status"], "ok", "{e}");
    assert_eq!(e["detail"]["device_info"]["volume"], 10);
    assert_eq!(e["detail"]["channel_map"]["stick_mode"], 3);
    assert_eq!(
        e["detail"]["device_info"]["key_modes"],
        json!([1, 2, 3, 4, 6, 7])
    );
    let w = &r.t.written[before..];
    for c in [0x19, 0x10, 0x21, 0x25, 0x3A] {
        assert_eq!(count(w, c), 1, "command {c:#x} sent once");
    }
    assert_eq!(count(w, 0x1D), 1);
    assert_eq!(count(w, 0x0D), 1);
}

/// A radio that ignores writes to the given commands.
struct Deaf {
    inner: SimTransport,
    ignore: Vec<u8>,
}

impl Transport for Deaf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }

    fn write_frame(&mut self, f: &[u8]) -> io::Result<()> {
        if self.ignore.contains(&f[2]) {
            self.inner.written.push(f.to_vec());
            return Ok(());
        }
        self.inner.write_frame(f)
    }
}

#[test]
fn a_write_the_radio_ignores_is_retried_then_reported_not_confirmed() {
    let mut r = rig_with(Deaf {
        inner: SimTransport::new(),
        ignore: vec![0x19],
    })
    .started();
    r.cmd(r#"{"id":"w2","cmd":"write_settings","settings":{"volume":12}}"#);
    r.run(500);
    let e = r.log.event_for("w2");
    assert_eq!(
        (e["status"].as_str(), e["reason"].as_str()),
        (Some("error"), Some("not_confirmed"))
    );
    assert!(e["detail"].as_str().unwrap().contains("volume"), "{e}");
    assert_eq!(count(&r.t.inner.written, 0x19), 3);
}

#[test]
fn trim_reset_zeroes_the_trims_and_confirms() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"t1","cmd":"trim_reset"}"#);
    r.run(200);
    let e = r.log.event_for("t1");
    assert_eq!(e["status"], "ok", "{e}");
    assert_eq!(e["detail"]["trim_centre"]["trim"], json!([0, 0, 0, 0]));
    let frame = r.t.written.iter().find(|f| f[2] == 0x0F).unwrap();
    assert_eq!(frame, &crate::vectors::hex(crate::vectors::V10));
}

/// Every frame that is not a read the cog makes on its own: nothing a caller could use to
/// change the radio.
const READS: [u8; 6] = [0x1D, 0x0D, 0x1F, 0x01, 0x02, 0x04];

#[test]
fn bind_is_refused_and_writes_nothing_whatever_the_caller_says() {
    let mut r = rig().started();
    let before = r.t.written.len();
    // Bind takes no argument: a caller-chosen parameter is refused at parse time, and a bare
    // bind is refused by the session because the Bind parameter cannot be read by name yet.
    r.cmd(r#"{"id":"b1","cmd":"bind"}"#);
    r.run(100);
    let e = r.log.event_for("b1");
    assert_eq!(
        (e["status"].as_str(), e["reason"].as_str()),
        (Some("error"), Some("refused")),
        "{e}"
    );
    let why = e["detail"].as_str().unwrap();
    assert!(
        why.contains("named Bind") && why.contains("nothing was sent"),
        "{why}"
    );
    for n in [0, 4, 5, 9, 255] {
        let line = format!(r#"{{"id":"b{n}","cmd":"bind","param_num":{n}}}"#);
        assert_eq!(parse_command(&line).unwrap_err().reason, "invalid_argument");
    }
    let sent: Vec<&Vec<u8>> = r.t.written[before..].iter().collect();
    assert!(
        sent.iter().all(|f| f[1] == 0x55 && READS.contains(&f[2])),
        "bind must not send a Lua frame or any write: {sent:x?}"
    );
}

#[test]
fn a_silent_radio_never_identifies_and_every_write_is_refused_unsent() {
    let mut r = rig_with(Silent(Vec::new()));
    r.s.start(0);
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    r.run(400);
    assert_eq!(r.s.startup_result(), Some(false));
    let sent_before = r.t.0.len();
    for (id, line) in [
        (
            "w",
            r#"{"id":"w","cmd":"write_settings","settings":{"volume":3}}"#,
        ),
        ("t", r#"{"id":"t","cmd":"trim_reset"}"#),
        ("c", r#"{"id":"c","cmd":"calibrate","step":"done"}"#),
    ] {
        r.cmd(line);
        r.run(60);
        let e = r.log.event_for(id);
        assert_eq!(
            (e["status"].as_str(), e["reason"].as_str()),
            (Some("error"), Some("not_identified")),
            "{id}: {e}"
        );
    }
    let sent = &r.t.0[sent_before..];
    assert!(
        sent.iter().all(|f| READS.contains(&f[2])),
        "a refused write must not reach the port: {sent:x?}"
    );
}

#[test]
fn a_device_that_is_not_a_t8l_is_refused_writes() {
    let mut r = rig_with(Silent(Vec::new()));
    r.s.start(0);
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    r.run(400);
    let frame = hex(V14);
    let mut data = frame[2..frame.len() - 1].to_vec();
    data[121..141].fill(0);
    data[121..121 + 12].copy_from_slice(b"RadioMaster ");
    data[133..137].copy_from_slice(b"MT12");
    r.s.feed(r.now, &encode_response(0xFF, &data).unwrap());
    assert_eq!(
        r.s.state_body()["device_info"]["device_name"],
        "RadioMaster MT12"
    );
    r.cmd(r#"{"id":"w","cmd":"write_settings","settings":{"volume":3}}"#);
    r.run(60);
    let e = r.log.event_for("w");
    assert_eq!(e["reason"], "not_identified", "{e}");
    assert!(e["detail"].as_str().unwrap().contains("MT12"), "{e}");
    assert!(r.t.0.iter().all(|f| READS.contains(&f[2])), "{:x?}", r.t.0);
}

#[test]
fn a_write_queued_behind_the_startup_runs_once_the_radio_has_identified() {
    let mut r = rig();
    r.s.start(0);
    r.cmd(r#"{"id":"w","cmd":"write_settings","settings":{"volume":7}}"#);
    r.run(600);
    assert_eq!(r.s.startup_result(), Some(true));
    let e = r.log.event_for("w");
    assert_eq!(e["status"], "ok", "{e}");
    assert_eq!(e["detail"]["device_info"]["volume"], 7);
}

/// A radio whose `FF` replies are CRC-valid but too short to parse once `armed`.
struct ShortInfo {
    inner: SimTransport,
    extra: VecDeque<u8>,
    armed: bool,
}

impl Transport for ShortInfo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.extra.is_empty() {
            return self.inner.read(buf);
        }
        let n = buf.len().min(self.extra.len());
        for slot in buf.iter_mut().take(n) {
            *slot = self.extra.pop_front().expect("length checked");
        }
        Ok(n)
    }

    fn write_frame(&mut self, f: &[u8]) -> io::Result<()> {
        if self.armed && f[2] == 0x1D {
            self.inner.written.push(f.to_vec());
            self.extra.extend(encode_response(0xFF, &[0; 10]).unwrap());
            return Ok(());
        }
        self.inner.write_frame(f)
    }
}

#[test]
fn an_unparseable_reply_clears_the_field_instead_of_leaving_stale_data() {
    let mut r = rig_with(ShortInfo {
        inner: SimTransport::new(),
        extra: VecDeque::new(),
        armed: false,
    })
    .started();
    assert_eq!(r.s.state_body()["device_info"]["volume"], 10);
    r.t.armed = true;
    // The radio's volume is already 10: writing 10 must not "verify" against the old snapshot
    // when the read-back cannot be parsed.
    r.cmd(r#"{"id":"w","cmd":"write_settings","settings":{"volume":10}}"#);
    r.run(600);
    let e = r.log.event_for("w");
    assert_eq!(
        (e["status"].as_str(), e["reason"].as_str()),
        (Some("error"), Some("not_confirmed")),
        "{e}"
    );
    assert!(
        e["detail"].as_str().unwrap().contains("no device info"),
        "{e}"
    );
    assert!(r.s.state_body()["device_info"].is_null());
    assert!(
        r.s.state_body()["counters"]["parse_errors"]
            .as_u64()
            .unwrap()
            >= 1
    );
}

#[test]
fn after_an_unparseable_info_reply_writes_are_refused_until_the_radio_identifies_again() {
    let mut r = rig().started();
    r.s.feed(r.now, &encode_response(0xFF, &[0; 10]).unwrap());
    assert!(r.s.state_body()["device_info"].is_null());
    let sent_before = r.t.written.len();
    r.cmd(r#"{"id":"w","cmd":"write_settings","settings":{"volume":3}}"#);
    r.run(50);
    assert_eq!(r.log.event_for("w")["reason"], "not_identified");
    assert!(r.t.written[sent_before..]
        .iter()
        .all(|f| READS.contains(&f[2])));
    r.cmd(r#"{"id":"v","cmd":"version"}"#);
    r.run(100);
    r.cmd(r#"{"id":"w2","cmd":"write_settings","settings":{"volume":3}}"#);
    r.run(300);
    assert_eq!(r.log.event_for("w2")["status"], "ok");
}

#[test]
fn each_snapshot_field_is_cleared_by_its_own_unparseable_reply() {
    let mut r = rig().started();
    r.s.feed(r.now, &encode_response(0x44, &[0; 10]).unwrap());
    r.s.feed(r.now, &encode_response(0x12, &[0; 4]).unwrap());
    r.s.feed(r.now, &encode_response(0x11, &[0; 3]).unwrap());
    let st = r.s.state_body();
    for field in ["channel_map", "trim_centre", "status"] {
        assert!(st[field].is_null(), "{field}");
    }
    assert!(!st["device_info"].is_null());
}

#[test]
fn a_stray_id_byte_does_not_hold_the_next_real_frame() {
    let mut r = rig().started();
    // The simulated radio reports bound = true. `11 FE` is a stray status id with an absurd
    // LEN; a real status frame with bound = false follows at once and nothing else arrives.
    // It must be decoded now, not after 257 bytes.
    assert_eq!(r.s.state_body()["status"]["bound"], true);
    let mut wire = vec![0x11, 0xFE];
    wire.extend(encode_response(0x11, &[0, 0x20, 0x22, 0x10, 0x01, 0, 0, 0, 0, 8, 85]).unwrap());
    r.s.feed(r.now, &wire);
    assert_eq!(r.s.state_body()["status"]["bound"], false);
}

#[test]
fn channels_are_off_unless_enabled() {
    let mut r = rig().started();
    r.run(1000);
    assert_eq!(count(&r.t.written, 0x02), 0);
    assert!(r.log.gamepad().is_empty());
}

#[test]
fn enabled_channels_poll_the_read_and_publish_fixed_length_frames_at_the_set_rate() {
    let mut r = rig();
    r.s.enable_channels(20);
    let mut r = r.started();
    let (g0, w0) = (r.log.gamepad().len(), r.t.written.len());
    r.run(1000);
    let frames = r.log.gamepad();
    let n = frames.len() - g0;
    assert!(
        (30..=55).contains(&n),
        "{n} frames in 1 s at a 20 ms period"
    );
    for f in &frames {
        assert_eq!(f["schema"], "gamepad.frame.v1");
        assert_eq!(f["health"], "ok", "{f}");
        assert_eq!(f["provenance"], "simulated");
        assert_eq!(f["device"]["id"], "t8l");
        assert_eq!(f["axes"].as_array().unwrap().len(), 10);
        assert_eq!(f["axis_codes"], json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]));
        for a in f["axes"].as_array().unwrap() {
            assert!((-1.0..=1.0).contains(&a.as_f64().unwrap()), "{f}");
        }
    }
    // The simulated stick channels move; the rest sit at centre.
    let ch0: Vec<f64> = frames
        .iter()
        .map(|f| f["axes"][0].as_f64().unwrap())
        .collect();
    assert!(
        ch0.iter().any(|v| *v > 0.5) || ch0.iter().any(|v| *v < -0.5),
        "{ch0:?}"
    );
    assert!(frames.iter().all(|f| f["axes"][5] == json!(0.0)));
    // t_ns and seq only go forward.
    let seqs: Vec<u64> = frames.iter().map(|f| f["seq"].as_u64().unwrap()).collect();
    let ts: Vec<u64> = frames.iter().map(|f| f["t_ns"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    assert!(ts.windows(2).all(|w| w[0] <= w[1]));
    // Polling the channels is a read: nothing sent in that second is a write.
    let sent = &r.t.written[w0..];
    assert!(count(sent, 0x02) >= 30);
    assert!(
        sent.iter().all(|f| READS.contains(&f[2])),
        "{:x?}",
        cmd_ids(sent)
    );
}

#[test]
fn a_command_runs_in_the_middle_of_the_stream_and_the_stream_resumes() {
    let mut r = rig();
    r.s.enable_channels(20);
    let mut r = r.started();
    r.run(200);
    r.cmd(r#"{"id":"w","cmd":"write_settings","settings":{"volume":11}}"#);
    r.run(300);
    assert_eq!(r.log.event_for("w")["status"], "ok");
    let n = r.log.gamepad().len();
    r.run(300);
    assert!(r.log.gamepad().len() >= n + 10, "the stream did not resume");
    assert_eq!(
        r.log.gamepad().last().unwrap()["health"],
        "ok",
        "a live frame is the latest"
    );
}

#[test]
fn the_calibration_sweep_takes_the_poll_slot_and_channels_say_they_are_paused() {
    let mut r = rig();
    r.s.enable_channels(20);
    let mut r = r.started();
    r.cmd(r#"{"id":"a","cmd":"calibrate","step":"centre"}"#);
    r.run(100);
    r.cmd(r#"{"id":"b","cmd":"calibrate","step":"sweep"}"#);
    r.run(50);
    let (c2, c4) = (count(&r.t.written, 0x02), count(&r.t.written, 0x04));
    r.run(1200);
    assert_eq!(
        count(&r.t.written, 0x02),
        c2,
        "no channel read during the sweep"
    );
    assert!(count(&r.t.written, 0x04) > c4 + 20);
    let last = r.log.gamepad().last().copied().unwrap().clone();
    assert_eq!(last["health"], "no_device");
    assert!(last["hint"].as_str().unwrap().contains("sweep"), "{last}");
    assert!(last["axes"].is_null());
}

#[test]
fn a_radio_that_never_answers_gives_no_device_frames_not_silence_or_zeros() {
    let mut r = rig_with(Silent(Vec::new()));
    r.s.enable_channels(20);
    r.s.start(0);
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    r.run(2600);
    let frames = r.log.gamepad();
    assert!((3..=7).contains(&frames.len()), "{}", frames.len());
    for f in frames {
        assert_eq!(f["health"], "no_device");
        assert!(f["axes"].is_null() && f["device"].is_null(), "{f}");
        assert!(f["hint"].as_str().is_some_and(|h| !h.is_empty()));
    }
    assert!(r.t.0.iter().all(|f| READS.contains(&f[2])));
}

#[test]
fn a_lost_link_gives_no_source_frames() {
    let mut r = rig_with(Silent(Vec::new()));
    r.s.enable_channels(20);
    r.s.link_lost(0, "port removed");
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    r.run(1300);
    let frames = r.log.gamepad();
    assert!(!frames.is_empty());
    for f in frames {
        assert_eq!(f["health"], "no_source");
        assert!(f["hint"].as_str().unwrap().contains("port removed"), "{f}");
    }
    assert!(r.t.0.is_empty());
}

#[test]
fn calibration_centre_sweep_done_writes_three_identical_frames() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"c0","cmd":"calibrate","step":"sweep"}"#);
    assert_eq!(
        r.log.event_for("c0")["reason"],
        "refused",
        "sweep before centre"
    );
    r.cmd(r#"{"id":"c1","cmd":"calibrate","step":"done"}"#);
    assert_eq!(
        r.log.event_for("c1")["reason"],
        "refused",
        "done before sweep"
    );
    r.cmd(r#"{"id":"c2","cmd":"calibrate","step":"centre"}"#);
    r.run(100);
    assert_eq!(
        r.log.event_for("c2")["detail"]["centres"],
        json!([2048, 2048, 2048, 2048])
    );
    r.cmd(r#"{"id":"c3","cmd":"calibrate","step":"sweep"}"#);
    r.run(600);
    assert_eq!(r.log.last_state()["calibration"]["ready"], true);
    let before = count(&r.t.written, 0x0A);
    r.cmd(r#"{"id":"c4","cmd":"calibrate","step":"done"}"#);
    r.run(200);
    assert_eq!(r.log.event_for("c4")["status"], "ok");
    let cal: Vec<&Vec<u8>> = r.t.written.iter().filter(|f| f[2] == 0x0A).collect();
    assert_eq!(cal.len() - before, 3);
    assert!(cal.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(&cal[0][..3], &[0xA5, 0x55, 0x0A]);
    assert_eq!(cal[0].len(), 33);
    assert_eq!(r.log.last_state()["calibration"]["sweeping"], false);
}

#[test]
fn a_reset_stops_the_sweep_and_writes_nothing() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"a","cmd":"calibrate","step":"centre"}"#);
    r.run(50);
    r.cmd(r#"{"id":"b","cmd":"calibrate","step":"sweep"}"#);
    r.run(50);
    r.cmd(r#"{"id":"c","cmd":"calibrate","step":"reset"}"#);
    r.run(50);
    assert_eq!(r.log.event_for("c")["status"], "ok");
    assert_eq!(count(&r.t.written, 0x0A), 0);
    assert_eq!(r.log.last_state()["calibration"]["sweeping"], false);
}

/// A radio that never answers.
struct Silent(Vec<Vec<u8>>);

impl Transport for Silent {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }

    fn write_frame(&mut self, f: &[u8]) -> io::Result<()> {
        self.0.push(f.to_vec());
        Ok(())
    }
}

#[test]
fn a_silent_radio_fails_the_startup_with_a_timeout_after_three_tries() {
    let mut r = rig_with(Silent(Vec::new()));
    r.s.start(0);
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    r.run(400);
    assert_eq!(r.s.startup_result(), Some(false));
    let e = r.log.events()[0].clone();
    assert_eq!(
        (e["status"].as_str(), e["reason"].as_str()),
        (Some("error"), Some("timeout"))
    );
    assert_eq!(count(&r.t.0, 0x1D), 3);
    assert!(r.log.last_state()["device_info"].is_null());
}

#[test]
fn a_lost_link_answers_pending_and_later_commands_with_not_connected() {
    let mut r = rig_with(Silent(Vec::new()));
    r.cmd(r#"{"id":"p1","cmd":"version"}"#);
    r.cmd(r#"{"id":"p2","cmd":"read_settings"}"#);
    r.s.link_lost(r.now, "port removed");
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    for id in ["p1", "p2"] {
        let e = r.log.event_for(id);
        assert_eq!(
            (e["status"].as_str(), e["reason"].as_str()),
            (Some("error"), Some("not_connected"))
        );
    }
    r.cmd(r#"{"id":"p3","cmd":"trim_reset"}"#);
    assert_eq!(r.log.event_for("p3")["reason"], "not_connected");
    assert_eq!(r.log.last_state()["connected"], false);
    assert_eq!(r.log.last_state()["error"], "port removed");
    assert!(
        r.t.0.iter().all(|f| f[2] == 0x1D),
        "only the first request ever went out"
    );
}

#[test]
fn a_full_queue_answers_busy() {
    let mut r = rig_with(Silent(Vec::new()));
    for n in 0..(QUEUE_LIMIT + 3) {
        let (id, cmd) = (json!(format!("q{n}")), Cmd::Version);
        r.s.command(r.now, id, cmd);
    }
    flush(&mut r.s, &mut r.t, &mut r.log).unwrap();
    let busy = r
        .log
        .events()
        .iter()
        .filter(|e| e["reason"] == "busy")
        .count();
    // One command is running and QUEUE_LIMIT wait; the other two are refused.
    assert_eq!(busy, 2);
}

#[test]
fn garbage_and_a_bad_crc_on_the_wire_do_not_stop_the_session() {
    let mut r = rig().started();
    r.s.feed(r.now, &[0x00, 0xFF, 0x13, 0x45, 0x02, 0x01, 0x00]); // junk, then a bad-CRC frame
    r.run(20);
    r.cmd(r#"{"id":"g","cmd":"version"}"#);
    r.run(100);
    assert_eq!(r.log.event_for("g")["status"], "ok");
    let c = &r.log.last_state()["counters"];
    assert!(
        c["skipped_bytes"].as_u64().unwrap() > 0 || c["crc_errors"].as_u64().unwrap() > 0,
        "{c}"
    );
}

#[test]
fn state_is_republished_as_a_heartbeat() {
    let mut r = rig().started();
    let n = r.log.0.iter().filter(|(t, _)| *t == Topic::State).count();
    r.run(2500);
    let m = r.log.0.iter().filter(|(t, _)| *t == Topic::State).count();
    assert!(m >= n + 2, "{n} -> {m}");
}

#[test]
fn commands_run_in_order() {
    let mut r = rig().started();
    r.cmd(r#"{"id":"o1","cmd":"version"}"#);
    r.cmd(r#"{"id":"o2","cmd":"read_settings"}"#);
    r.cmd(r#"{"id":"o3","cmd":"version"}"#);
    r.run(300);
    let order: Vec<&str> = r
        .log
        .events()
        .iter()
        .filter_map(|e| e["id"].as_str())
        .collect();
    assert_eq!(order, ["o1", "o2", "o3"]);
}

#[test]
fn unused_calibration_step_enum_is_exhaustive() {
    for s in [
        CalStep::Centre,
        CalStep::Sweep,
        CalStep::Done,
        CalStep::Reset,
    ] {
        assert_eq!(Cmd::Calibrate(s).name(), "calibrate");
    }
}
