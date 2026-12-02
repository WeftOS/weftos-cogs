//! What the scope knows about the running chain: the last state, the event log, the live
//! frames and the children's status. Pure data; the UI only reads it.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use serde_json::Value;
use web_time::Instant;

use crate::chain::{ChainEvent, ChildKind, ChildStatus};

/// A consumer treats more than this without a frame as a dead source (plan, "Frame stream
/// timing"). The scope uses the same rule for its health badge.
pub const DEAD_SOURCE: Duration = Duration::from_millis(250);
/// Frame arrivals kept to compute the rate.
const RATE_WINDOW: Duration = Duration::from_secs(1);
const EVENT_LOG: usize = 40;
const LOG_LINES: usize = 100;

/// How a badge reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Crit,
    Dim,
}

/// A labelled status. The label always says the state in words; the tone only adds colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub label: String,
    pub tone: Tone,
}

impl Badge {
    fn new(tone: Tone, label: impl Into<String>) -> Self {
        Self {
            tone,
            label: label.into(),
        }
    }
}

/// A `gamepad.frame.v1` body, read leniently: a missing list is empty and a `null` axis is
/// `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameView {
    pub axes: Vec<Option<f64>>,
    pub axis_codes: Vec<u32>,
    pub buttons: Vec<bool>,
    pub button_codes: Vec<u32>,
    pub hats: Vec<[i64; 2]>,
    pub health: String,
    pub hint: Option<String>,
    pub provenance: String,
    pub device: String,
}

/// The provenance text of a `provenance` value: a string, or an object with a `kind`.
#[must_use]
pub fn provenance_label(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(o) => o
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        _ => "unknown".to_string(),
    }
}

fn codes(v: &Value) -> Vec<u32> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| c.as_u64().and_then(|n| u32::try_from(n).ok()))
                .collect()
        })
        .unwrap_or_default()
}

impl FrameView {
    #[must_use]
    pub fn from_value(v: &Value) -> Self {
        Self {
            axes: v["axes"]
                .as_array()
                .map(|a| a.iter().map(Value::as_f64).collect())
                .unwrap_or_default(),
            axis_codes: codes(&v["axis_codes"]),
            buttons: v["buttons"]
                .as_array()
                .map(|a| a.iter().map(|b| b.as_bool().unwrap_or(false)).collect())
                .unwrap_or_default(),
            button_codes: codes(&v["button_codes"]),
            hats: v["hats"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|h| [h[0].as_i64().unwrap_or(0), h[1].as_i64().unwrap_or(0)])
                        .collect()
                })
                .unwrap_or_default(),
            health: v["health"].as_str().unwrap_or("ok").to_string(),
            hint: v["hint"].as_str().map(str::to_string),
            provenance: provenance_label(&v["provenance"]),
            device: v["device"]["name"].as_str().unwrap_or("").to_string(),
        }
    }
}

/// A `gamepad.mapped.v1` body.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MappedView {
    pub lx: f64,
    pub ly: f64,
    pub rx: f64,
    pub ry: f64,
    pub lt: f64,
    pub rt: f64,
    pub buttons: u16,
    pub profile: String,
    pub provenance: String,
}

impl MappedView {
    #[must_use]
    pub fn from_value(v: &Value) -> Self {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        Self {
            lx: f("lx"),
            ly: f("ly"),
            rx: f("rx"),
            ry: f("ry"),
            lt: f("lt"),
            rt: f("rt"),
            buttons: v["buttons"]
                .as_u64()
                .and_then(|b| u16::try_from(b).ok())
                .unwrap_or(0),
            profile: v["profile"].as_str().unwrap_or("").to_string(),
            provenance: provenance_label(&v["provenance"]),
        }
    }
}

/// Everything the UI shows about the running chain.
#[derive(Debug, Default)]
pub struct Live {
    pub state: Option<Value>,
    pub events: VecDeque<Value>,
    pub frame: Option<FrameView>,
    pub mapped: Option<MappedView>,
    pub children: BTreeMap<ChildKind, ChildStatus>,
    pub log: VecDeque<(ChildKind, String)>,
    pub pad: Option<Value>,
    /// XInput reports `virtual-pad-out` printed (dry run).
    pub pad_reports: u64,
    frame_at: Option<Instant>,
    mapped_at: Option<Instant>,
    frame_times: VecDeque<Instant>,
}

