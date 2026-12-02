//! The chain the scope drives, behind a trait so the transport can change.
//!
//! The chain is `t8l-link` (or `gamepad-in`) into `gamepad-map` into `virtual-pad-out`. The
//! scope never talks to hardware: a [`Chain`] starts the cogs, relays their JSON lines and
//! reports what came out as [`ChainEvent`]s. Phase 1 is child processes
//! ([`ProcessChain`](crate::process::ProcessChain)); the in-process chain
//! ([`InProcChain`](crate::inproc::InProcChain)) serves the browser and the tests. A cogbus
//! transport can implement the same trait later.

use std::fmt;

use cog_gamepad_map::profile::{Profile, SCHEMA as PROFILE_SCHEMA};
use serde_json::{Value, json};

/// One cog in the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChildKind {
    T8lLink,
    GamepadIn,
    GamepadMap,
    VirtualPadOut,
}

impl ChildKind {
    /// Every kind, in chain order.
    pub const ALL: [ChildKind; 4] = [
        ChildKind::T8lLink,
        ChildKind::GamepadIn,
        ChildKind::GamepadMap,
        ChildKind::VirtualPadOut,
    ];

    /// The cog's name, as the manifest and the guide use it.
    #[must_use]
    pub fn cog(self) -> &'static str {
        match self {
            Self::T8lLink => "t8l-link",
            Self::GamepadIn => "gamepad-in",
            Self::GamepadMap => "gamepad-map",
            Self::VirtualPadOut => "virtual-pad-out",
        }
    }

    /// The file name of the cog's binary on this platform.
    #[must_use]
    pub fn binary(self) -> String {
        let ext = if cfg!(windows) { ".exe" } else { "" };
        format!("cog-{}{ext}", self.cog())
    }
}

/// Where a child stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildStatus {
    Running,
    /// The child ended; the code is `None` when a signal ended it.
    Exited(Option<i32>),
    /// The child never started; the text says why.
    FailedToStart(String),
}

impl fmt::Display for ChildStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running => f.write_str("running"),
            Self::Exited(Some(c)) => write!(f, "exited with code {c}"),
            Self::Exited(None) => f.write_str("ended by a signal"),
            Self::FailedToStart(why) => write!(f, "did not start: {why}"),
        }
    }
}

/// Something the chain reports. Bodies are the schema bodies, with any bus envelope removed.
#[derive(Debug, Clone, PartialEq)]
pub enum ChainEvent {
    /// `t8l.state.v1`.
    State(Value),
    /// `t8l.event.v1`.
    Event(Value),
    /// `gamepad.frame.v1`, the raw input.
    Frame(Value),
    /// `gamepad.mapped.v1`, the mapper's output.
    Mapped(Value),
    /// A `virtual-pad-out` event line (`ready`, `neutralised`, `ended`, ...).
    Pad(Value),
    /// An XInput report `virtual-pad-out` printed (`{"event":"report",...}`, with `--dry-run`).
    PadReport(Value),
    /// A child changed status. A death is a status, never a crash.
    Child {
        kind: ChildKind,
        status: ChildStatus,
    },
    /// A line a child wrote to stderr.
    Log { kind: ChildKind, line: String },
}

/// Where the T8L is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkSource {
    /// The radio simulator inside `t8l-link`; no hardware.
    Simulate,
    /// A serial port path (`/dev/cu.usbmodem...`, `COM3`).
    Port(String),
}

/// Where controller frames come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameSource {
    /// `t8l-link --channels`: the radio's own channel stream.
    T8lChannels,
    /// `gamepad-in`: any HID pad. `simulate` runs its synthetic pad.
    GamepadIn { simulate: bool },
    /// The browser Gamepad API (wasm only).
    Browser,
    /// No frames: the Device tab only.
    None,
}

/// What the virtual pad does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualOut {
    Off,
    /// `--dry-run`: print the XInput reports, send nothing.
    DryRun,
    /// A real virtual controller (Windows).
    Live,
}

/// A chain to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainConfig {
    pub link: Option<LinkSource>,
    pub frames: FrameSource,
    pub virtual_out: VirtualOut,
}

