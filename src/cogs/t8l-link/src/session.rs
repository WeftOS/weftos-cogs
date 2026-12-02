//! The radio session: sans-IO. The host feeds it received bytes, commands and the time; it
//! hands back frames to write (one per [`Out::Send`]) and bodies to publish. It owns no port,
//! no thread and no clock, so the same code runs natively and as wasm, and the tests drive it
//! with a simulated clock.
//!
//! Nothing is sent on construction. [`Session::start`] queues the read-only startup (device
//! info, channel map, trim/centre). After that the only traffic is the 1 s status poll (a read),
//! the optional raw-channel poll ([`Session::enable_channels`], also a read) and the explicit
//! commands the host passes to [`Session::command`].
//!
//! Every write is refused until the radio has identified itself as a T8L (the startup read, or
//! a later `version` or `read_settings`, has put its device info in the snapshot).

use std::collections::{BTreeMap, VecDeque};

use serde_json::{json, Value};

use crate::calib::Tracker;
use crate::codec::{ChannelMap, Command, Decoder, DeviceInfo, Response, Status, TrimCentre};
use crate::gamepad::{self, Health};
use crate::wire::{event_body, Cmd, Topic};

mod script;
mod timing;

pub use timing::{Origin, Out, Timing};

use script::{Detail, Expect, Job, Step, Wait};

#[derive(Debug, Default)]
struct Snapshot {
    info: Option<DeviceInfo>,
    map: Option<ChannelMap>,
    trim: Option<TrimCentre>,
    status: Option<Status>,
    /// Response frames seen per id (CRC-valid), whether or not they parsed.
    seen: BTreeMap<u8, u64>,
    parse_errors: u64,
}

impl Snapshot {
    /// Forget the field a response id fills.
    fn clear(&mut self, cmd: u8) {
        match cmd {
            0xFF => self.info = None,
            0x44 => self.map = None,
            0x12 => self.trim = None,
            0x11 => self.status = None,
            _ => {}
        }
    }
}