impl Live {
    /// Forget the previous run.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Fold one chain event in. `now` is when the UI saw it.
    pub fn apply(&mut self, ev: ChainEvent, now: Instant) {
        match ev {
            ChainEvent::State(v) => self.state = Some(v),
            ChainEvent::Event(v) => {
                self.events.push_back(v);
                while self.events.len() > EVENT_LOG {
                    self.events.pop_front();
                }
            }
            ChainEvent::Frame(v) => {
                self.frame = Some(FrameView::from_value(&v));
                self.frame_at = Some(now);
                self.frame_times.push_back(now);
            }
            ChainEvent::Mapped(v) => {
                self.mapped = Some(MappedView::from_value(&v));
                self.mapped_at = Some(now);
            }
            ChainEvent::Pad(v) => self.pad = Some(v),
            ChainEvent::PadReport(_) => self.pad_reports += 1,
            ChainEvent::Child { kind, status } => {
                self.children.insert(kind, status);
            }
            ChainEvent::Log { kind, line } => {
                self.log.push_back((kind, line));
                while self.log.len() > LOG_LINES {
                    self.log.pop_front();
                }
            }
        }
        self.trim_times(now);
    }

    fn trim_times(&mut self, now: Instant) {
        while self
            .frame_times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > RATE_WINDOW)
        {
            self.frame_times.pop_front();
        }
    }

    /// Frames per second over the last second.
    pub fn frame_rate(&mut self, now: Instant) -> f64 {
        self.trim_times(now);
        self.frame_times.len() as f64 / RATE_WINDOW.as_secs_f64()
    }

    /// How long since the last frame, if there has been one.
    #[must_use]
    pub fn frame_age(&self, now: Instant) -> Option<Duration> {
        self.frame_at.map(|t| now.saturating_duration_since(t))
    }

    /// The source health badge: dead after [`DEAD_SOURCE`] without a frame, else the frame's
    /// own `health`.
    pub fn source_badge(&mut self, now: Instant) -> Badge {
        let Some(age) = self.frame_age(now) else {
            return Badge::new(Tone::Dim, "no frames yet");
        };
        if age > DEAD_SOURCE {
            return Badge::new(
                Tone::Crit,
                format!("source dead: no frame for {} ms", age.as_millis()),
            );
        }
        let hz = self.frame_rate(now);
        match self.frame.as_ref() {
            Some(f) if f.health == "ok" => Badge::new(Tone::Ok, format!("source ok, {hz:.0} Hz")),
            Some(f) => Badge::new(
                Tone::Warn,
                match &f.hint {
                    Some(h) => format!("source {}: {h}", f.health),
                    None => format!("source {}", f.health),
                },
            ),
            None => Badge::new(Tone::Dim, "no frames yet"),
        }
    }

    /// Whether the mapper is keeping up with the input. A mapper that stays silent while
    /// frames arrive is refusing them: the active profile reads inputs the source lacks.
    pub fn mapper_badge(&mut self, now: Instant) -> Badge {
        let flowing = self.frame_age(now).is_some_and(|a| a <= DEAD_SOURCE)
            && self.frame.as_ref().is_some_and(|f| f.health == "ok");
        let mapped_age = self.mapped_at.map(|t| now.saturating_duration_since(t));
        match (flowing, mapped_age) {
            (_, Some(age)) if age <= DEAD_SOURCE => Badge::new(
                Tone::Ok,
                format!(
                    "mapper ok, profile {}",
                    self.mapped.as_ref().map_or("?", |m| m.profile.as_str())
                ),
            ),
            (true, _) => Badge::new(
                Tone::Warn,
                "mapper silent: the active profile reads inputs this source does not have",
            ),
            (false, _) => Badge::new(Tone::Dim, "mapper idle"),
        }
    }

    /// The provenance badge for the raw input: live, simulated or unknown.
    #[must_use]
    pub fn provenance_badge(&self) -> Badge {
        match self.frame.as_ref().map(|f| f.provenance.as_str()) {
            Some("live") => Badge::new(Tone::Ok, "live"),
            Some("simulated") => Badge::new(Tone::Warn, "simulated"),
            Some(other) => Badge::new(Tone::Dim, format!("provenance {other}")),
            None => Badge::new(Tone::Dim, "provenance unknown"),
        }
    }
}