/// Why a chain config or an operation was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChainError {
    /// The config asks for nothing useful.
    EmptyConfig,
    /// The frame source needs a link that was not asked for, or two sources would share one
    /// mapper.
    InvalidConfig(String),
    /// A cog binary was not found.
    BinaryMissing { cog: &'static str, searched: String },
    /// A cog could not be started.
    Spawn { cog: &'static str, why: String },
    /// The chain is not running.
    NotRunning,
    /// The transport cannot do this (the text says what and why).
    Unsupported(String),
    /// A child's input queue is full; the message was not sent.
    QueueFull(ChildKind),
    /// The child has no input to write to.
    NoInput(ChildKind),
    /// A command or profile the cogs would refuse.
    Refused(String),
}

impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyConfig => f.write_str("nothing to start: pick a radio or a controller"),
            Self::InvalidConfig(m) | Self::Unsupported(m) | Self::Refused(m) => f.write_str(m),
            Self::BinaryMissing { cog, searched } => {
                write!(f, "cog-{cog} not found in {searched} (use --cogs-dir)")
            }
            Self::Spawn { cog, why } => write!(f, "cog-{cog} did not start: {why}"),
            Self::NotRunning => f.write_str("the chain is not running"),
            Self::QueueFull(k) => write!(f, "{} is not keeping up; message dropped", k.cog()),
            Self::NoInput(k) => write!(f, "{} is not running", k.cog()),
        }
    }
}

impl std::error::Error for ChainError {}

impl ChainConfig {
    /// Check the config before anything starts.
    ///
    /// # Errors
    /// [`ChainError::EmptyConfig`] when there is neither a link nor a frame source;
    /// [`ChainError::InvalidConfig`] for `t8l-link` channels without a link, or a second
    /// frame source beside the radio's own channels.
    pub fn validate(&self) -> Result<(), ChainError> {
        match (&self.link, &self.frames) {
            (None, FrameSource::None) => Err(ChainError::EmptyConfig),
            (None, FrameSource::T8lChannels) => Err(ChainError::InvalidConfig(
                "the radio's channel stream needs a radio or the simulator".into(),
            )),
            _ => Ok(()),
        }
    }

    /// Whether `t8l-link` runs with `--channels`.
    #[must_use]
    pub fn link_channels(&self) -> bool {
        self.frames == FrameSource::T8lChannels
    }
}

/// The transport to the cogs.
pub trait Chain {
    /// Start the cogs the config names. Starting twice stops the first run.
    ///
    /// # Errors
    /// Anything [`ChainConfig::validate`] refuses, a missing binary, or a spawn failure;
    /// nothing is left running then.
    fn start(&mut self, cfg: &ChainConfig) -> Result<(), ChainError>;

    /// Stop every child. Safe to call when nothing runs.
    fn stop(&mut self);

    /// Whether a run is active.
    fn is_running(&self) -> bool;

    /// What happened since the last call. Never blocks.
    fn poll(&mut self) -> Vec<ChainEvent>;

    /// Send one `t8l.cmd.v1` body to `t8l-link`.
    ///
    /// # Errors
    /// [`ChainError::NotRunning`], [`ChainError::NoInput`], [`ChainError::QueueFull`], or a
    /// refusal from the command parser.
    fn send_command(&mut self, cmd: &Value) -> Result<(), ChainError>;

    /// Make `profile` the mapper's active profile, under `name`, without storing it.
    ///
    /// # Errors
    /// As [`Chain::send_command`].
    fn send_profile(&mut self, name: &str, profile: &Profile) -> Result<(), ChainError>;

    /// A short label for the transport, shown in the status bar.
    fn describe(&self) -> &'static str;
}

/// The `gamepad.profile.v1` `replace` message that activates `profile` as `name` in the
/// mapper without persisting it (the scope's own library does the persisting).
#[must_use]
pub fn profile_message(name: &str, profile: &Profile) -> Value {
    json!({
        "schema": PROFILE_SCHEMA,
        "op": "replace",
        "name": name,
        "profile": serde_json::to_value(profile).expect("a profile is plain data"),
        "persist": false,
    })
}