type Failure = (&'static str, String);

fn ms_to_ns(ms: u64) -> u64 {
    ms.saturating_mul(1_000_000)
}

/// A device name that identifies a T8L. The vendor page's own decode of V14 gives
/// `RadioMaster T8L`; other RadioMaster devices share the page and the protocol.
fn is_t8l(device_name: &str) -> bool {
    device_name.to_ascii_uppercase().contains("T8L")
}

const QUEUE_LIMIT: usize = 16;

#[cfg(test)]
mod tests;

pub struct Session {
    origin: Origin,
    timing: Timing,
    decoder: Decoder,
    snap: Snapshot,
    tracker: Tracker,
    job: Option<Job>,
    queue: VecDeque<(Value, Cmd)>,
    hold_until: u64,
    next_poll: u64,
    /// `Some(period)` when the raw-channel stream is on.
    channel_period: Option<u64>,
    next_channels: u64,
    /// When a gamepad frame (live or no-reading) was last published; the stale check counts
    /// from it, and from the first tick when there has been none.
    last_gamepad: Option<u64>,
    gamepad_seq: u64,
    last_state: Option<u64>,
    dirty: bool,
    started: bool,
    connected: bool,
    error: Option<String>,
    startup_ok: Option<bool>,
    out: Vec<Out>,
}

impl Session {
    pub fn new(origin: Origin, timing: Timing) -> Self {
        Self {
            origin,
            timing,
            decoder: Decoder::new(),
            snap: Snapshot::default(),
            tracker: Tracker::default(),
            job: None,
            queue: VecDeque::new(),
            hold_until: 0,
            next_poll: 0,
            channel_period: None,
            next_channels: 0,
            last_gamepad: None,
            gamepad_seq: 0,
            last_state: None,
            dirty: true,
            started: false,
            connected: true,
            error: None,
            startup_ok: None,
            out: Vec::new(),
        }
    }

    /// Queue the read-only startup: version and settings read. Nothing else is written.
    pub fn start(&mut self, now: u64) {
        self.started = true;
        self.next_poll = now + self.timing.status_period;
        self.queue.push_front((Value::Null, Cmd::ReadSettings));
        self.run(now);
    }

    /// Turn on the raw-channel stream: while idle the session reads the channels (`02`, a read)
    /// every `period_ms` and publishes each reply as a `gamepad.frame.v1` frame. The poll never
    /// writes and yields to commands and to the calibration sweep.
    pub fn enable_channels(&mut self, period_ms: u64) {
        self.channel_period = Some(period_ms.max(1));
    }

    /// `Some(true)` once the startup read finished well, `Some(false)` if it failed.
    pub fn startup_result(&self) -> Option<bool> {
        self.startup_ok
    }

    pub fn is_idle(&self) -> bool {
        self.job.is_none() && self.queue.is_empty()
    }

    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// Received bytes from the radio.
    pub fn feed(&mut self, now: u64, bytes: &[u8]) {
        for frame in self.decoder.push(bytes) {
            *self.snap.seen.entry(frame.cmd).or_default() += 1;
            match Response::parse(&frame) {
                Ok(r) => self.apply(now, r),
                Err(_) => {
                    // A reply that did not parse leaves nothing to trust for that field: the
                    // old value would let a write of an unchanged value verify against
                    // stale data.
                    self.snap.clear(frame.cmd);
                    self.snap.parse_errors += 1;
                    self.dirty = true;
                }
            }
        }
        self.run(now);
    }

    /// A command from the host. It runs when the ones before it have finished.
    pub fn command(&mut self, now: u64, id: Value, cmd: Cmd) {
        if !self.connected {
            self.event(
                &id,
                cmd.name(),
                Err((
                    "not_connected",
                    self.error
                        .clone()
                        .unwrap_or_else(|| "the radio is not connected".into()),
                )),
            );
        } else if self.queue.len() >= QUEUE_LIMIT {
            self.event(
                &id,
                cmd.name(),
                Err((
                    "busy",
                    format!("{QUEUE_LIMIT} commands are already waiting"),
                )),
            );
        } else {
            self.queue.push_back((id, cmd));
        }
        self.run(now);
    }

    /// Publish the state now, whether or not it changed (the `--once` run ends with this).
    pub fn flush_state(&mut self, now: u64) {
        self.publish_state(now);
    }

    /// Advance timers: job steps, polls, state publication.
    pub fn tick(&mut self, now: u64) {
        self.run(now);
    }

    /// The port failed. Pending commands are answered with `not_connected`; the host reopens
    /// the port and makes a new session.
    pub fn link_lost(&mut self, now: u64, why: &str) {
        self.connected = false;
        self.error = Some(why.to_string());
        if let Some(job) = self.job.take() {
            self.event(&job.id, job.name, Err(("not_connected", why.to_string())));
        }
        while let Some((id, cmd)) = self.queue.pop_front() {
            self.event(&id, cmd.name(), Err(("not_connected", why.to_string())));
        }
        self.dirty = true;
        self.publish_state(now);
    }

    /// The state body as it would be published now.
    pub fn state_body(&self) -> Value {
        let s = self.decoder.stats();
        json!({
            "connected": self.connected,
            "simulated": self.origin.simulated,
            "device": self.origin.device,
            "baud": self.origin.baud,
            "error": self.error,
            "device_info": self.snap.info,
            "channel_map": self.snap.map,
            "trim_centre": self.snap.trim,
            "status": self.snap.status,
            "calibration": self.tracker.to_json(),
            "counters": {
                "frames": s.frames,
                "crc_errors": s.crc_errors,
                "crc_errors_by_cmd": s.crc_errors_by_cmd.iter().map(|(k, v)| (format!("{k:#04x}"), *v)).collect::<BTreeMap<_, _>>(),
                "skipped_bytes": s.skipped_bytes,
                "parse_errors": self.snap.parse_errors,
                "responses": self.snap.seen.iter().map(|(k, v)| (format!("{k:#04x}"), *v)).collect::<BTreeMap<_, _>>(),
            },
        })
    }

    // ---- internals ----

    fn seen(&self, id: u8) -> u64 {
        self.snap.seen.get(&id).copied().unwrap_or(0)
    }

    fn apply(&mut self, now: u64, r: Response) {
        match r {
            Response::DeviceInfo(i) => {
                self.snap.info = Some(i);
                self.dirty = true;
            }
            Response::ChannelMap(m) => {
                self.snap.map = Some(m);
                self.dirty = true;
            }
            Response::TrimCentre(t) => {
                self.snap.trim = Some(t);
                self.dirty = true;
            }
            Response::Status(s) => {
                if self.snap.status.as_ref() != Some(&s) {
                    self.dirty = true;
                }
                self.snap.status = Some(s);
            }
            Response::CentreAdc(c) => {
                self.tracker.set_centres(c);
                self.dirty = true;
            }
            Response::AdcLive(a) => {
                self.dirty |= self.tracker.observe(&a.adc);
            }
            Response::Channels {
                output: false,
                channels,
            } if self.channel_period.is_some() => {
                let frame = gamepad::live_frame(
                    self.gamepad_seq,
                    ms_to_ns(now),
                    self.origin.simulated,
                    &channels.values,
                );
                self.publish_gamepad(now, frame);
            }
            _ => {}
        }
    }

    fn event(&mut self, id: &Value, cmd: &str, result: Result<Value, Failure>) {
        let body = event_body(id, cmd, result, self.origin.simulated);
        self.out.push(Out::Publish(Topic::Event, body));
    }

    fn publish_gamepad(&mut self, now: u64, frame: Value) {
        self.gamepad_seq += 1;
        self.last_gamepad = Some(now);
        self.out.push(Out::Publish(Topic::Gamepad, frame));
    }

    /// Say so when the stream has gone quiet: a no-reading frame, repeated every
    /// [`gamepad::STALE_MS`], so a consumer can tell "no radio" from "no cog".
    fn gamepad_tick(&mut self, now: u64) {
        if self.channel_period.is_none() {
            return;
        }
        let last = *self.last_gamepad.get_or_insert(now);
        if now < last + gamepad::STALE_MS {
            return;
        }
        let (health, hint) = if !self.connected {
            let why = self.error.as_deref().unwrap_or("not connected");
            (Health::NoSource, format!("the serial link is down: {why}"))
        } else if self.tracker.sweeping {
            (
                Health::NoDevice,
                "channels are paused while a calibration sweep reads the ADC".to_string(),
            )
        } else if self.job.is_some() || !self.queue.is_empty() {
            (
                Health::NoDevice,
                "channels are paused while a command runs".to_string(),
            )
        } else {
            (
                Health::NoDevice,
                format!(
                    "no raw-channel reply from the radio for {} ms",
                    now.saturating_sub(last)
                ),
            )
        };
        let frame = gamepad::null_frame(
            self.gamepad_seq,
            ms_to_ns(now),
            self.origin.simulated,
            health,
            &hint,
        );
        self.publish_gamepad(now, frame);
    }

    fn publish_state(&mut self, now: u64) {
        let body = self.state_body();
        self.out.push(Out::Publish(Topic::State, body));
        self.last_state = Some(now);
        self.dirty = false;
    }

    fn send(&mut self, now: u64, cmd: &Command) -> Result<(), Failure> {
        let frame = cmd
            .encode()
            .map_err(|e| ("invalid_argument", e.to_string()))?;
        self.out.push(Out::Send(frame));
        self.hold_until = now + self.timing.send_gap;
        Ok(())
    }

    fn run(&mut self, now: u64) {
        while self.step(now) {}
        self.poll(now);
        self.gamepad_tick(now);
        let due = match self.last_state {
            None => true,
            Some(t) => {
                (self.dirty && now >= t + self.timing.state_min_gap)
                    || now >= t + self.timing.state_heartbeat
            }
        };
        if due {
            self.publish_state(now);
        }
    }

    /// Idle polling: the status read every second (the ADC read at 50 Hz instead while
    /// sweeping), and with the channel stream on, the raw-channel read at its own rate. All
    /// are reads. A due status read goes first; the channel read waits one slot.
    fn poll(&mut self, now: u64) {
        if !self.started
            || !self.connected
            || self.job.is_some()
            || !self.queue.is_empty()
            || now < self.hold_until
        {
            return;
        }
        if now >= self.next_poll {
            let (cmd, period) = if self.tracker.sweeping {
                (Command::ReadAdc, self.timing.sweep_period)
            } else {
                (Command::ReadStatus, self.timing.status_period)
            };
            if self.send(now, &cmd).is_ok() {
                self.next_poll = now + period;
            }
            return;
        }
        let Some(period) = self.channel_period else {
            return;
        };
        if !self.tracker.sweeping
            && now >= self.next_channels
            && self.send(now, &Command::ReadChannels).is_ok()
        {
            self.next_channels = now + period;
        }
    }

    /// One unit of progress. True when something changed and another pass may do more.
    fn step(&mut self, now: u64) -> bool {
        if self.job.is_none() {
            let Some((id, cmd)) = self.queue.pop_front() else {
                return false;
            };
            if !self.connected {
                self.event(
                    &id,
                    cmd.name(),
                    Err(("not_connected", "the radio is not connected".into())),
                );
                return true;
            }
            match self.build_job(id.clone(), &cmd) {
                Ok(job) => self.job = Some(job),
                Err(f) => self.event(&id, cmd.name(), Err(f)),
            }
            return true;
        }
        let mut job = self.job.take().expect("checked above");
        let progressed = self.advance(now, &mut job);
        if let Some(job) = job.into_live() {
            self.job = Some(job);
        }
        progressed
    }

    fn advance(&mut self, now: u64, job: &mut Job) -> bool {
        if let Some(w) = job.wait.as_mut() {
            if self.seen(w.expect) > w.seq0 {
                job.wait = None;
                return true;
            }
            if now < w.until {
                return false;
            }
            if w.tries_left == 0 {
                let why = format!("no {:#04x} response after {} ms", w.expect, w.timeout);
                self.finish(job, Err(("timeout", why)));
                return true;
            }
            if now < self.hold_until {
                return false;
            }
            w.tries_left -= 1;
            w.until = now + w.timeout;
            let cmd = w.cmd.clone();
            return self.send_or_fail(now, job, &cmd);
        }
        if now < self.hold_until {
            return false;
        }
        let Some(step) = job.steps.pop_front() else {
            self.finish(job, Ok(Value::Null));
            return true;
        };
        match step {
            Step::Send(cmd) => {
                self.send_or_fail(now, job, &cmd);
            }
            Step::Pause(ms) => self.hold_until = now + ms,
            Step::Request {
                cmd,
                tries,
                timeout,
            } => {
                let Some(expect) = cmd.expects() else {
                    self.finish(
                        job,
                        Err(("internal", format!("{cmd:?} has no response to wait for"))),
                    );
                    return true;
                };
                job.wait = Some(Wait {
                    expect,
                    seq0: self.seen(expect),
                    cmd: cmd.clone(),
                    tries_left: tries.saturating_sub(1),
                    timeout,
                    until: now + timeout,
                });
                self.send_or_fail(now, job, &cmd);
            }
            Step::Verify(expect) => {
                if let Err(why) = self.verify(&expect) {
                    match job.retry.as_mut() {
                        Some((script, left)) if *left > 0 => {
                            *left -= 1;
                            job.steps = script.iter().cloned().collect();
                        }
                        _ => self.finish(job, Err(("not_confirmed", why))),
                    }
                }
            }
            Step::Finish(d) => {
                let detail = self.detail(&d);
                self.finish(job, Ok(detail));
            }
        }
        true
    }

    fn send_or_fail(&mut self, now: u64, job: &mut Job, cmd: &Command) -> bool {
        if let Err(f) = self.send(now, cmd) {
            self.finish(job, Err(f));
        }
        true
    }

    fn finish(&mut self, job: &mut Job, result: Result<Value, Failure>) {
        job.steps.clear();
        job.wait = None;
        job.retry = None;
        let ok = result.is_ok();
        if job.name == "startup" {
            self.startup_ok.get_or_insert(ok);
        }
        let name = job.name;
        let id = job.id.clone();
        self.event(&id, name, result);
        self.dirty = true;
    }

    fn verify(&self, e: &Expect) -> Result<(), String> {
        match e {
            Expect::Settings(w) => {
                let info = self
                    .snap
                    .info
                    .as_ref()
                    .ok_or("no device info after the write")?;
                w.verify(info, self.snap.map.as_ref())
            }
            Expect::TrimsZero => {
                let t = self
                    .snap
                    .trim
                    .as_ref()
                    .ok_or("no trim/centre reply after the reset")?;
                if t.trim == [0; 4] {
                    Ok(())
                } else {
                    Err(format!("trims after the reset: {:?}", t.trim))
                }
            }
        }
    }

    fn detail(&self, d: &Detail) -> Value {
        match d {
            Detail::Version => {
                let i = self.snap.info.as_ref();
                json!({
                    "device_name": i.map(|i| &i.device_name),
                    "firmware_version": i.map(|i| &i.firmware_version),
                    "elrs_firmware": i.map(|i| &i.elrs_firmware),
                    "serial": i.map(|i| &i.serial),
                })
            }
            Detail::Settings => json!({
                "device_info": self.snap.info,
                "channel_map": self.snap.map,
                "trim_centre": self.snap.trim,
            }),
            Detail::Calibration => self.tracker.to_json(),
            Detail::Note(n) => json!({ "note": n }),
        }
    }
}
