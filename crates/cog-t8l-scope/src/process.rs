//! Phase 1 transport: the cogs as child processes, talked to over stdin and stdout as JSON
//! lines. The scope is the pipe between them: it reads each child's stdout, shows it, and
//! writes the frames on to the next child's stdin.
//!
//! ```text
//! cog-t8l-link --channels  --\
//!                             >-- scope --> cog-gamepad-map --> scope --> cog-virtual-pad-out
//! cog-gamepad-in -----------/
//! ```
//!
//! A child that ends is reported as a [`ChildStatus`]; it never takes the scope down. On
//! [`Chain::stop`] (and on drop) the sources are killed first, so `gamepad-map` and
//! `virtual-pad-out` see end of input and neutralise the pad; whatever is still alive after
//! a short wait is killed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant};

use cog_gamepad_map::profile::Profile;
use cog_t8l_link::wire::parse_command_value;
use serde_json::Value;

use crate::chain::{
    Chain, ChainConfig, ChainError, ChainEvent, ChildKind, ChildStatus, FrameSource, LinkSource,
    VirtualOut, classify_line, profile_message,
};
use crate::library::validated;

/// Longest line read from a child; longer lines are dropped.
const MAX_LINE: usize = 64 * 1024;
/// Lines queued for one child's stdin before further messages are dropped.
const INPUT_QUEUE: usize = 256;
/// How long stop waits for the chain to wind down before killing what is left.
const STOP_GRACE: Duration = Duration::from_millis(500);
/// Longest stderr line kept in the log.
const LOG_CHARS: usize = 300;

struct Running {
    kind: ChildKind,
    child: Child,
    reported: bool,
}

struct Run {
    children: Vec<Running>,
    inputs: HashMap<ChildKind, SyncSender<String>>,
    rx: Receiver<ChainEvent>,
}

/// The chain as child processes.
pub struct ProcessChain {
    dir: PathBuf,
    run: Option<Run>,
}

impl ProcessChain {
    /// A chain that looks for the cog binaries in `dir`.
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, run: None }
    }

    /// The directory of the running executable, where the cog binaries are expected by
    /// default.
    #[must_use]
    pub fn default_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// The directory searched for cog binaries.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn locate(&self, kind: ChildKind) -> Result<PathBuf, ChainError> {
        let path = self.dir.join(kind.binary());
        if path.is_file() {
            Ok(path)
        } else {
            Err(ChainError::BinaryMissing {
                cog: kind.cog(),
                searched: self.dir.display().to_string(),
            })
        }
    }
}

/// The cogs a config needs, with their arguments, in chain order.
fn plan(cfg: &ChainConfig) -> Vec<(ChildKind, Vec<String>)> {
    let mut out = Vec::new();
    if let Some(link) = &cfg.link {
        let mut a: Vec<String> = match link {
            LinkSource::Simulate => vec!["--simulate".into()],
            LinkSource::Port(p) => vec!["--device".into(), p.clone()],
        };
        if cfg.link_channels() {
            a.push("--channels".into());
        }
        out.push((ChildKind::T8lLink, a));
    }
    if let FrameSource::GamepadIn { simulate } = &cfg.frames {
        out.push((
            ChildKind::GamepadIn,
            if *simulate {
                vec!["--simulate".into()]
            } else {
                vec![]
            },
        ));
    }
    out.push((ChildKind::GamepadMap, vec![]));
    match cfg.virtual_out {
        VirtualOut::Off => {}
        VirtualOut::DryRun => out.push((ChildKind::VirtualPadOut, vec!["--dry-run".into()])),
        VirtualOut::Live => out.push((ChildKind::VirtualPadOut, vec![])),
    }
    out
}

/// Call `f` with each line (without its newline) until end of input or `f` says stop. A
/// line longer than [`MAX_LINE`] is discarded whole.
fn for_each_line(r: impl Read, mut f: impl FnMut(&str) -> bool) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match (&mut r)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.last() != Some(&b'\n') && buf.len() > MAX_LINE {
            let mut skip = Vec::new();
            loop {
                skip.clear();
                match r.read_until(b'\n', &mut skip) {
                    Ok(0) | Err(_) => return,
                    Ok(_) if skip.last() == Some(&b'\n') => break,
                    Ok(_) => {}
                }
            }
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim();
        if !text.is_empty() && !f(text) {
            return;
        }
    }
}

fn spawn(kind: ChildKind, path: &Path, args: &[String]) -> Result<Child, ChainError> {
    let mut cmd = Command::new(path);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console window per cog.
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().map_err(|e| ChainError::Spawn {
        cog: kind.cog(),
        why: e.to_string(),
    })
}

/// Write queued lines to a child's stdin until the queue closes or the child goes away.
fn writer(mut stdin: ChildStdin, rx: Receiver<String>) {
    for line in rx {
        if writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .is_err()
        {
            return;
        }
    }
}