/// Sort one stdout line of a cog into the event it carries. A bus envelope
/// (`{"topic","schema","body"}`) is opened; `None` is a line that is not a message of ours.
#[must_use]
pub fn classify_line(kind: ChildKind, line: &str) -> Option<ChainEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    let schema = v.get("schema").and_then(Value::as_str);
    match kind {
        ChildKind::VirtualPadOut => match v.get("event").and_then(Value::as_str) {
            Some("report") => Some(ChainEvent::PadReport(v)),
            Some(_) => Some(ChainEvent::Pad(v)),
            None => None,
        },
        ChildKind::GamepadMap => {
            (schema == Some("gamepad.mapped.v1")).then_some(ChainEvent::Mapped(v))
        }
        ChildKind::T8lLink | ChildKind::GamepadIn => {
            let body = v.get("body").cloned().unwrap_or_else(|| v.clone());
            match schema {
                Some("t8l.state.v1") => Some(ChainEvent::State(body)),
                Some("t8l.event.v1") => Some(ChainEvent::Event(body)),
                Some("gamepad.frame.v1") => Some(ChainEvent::Frame(body)),
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_refuses_the_unusable() {
        let cfg = |link, frames| ChainConfig {
            link,
            frames,
            virtual_out: VirtualOut::Off,
        };
        assert_eq!(
            cfg(None, FrameSource::None).validate(),
            Err(ChainError::EmptyConfig)
        );
        assert!(matches!(
            cfg(None, FrameSource::T8lChannels).validate(),
            Err(ChainError::InvalidConfig(_))
        ));
        assert!(
            cfg(Some(LinkSource::Simulate), FrameSource::T8lChannels)
                .validate()
                .is_ok()
        );
        assert!(
            cfg(None, FrameSource::GamepadIn { simulate: true })
                .validate()
                .is_ok()
        );
        assert!(
            cfg(Some(LinkSource::Simulate), FrameSource::None)
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn lines_are_sorted_by_schema_and_envelopes_are_opened() {
        let env = r#"{"topic":"radio.t8l.state","schema":"t8l.state.v1","source":"t8l0","t_ms":1,"body":{"connected":true}}"#;
        assert_eq!(
            classify_line(ChildKind::T8lLink, env),
            Some(ChainEvent::State(json!({"connected": true})))
        );
        let frame = r#"{"schema":"gamepad.frame.v1","axes":[0.5]}"#;
        assert!(matches!(
            classify_line(ChildKind::GamepadIn, frame),
            Some(ChainEvent::Frame(_))
        ));
        let mapped = r#"{"schema":"gamepad.mapped.v1","lx":0.0}"#;
        assert!(matches!(
            classify_line(ChildKind::GamepadMap, mapped),
            Some(ChainEvent::Mapped(_))
        ));
        assert!(matches!(
            classify_line(ChildKind::VirtualPadOut, r#"{"event":"ready"}"#),
            Some(ChainEvent::Pad(_))
        ));
        assert!(matches!(
            classify_line(
                ChildKind::VirtualPadOut,
                r#"{"event":"report","report":{"buttons":0}}"#
            ),
            Some(ChainEvent::PadReport(_))
        ));
        assert_eq!(classify_line(ChildKind::VirtualPadOut, r#"{"lx":0}"#), None);
        // Not ours: banner text, another cog's schema, malformed JSON.
        assert_eq!(classify_line(ChildKind::T8lLink, "starting up"), None);
        assert_eq!(classify_line(ChildKind::T8lLink, mapped), None);
        assert_eq!(classify_line(ChildKind::GamepadMap, frame), None);
    }

    #[test]
    fn the_profile_message_round_trips_through_the_mapper_schema() {
        let mut p = Profile::standard();
        p.description = Some("x".into());
        let msg = profile_message("game", &p);
        assert_eq!(msg["persist"], false);
        let parsed = cog_gamepad_map::wire::ProfileMsg::from_value(msg).expect("a valid message");
        assert_eq!(parsed.parsed_profile().expect("valid"), Some(p));
    }
}
