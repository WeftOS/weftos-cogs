//! The chain inside the scope's own process: the `t8l-link` session on its simulated radio
//! and the `gamepad-map` engine, both pure libraries, driven from the UI loop. The browser
//! build uses it (wasm has no child processes), and so do the tests.
//!
//! What it cannot do, it refuses with [`ChainError::Unsupported`] and a reason:
//! - a real serial port: the browser needs Web Serial, which is not wired yet. TODO: a host
//!   byte-stream behind `cog_t8l_link::transport::Transport`; the codec and session already
//!   take it, so only the web-sys glue is missing.
//! - `gamepad-in` and `virtual-pad-out`, which are native programs. The browser reads its own
//!   Gamepad API instead ([`FrameSource::Browser`], wasm only).

use cog_gamepad_map::engine::{Engine, Outcome};
use cog_gamepad_map::profile::Profile;
use cog_gamepad_map::storage::MemoryStorage;
use cog_t8l_link::session::{Origin, Session, Timing};
use cog_t8l_link::transport::{SimTransport, Sink, drive};
use cog_t8l_link::wire::{Topic, parse_command_value};
use serde_json::Value;
use web_time::Instant;

use crate::chain::{
    Chain, ChainConfig, ChainError, ChainEvent, ChildKind, ChildStatus, FrameSource, LinkSource,
    VirtualOut, profile_message,
};
use crate::library::validated;

/// The radio sim's baud, for the state it reports.
const SIM_BAUD: u32 = 460_800;
/// Channel poll period: the vendor page's 20 ms.
const CHANNEL_PERIOD_MS: u64 = 20;
/// The browser pad is read at most this often.
#[cfg(target_arch = "wasm32")]
const PAD_PERIOD_MS: u64 = 16;

#[derive(Default)]
struct Collect(Vec<(Topic, Value)>);

impl Sink for Collect {
    fn publish(&mut self, topic: Topic, body: &Value) {
        self.0.push((topic, body.clone()));
    }
}

struct InRun {
    session: Option<Session>,
    transport: SimTransport,
    engine: Engine<MemoryStorage>,
    t0: Instant,
    #[cfg(target_arch = "wasm32")]
    pad: Option<cog_gamepad_in::web::GamepadIn>,
    #[cfg(target_arch = "wasm32")]
    last_pad_ms: u64,
}

/// The chain in this process.
#[derive(Default)]
pub struct InProcChain {
    run: Option<InRun>,
    pending: Vec<ChainEvent>,
}