type Forward = Option<SyncSender<String>>;

fn reader(kind: ChildKind, out: impl Read + Send + 'static, tx: Sender<ChainEvent>, next: Forward) {
    std::thread::spawn(move || {
        for_each_line(out, |line| {
            let ev = classify_line(kind, line);
            if let (Some(ChainEvent::Frame(_) | ChainEvent::Mapped(_)), Some(n)) = (&ev, &next) {
                // A stream: a full queue drops the frame rather than stalling the reader.
                let _ = n.try_send(line.to_string());
            }
            let ev = ev.unwrap_or_else(|| ChainEvent::Log {
                kind,
                line: format!("stdout: {}", truncate(line)),
            });
            tx.send(ev).is_ok()
        });
    });
}

fn truncate(s: &str) -> String {
    s.chars().take(LOG_CHARS).collect()
}

fn log_reader(kind: ChildKind, err: impl Read + Send + 'static, tx: Sender<ChainEvent>) {
    std::thread::spawn(move || {
        for_each_line(err, |line| {
            tx.send(ChainEvent::Log {
                kind,
                line: truncate(line),
            })
            .is_ok()
        });
    });
}

impl Chain for ProcessChain {
    fn start(&mut self, cfg: &ChainConfig) -> Result<(), ChainError> {
        cfg.validate()?;
        self.stop();
        let steps = plan(cfg);
        let paths: Vec<PathBuf> = steps
            .iter()
            .map(|(k, _)| self.locate(*k))
            .collect::<Result<_, _>>()?;

        let (tx, rx) = channel();
        // Queues for the children that are fed by the scope.
        let mut inputs: HashMap<ChildKind, SyncSender<String>> = HashMap::new();
        let mut receivers: HashMap<ChildKind, Receiver<String>> = HashMap::new();
        for (kind, _) in &steps {
            let (q, r) = sync_channel(INPUT_QUEUE);
            inputs.insert(*kind, q);
            receivers.insert(*kind, r);
        }
        let mut run = Run {
            children: Vec::new(),
            inputs: HashMap::new(),
            rx,
        };
        for ((kind, args), path) in steps.iter().zip(&paths) {
            let mut child = match spawn(*kind, path, args) {
                Ok(c) => c,
                Err(e) => {
                    // Nothing stays running after a failed start.
                    run.inputs = inputs;
                    self.run = Some(run);
                    self.stop();
                    return Err(e);
                }
            };
            let stdin = child.stdin.take().expect("stdin is piped");
            let stdout = child.stdout.take().expect("stdout is piped");
            let stderr = child.stderr.take().expect("stderr is piped");
            let q = receivers.remove(kind).expect("a queue per step");
            std::thread::spawn(move || writer(stdin, q));
            let next: Forward = match kind {
                ChildKind::T8lLink | ChildKind::GamepadIn => {
                    inputs.get(&ChildKind::GamepadMap).cloned()
                }
                ChildKind::GamepadMap => inputs.get(&ChildKind::VirtualPadOut).cloned(),
                ChildKind::VirtualPadOut => None,
            };
            reader(*kind, stdout, tx.clone(), next);
            log_reader(*kind, stderr, tx.clone());
            run.children.push(Running {
                kind: *kind,
                child,
                reported: false,
            });
            let _ = tx.send(ChainEvent::Child {
                kind: *kind,
                status: ChildStatus::Running,
            });
        }
        run.inputs = inputs;
        self.run = Some(run);
        Ok(())
    }

    fn stop(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        // Sources first, so the rest of the chain sees end of input and winds down.
        for r in run
            .children
            .iter_mut()
            .filter(|r| matches!(r.kind, ChildKind::T8lLink | ChildKind::GamepadIn))
        {
            let _ = r.child.kill();
            let _ = r.child.wait();
        }
        run.inputs.clear();
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline
            && run
                .children
                .iter_mut()
                .any(|r| matches!(r.child.try_wait(), Ok(None)))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        for r in &mut run.children {
            if matches!(r.child.try_wait(), Ok(None)) {
                let _ = r.child.kill();
            }
            let _ = r.child.wait();
        }
    }

    fn is_running(&self) -> bool {
        self.run.is_some()
    }

    fn poll(&mut self) -> Vec<ChainEvent> {
        let Some(run) = self.run.as_mut() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(ev) = run.rx.try_recv() {
            out.push(ev);
        }
        for r in &mut run.children {
            if r.reported {
                continue;
            }
            if let Ok(Some(status)) = r.child.try_wait() {
                r.reported = true;
                out.push(ChainEvent::Child {
                    kind: r.kind,
                    status: ChildStatus::Exited(status.code()),
                });
            }
        }
        out
    }