/// A string at `path` in a JSON value, or `None`.
#[must_use]
pub fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |cur, k| cur.get(*k))?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn frame_view_reads_nulls_and_missing_lists() {
        let f = FrameView::from_value(&json!({
            "axes":[0.5,null], "axis_codes":[0,1], "health":"ok", "provenance":"simulated",
            "device":{"name":"RadioMaster T8L"}
        }));
        assert_eq!(f.axes, vec![Some(0.5), None]);
        assert_eq!(f.axis_codes, vec![0, 1]);
        assert!(f.buttons.is_empty() && f.hats.is_empty());
        assert_eq!(f.provenance, "simulated");
        assert_eq!(f.device, "RadioMaster T8L");
        assert_eq!(provenance_label(&json!({"kind":"simulated"})), "simulated");
        assert_eq!(provenance_label(&Value::Null), "unknown");
    }

    #[test]
    fn a_silent_source_goes_dead_after_250_ms_and_not_before() {
        let t0 = Instant::now();
        let mut l = Live::default();
        assert_eq!(l.source_badge(t0).tone, Tone::Dim);
        l.apply(
            ChainEvent::Frame(json!({"axes":[0.0],"health":"ok","provenance":"live"})),
            t0,
        );
        assert_eq!(l.source_badge(at(t0, 250)).tone, Tone::Ok);
        let dead = l.source_badge(at(t0, 251));
        assert_eq!(dead.tone, Tone::Crit);
        assert!(dead.label.contains("251 ms"), "{}", dead.label);
        // A new frame revives it.
        l.apply(
            ChainEvent::Frame(json!({"axes":[0.0],"health":"ok"})),
            at(t0, 300),
        );
        assert_eq!(l.source_badge(at(t0, 310)).tone, Tone::Ok);
    }

    #[test]
    fn a_frame_with_no_reading_is_a_warning_with_its_hint() {
        let t0 = Instant::now();
        let mut l = Live::default();
        l.apply(
            ChainEvent::Frame(json!({"health":"no_device","hint":"plug it in","axes":[null]})),
            t0,
        );
        let b = l.source_badge(at(t0, 10));
        assert_eq!(b.tone, Tone::Warn);
        assert!(b.label.contains("no_device") && b.label.contains("plug it in"));
    }

    #[test]
    fn rate_counts_the_last_second_only_and_the_logs_are_bounded() {
        let t0 = Instant::now();
        let mut l = Live::default();
        for i in 0..50 {
            l.apply(ChainEvent::Frame(json!({"axes":[]})), at(t0, i * 20));
        }
        assert_eq!(l.frame_rate(at(t0, 990)).round() as u32, 50);
        assert_eq!(l.frame_rate(at(t0, 5000)), 0.0);
        for i in 0..300 {
            l.apply(
                ChainEvent::Log {
                    kind: ChildKind::T8lLink,
                    line: i.to_string(),
                },
                t0,
            );
            l.apply(ChainEvent::Event(json!({"id": i})), t0);
        }
        assert_eq!(l.log.len(), LOG_LINES);
        assert_eq!(l.events.len(), EVENT_LOG);
        assert_eq!(l.log.back().map(|(_, s)| s.as_str()), Some("299"));
    }

    #[test]
    fn a_dead_child_is_recorded_as_a_status() {
        let mut l = Live::default();
        l.apply(
            ChainEvent::Child {
                kind: ChildKind::GamepadMap,
                status: ChildStatus::Exited(Some(2)),
            },
            Instant::now(),
        );
        assert_eq!(
            l.children[&ChildKind::GamepadMap],
            ChildStatus::Exited(Some(2))
        );
    }

    #[test]
    fn provenance_badge_names_simulated_data() {
        let mut l = Live::default();
        assert_eq!(l.provenance_badge().tone, Tone::Dim);
        l.apply(
            ChainEvent::Frame(json!({"provenance":"simulated"})),
            Instant::now(),
        );
        assert_eq!(l.provenance_badge().label, "simulated");
    }

    #[test]
    fn a_silent_mapper_beside_flowing_frames_is_called_out() {
        let t0 = Instant::now();
        let mut l = Live::default();
        assert_eq!(l.mapper_badge(t0).tone, Tone::Dim);
        l.apply(ChainEvent::Frame(json!({"axes":[0.0],"health":"ok"})), t0);
        let b = l.mapper_badge(at(t0, 10));
        assert_eq!(b.tone, Tone::Warn);
        assert!(b.label.contains("does not have"), "{}", b.label);
        l.apply(ChainEvent::Mapped(json!({"profile":"p"})), at(t0, 20));
        let b = l.mapper_badge(at(t0, 30));
        assert_eq!(
            (b.tone, b.label.as_str()),
            (Tone::Ok, "mapper ok, profile p")
        );
        // Frames stop and the mapper output goes stale: idle, not a mapper fault.
        assert_eq!(l.mapper_badge(at(t0, 900)).tone, Tone::Dim);
    }

    #[test]
    fn mapped_view_reads_the_xinput_shape() {
        let m = MappedView::from_value(
            &json!({"lx":0.5,"buttons":4096,"profile":"p","provenance":{"kind":"live"}}),
        );
        assert_eq!(
            (m.lx, m.buttons, m.profile.as_str(), m.provenance.as_str()),
            (0.5, 4096, "p", "live")
        );
    }
}