impl InProcChain {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance to `now_ms` (milliseconds since the run started) and collect what happened.
    /// [`Chain::poll`] calls this with the wall clock; tests call it with a made-up one.
    pub fn poll_at(&mut self, now_ms: u64) -> Vec<ChainEvent> {
        let mut out = std::mem::take(&mut self.pending);
        let Some(run) = self.run.as_mut() else {
            return out;
        };
        let mut sink = Collect::default();
        if let Some(s) = run.session.as_mut()
            && let Err(e) = drive(s, &mut run.transport, &mut sink, now_ms)
        {
            s.link_lost(now_ms, &e.to_string());
            run.session = None;
            out.push(ChainEvent::Child {
                kind: ChildKind::T8lLink,
                status: ChildStatus::FailedToStart(e.to_string()),
            });
        }
        for (topic, body) in sink.0 {
            match topic {
                Topic::State => out.push(ChainEvent::State(body)),
                Topic::Event => out.push(ChainEvent::Event(body)),
                Topic::Gamepad => {
                    out.extend(map_frame(&mut run.engine, body));
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(pad) = run.pad.as_mut()
                && now_ms.saturating_sub(run.last_pad_ms) >= PAD_PERIOD_MS
            {
                run.last_pad_ms = now_ms;
                if let Ok(line) = pad.poll(None)
                    && let Ok(v) = serde_json::from_str::<Value>(&line)
                {
                    out.extend(map_frame(&mut run.engine, v));
                }
            }
        }
        out
    }

    fn now_ms(&self) -> u64 {
        self.run.as_ref().map_or(0, |r| {
            u64::try_from(r.t0.elapsed().as_millis()).unwrap_or(u64::MAX)
        })
    }
}

/// Run one frame through the mapper; the frame itself and, when it maps, the result.
fn map_frame(engine: &mut Engine<MemoryStorage>, frame: Value) -> Vec<ChainEvent> {
    let mut out = vec![ChainEvent::Frame(frame.clone())];
    if let Outcome::Mapped(m) = engine.handle_value(frame) {
        out.push(ChainEvent::Mapped(
            serde_json::to_value(&m).expect("a mapped frame is plain data"),
        ));
    }
    out
}

impl Chain for InProcChain {
    fn start(&mut self, cfg: &ChainConfig) -> Result<(), ChainError> {
        cfg.validate()?;
        self.stop();
        if cfg.virtual_out != VirtualOut::Off {
            return Err(ChainError::Unsupported(
                "virtual-pad-out is a Windows program; it cannot run in this process".into(),
            ));
        }
        let session = match &cfg.link {
            None => None,
            Some(LinkSource::Port(_)) => {
                return Err(ChainError::Unsupported(
                    "serial ports need the native app; Web Serial is not wired yet (TODO)".into(),
                ));
            }
            Some(LinkSource::Simulate) => {
                let mut s = Session::new(
                    Origin {
                        device: "simulator".into(),
                        baud: SIM_BAUD,
                        simulated: true,
                    },
                    Timing::default(),
                );
                if cfg.link_channels() {
                    s.enable_channels(CHANNEL_PERIOD_MS);
                }
                s.start(0);
                Some(s)
            }
        };
        #[cfg(target_arch = "wasm32")]
        let pad = (cfg.frames == FrameSource::Browser).then(cog_gamepad_in::web::GamepadIn::new);
        #[cfg(not(target_arch = "wasm32"))]
        {
            if cfg.frames == FrameSource::Browser {
                return Err(ChainError::Unsupported(
                    "the browser Gamepad API exists only in the web build".into(),
                ));
            }
        }
        if matches!(cfg.frames, FrameSource::GamepadIn { .. }) {
            return Err(ChainError::Unsupported(
                "gamepad-in is a native program; the web build reads the browser Gamepad API"
                    .into(),
            ));
        }
        self.run = Some(InRun {
            session,
            transport: SimTransport::new(),
            engine: Engine::new(MemoryStorage::new()),
            t0: Instant::now(),
            #[cfg(target_arch = "wasm32")]
            pad,
            #[cfg(target_arch = "wasm32")]
            last_pad_ms: 0,
        });
        for kind in [ChildKind::T8lLink, ChildKind::GamepadMap] {
            if kind == ChildKind::T8lLink && cfg.link.is_none() {
                continue;
            }
            self.pending.push(ChainEvent::Child {
                kind,
                status: ChildStatus::Running,
            });
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.run = None;
        self.pending.clear();
    }

    fn is_running(&self) -> bool {
        self.run.is_some()
    }

    fn poll(&mut self) -> Vec<ChainEvent> {
        let now = self.now_ms();
        self.poll_at(now)
    }

    fn send_command(&mut self, cmd: &Value) -> Result<(), ChainError> {
        let now = self.now_ms();
        let run = self.run.as_mut().ok_or(ChainError::NotRunning)?;
        let (id, c) = parse_command_value(cmd)
            .map_err(|r| ChainError::Refused(format!("{}: {}", r.reason, r.detail)))?;
        run.session
            .as_mut()
            .ok_or(ChainError::NoInput(ChildKind::T8lLink))?
            .command(now, id, c);
        Ok(())
    }

    fn send_profile(&mut self, name: &str, profile: &Profile) -> Result<(), ChainError> {
        let run = self.run.as_mut().ok_or(ChainError::NotRunning)?;
        let profile = validated(profile).map_err(|e| ChainError::Refused(e.to_string()))?;
        match run.engine.handle_value(profile_message(name, &profile)) {
            Outcome::ProfileApplied(_) => Ok(()),
            Outcome::Skipped(why) => Err(ChainError::Refused(format!("{why:?}"))),
            Outcome::Mapped(_) => unreachable!("a profile message never maps a frame"),
        }
    }

    fn describe(&self) -> &'static str {
        "in this process (no child programs)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::t8l_starter;
    use cog_gamepad_map::profile::{AxisMap, Calibration};
    use serde_json::json;

    fn sim_cfg() -> ChainConfig {
        ChainConfig {
            link: Some(LinkSource::Simulate),
            frames: FrameSource::T8lChannels,
            virtual_out: VirtualOut::Off,
        }
    }

    /// Poll on a made-up clock until `done` says so or `limit_ms` passes.
    fn run_until(
        c: &mut InProcChain,
        from_ms: u64,
        limit_ms: u64,
        evs: &mut Vec<ChainEvent>,
        done: impl Fn(&[ChainEvent]) -> bool,
    ) -> u64 {
        let mut t = from_ms;
        while t < limit_ms {
            evs.extend(c.poll_at(t));
            if done(evs) {
                return t;
            }
            t += 5;
        }
        panic!(
            "condition not reached by {limit_ms} ms; saw {} events",
            evs.len()
        );
    }

    fn has_event(evs: &[ChainEvent], id: &str) -> Option<Value> {
        evs.iter().find_map(|e| match e {
            ChainEvent::Event(v) if v["id"] == id => Some(v.clone()),
            _ => None,
        })
    }

    #[test]
    fn the_simulated_chain_produces_state_frames_and_mapped_frames() {
        let mut c = InProcChain::new();
        c.start(&sim_cfg()).expect("starts");
        c.send_profile("t8l-starter", &t8l_starter())
            .expect("applies");
        let mut evs = Vec::new();
        run_until(&mut c, 0, 5_000, &mut evs, |e| {
            e.iter().filter(|x| matches!(x, ChainEvent::Mapped(_))).count() >= 10
                && e.iter().any(|x| matches!(x, ChainEvent::State(s) if s["device_info"]["device_name"].as_str().is_some_and(|n| n.contains("T8L"))))
        });
        let frame = evs.iter().find_map(|e| match e {
            ChainEvent::Frame(v) => Some(v.clone()),
            _ => None,
        });
        let frame = frame.expect("a frame");
        assert_eq!(frame["provenance"], "simulated");
        assert_eq!(frame["axes"].as_array().map(Vec::len), Some(10));
        let mapped = evs.iter().rev().find_map(|e| match e {
            ChainEvent::Mapped(v) => Some(v.clone()),
            _ => None,
        });
        let mapped = mapped.expect("a mapped frame");
        assert_eq!(mapped["schema"], "gamepad.mapped.v1");
        assert_eq!(mapped["profile"], "t8l-starter");
    }

    #[test]
    fn the_built_in_profile_cannot_map_the_radio_stream_so_nothing_is_mapped() {
        let mut c = InProcChain::new();
        c.start(&sim_cfg()).expect("starts");
        let mut evs = Vec::new();
        for t in (0..1_000).step_by(5) {
            evs.extend(c.poll_at(t));
        }
        let frames = evs
            .iter()
            .filter(|e| matches!(e, ChainEvent::Frame(_)))
            .count();
        let mapped = evs
            .iter()
            .filter(|e| matches!(e, ChainEvent::Mapped(_)))
            .count();
        assert!(frames > 10, "frames flow: {frames}");
        assert_eq!(
            mapped, 0,
            "the standard profile refuses frames without buttons"
        );
    }

    #[test]
    fn a_confirmed_write_is_applied_and_read_back_and_bind_is_refused_by_the_cog() {
        let mut c = InProcChain::new();
        c.start(&sim_cfg()).expect("starts");
        let mut evs = Vec::new();
        let t = run_until(&mut c, 0, 5_000, &mut evs, |e| {
            e.iter()
                .any(|x| matches!(x, ChainEvent::State(s) if s["device_info"].is_object()))
        });
        c.send_command(&json!({"id":"w","cmd":"write_settings","settings":{"volume":7}}))
            .expect("queued");
        c.send_command(&json!({"id":"b","cmd":"bind"}))
            .expect("queued");
        run_until(&mut c, t, 20_000, &mut evs, |e| {
            has_event(e, "w").is_some() && has_event(e, "b").is_some()
        });
        let w = has_event(&evs, "w").expect("write event");
        assert_eq!(w["status"], "ok", "{w}");
        let b = has_event(&evs, "b").expect("bind event");
        assert_eq!(
            (b["status"].as_str(), b["reason"].as_str()),
            (Some("error"), Some("refused")),
            "{b}"
        );
        // The read-back is published as state, so the form can follow the radio.
        run_until(&mut c, 20_000, 40_000, &mut evs, |e| {
            e.iter()
                .any(|x| matches!(x, ChainEvent::State(s) if s["device_info"]["volume"] == 7))
        });
    }

    #[test]
    fn sending_a_profile_activates_it_and_a_broken_one_is_refused() {
        let mut c = InProcChain::new();
        c.start(&sim_cfg()).expect("starts");
        let mut p = t8l_starter();
        p.axes.lx = Some(AxisMap {
            calibration: Calibration {
                min: -1.0,
                center: 0.0,
                max: 1.0,
            },
            ..AxisMap::from_code(0)
        });
        c.send_profile("flight", &p).expect("applies");
        let mut evs = Vec::new();
        run_until(&mut c, 0, 3_000, &mut evs, |e| {
            e.iter()
                .any(|x| matches!(x, ChainEvent::Mapped(m) if m["profile"] == "flight"))
        });
        let mut bad = p.clone();
        bad.axes.lx = Some(AxisMap {
            deadzone: 2.0,
            ..AxisMap::from_code(0)
        });
        assert!(matches!(
            c.send_profile("bad", &bad),
            Err(ChainError::Refused(_))
        ));
        assert!(matches!(
            c.send_profile("../x", &p),
            Err(ChainError::Refused(_))
        ));
    }

    #[test]
    fn what_it_cannot_do_is_refused_with_a_reason_and_nothing_starts() {
        let mut c = InProcChain::new();
        let port = ChainConfig {
            link: Some(LinkSource::Port("COM3".into())),
            frames: FrameSource::T8lChannels,
            virtual_out: VirtualOut::Off,
        };
        assert!(
            matches!(c.start(&port), Err(ChainError::Unsupported(m)) if m.contains("Web Serial"))
        );
        let pad = ChainConfig {
            link: None,
            frames: FrameSource::GamepadIn { simulate: true },
            virtual_out: VirtualOut::Off,
        };
        assert!(matches!(c.start(&pad), Err(ChainError::Unsupported(_))));
        let vp = ChainConfig {
            virtual_out: VirtualOut::DryRun,
            ..sim_cfg()
        };
        assert!(matches!(c.start(&vp), Err(ChainError::Unsupported(_))));
        assert!(!c.is_running());
        assert_eq!(
            c.send_command(&json!({"id":"a","cmd":"version"})),
            Err(ChainError::NotRunning)
        );
    }

    #[test]
    fn stop_ends_the_run() {
        let mut c = InProcChain::new();
        c.start(&sim_cfg()).expect("starts");
        assert!(c.is_running());
        c.stop();
        assert!(!c.is_running());
        assert!(c.poll_at(100).is_empty());
    }
}