    fn send_command(&mut self, cmd: &Value) -> Result<(), ChainError> {
        parse_command_value(cmd)
            .map_err(|r| ChainError::Refused(format!("{}: {}", r.reason, r.detail)))?;
        self.queue(ChildKind::T8lLink, cmd.to_string())
    }

    fn send_profile(&mut self, name: &str, profile: &Profile) -> Result<(), ChainError> {
        let profile = validated(profile).map_err(|e| ChainError::Refused(e.to_string()))?;
        self.queue(
            ChildKind::GamepadMap,
            profile_message(name, &profile).to_string(),
        )
    }

    fn describe(&self) -> &'static str {
        "child processes (JSON lines on stdin/stdout)"
    }
}

impl ProcessChain {
    fn queue(&mut self, kind: ChildKind, line: String) -> Result<(), ChainError> {
        let run = self.run.as_mut().ok_or(ChainError::NotRunning)?;
        let q = run.inputs.get(&kind).ok_or(ChainError::NoInput(kind))?;
        q.try_send(line).map_err(|e| match e {
            std::sync::mpsc::TrySendError::Full(_) => ChainError::QueueFull(kind),
            std::sync::mpsc::TrySendError::Disconnected(_) => ChainError::NoInput(kind),
        })
    }
}

impl Drop for ProcessChain {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(link: Option<LinkSource>, frames: FrameSource, v: VirtualOut) -> ChainConfig {
        ChainConfig {
            link,
            frames,
            virtual_out: v,
        }
    }

    #[test]
    fn the_plan_follows_the_chain_order_and_arguments() {
        let p = plan(&cfg(
            Some(LinkSource::Simulate),
            FrameSource::T8lChannels,
            VirtualOut::DryRun,
        ));
        assert_eq!(
            p,
            vec![
                (
                    ChildKind::T8lLink,
                    vec!["--simulate".to_string(), "--channels".into()]
                ),
                (ChildKind::GamepadMap, vec![]),
                (ChildKind::VirtualPadOut, vec!["--dry-run".to_string()]),
            ]
        );
        let p = plan(&cfg(
            Some(LinkSource::Port("COM3".into())),
            FrameSource::GamepadIn { simulate: true },
            VirtualOut::Off,
        ));
        assert_eq!(
            p[0],
            (
                ChildKind::T8lLink,
                vec!["--device".to_string(), "COM3".into()]
            )
        );
        assert_eq!(p[1], (ChildKind::GamepadIn, vec!["--simulate".to_string()]));
        assert_eq!(p[2].0, ChildKind::GamepadMap);
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn a_missing_binary_refuses_to_start_and_names_the_cog_and_the_dir() {
        let mut c = ProcessChain::new(PathBuf::from("/nonexistent-cogs-dir"));
        let err = c
            .start(&cfg(
                Some(LinkSource::Simulate),
                FrameSource::T8lChannels,
                VirtualOut::Off,
            ))
            .expect_err("no binaries");
        match err {
            ChainError::BinaryMissing { cog, searched } => {
                assert_eq!(cog, "t8l-link");
                assert!(searched.contains("nonexistent-cogs-dir"));
            }
            other => panic!("wrong error: {other:?}"),
        }
        assert!(!c.is_running(), "a refused start leaves nothing running");
    }

    #[test]
    fn an_invalid_config_is_refused_before_looking_for_binaries() {
        let mut c = ProcessChain::new(PathBuf::from("/nonexistent-cogs-dir"));
        assert_eq!(
            c.start(&cfg(None, FrameSource::None, VirtualOut::Off)),
            Err(ChainError::EmptyConfig)
        );
    }

    #[test]
    fn sending_without_a_run_says_so_and_a_bad_command_is_refused_with_the_cogs_reason() {
        let mut c = ProcessChain::new(PathBuf::from("."));
        assert_eq!(
            c.send_command(&serde_json::json!({"id":"a","cmd":"version"})),
            Err(ChainError::NotRunning)
        );
        let Err(ChainError::Refused(m)) =
            c.send_command(&serde_json::json!({"id":"a","cmd":"bind","param_num":4}))
        else {
            panic!("an argument to bind must be refused");
        };
        assert!(m.starts_with("invalid_argument"), "{m}");
        assert_eq!(
            c.send_profile("x", &Profile::standard()),
            Err(ChainError::NotRunning)
        );
    }

    #[test]
    fn lines_longer_than_the_limit_are_dropped_and_reading_continues() {
        let mut data = String::from("first\n");
        data.push_str(&"x".repeat(MAX_LINE + 10));
        data.push_str("\nlast\n");
        let mut got = Vec::new();
        for_each_line(data.as_bytes(), |l| {
            got.push(l.to_string());
            true
        });
        assert_eq!(got, ["first", "last"]);
    }
}
