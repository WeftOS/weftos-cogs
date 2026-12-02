//! cog-gamepad-map: deadzone, response curve, calibration and per-game profiles. ADR-191.
//!
//! Usage:
//!   cog-gamepad-map [--once] [--frames N] [--simulate] [--rate-hz HZ]
//!                   [--profile NAME] [--profiles-dir DIR]
//!                   [--bus SOCKET] [--name ID] [--source ID]
//!
//! Reads `gamepad.frame.v1` and `gamepad.profile.v1` JSON lines on stdin and writes one
//! `gamepad.mapped.v1` JSON line per mapped frame on stdout. Diagnostics go to stderr.
//! On Unix it also reads and publishes on the cogbus when `--bus` (or `WEFTOS_COGBUS`) is
//! set. This cog never runs a profile's launch command.

#[cfg(unix)]
mod bus;
mod input;
#[cfg(unix)]
mod link;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use cog_gamepad_map::engine::{Engine, Outcome, Skip};
use cog_gamepad_map::fs_store::FsStore;
use cog_gamepad_map::sim;
use serde_json::Value;

/// Something the main loop reacts to.
pub enum Event {
    Line(Vec<u8>),
    Oversized,
    Value(Value),
    /// A finite source (stdin or the simulator) has ended.
    SourceDone,
}

const HELP: &str = "cog-gamepad-map: applies deadzone, curve, calibration and a per-game profile\n\
\n\
usage: cog-gamepad-map [--once] [--frames N] [--simulate] [--rate-hz HZ]\n\
                       [--profile NAME] [--profiles-dir DIR] [--bus SOCKET] [--name ID] [--source ID]\n\
\n\
  --once --simulate   map one synthetic frame and exit\n\
  --once              map one frame read from stdin and exit\n\
  --frames N          exit after N mapped frames\n\
  --simulate          synthetic frames instead of stdin\n\
  --rate-hz HZ        simulator rate, 1 to 1000 (default 50)\n\
  --profile NAME      start on a stored profile (default: the built-in standard mapping)\n\
  --profiles-dir DIR  profile directory (default: <config dir>/weftos/gamepad-profiles)\n\
  --bus SOCKET        cogbus socket (Unix; also WEFTOS_COGBUS)\n\
  --name ID           source id published on the bus (default gamepad0)\n\
  --source ID         read frames only from this source id on the bus\n\
\n\
stdin: gamepad.frame.v1 and gamepad.profile.v1 JSON lines. stdout: gamepad.mapped.v1 JSON lines.\n";

#[derive(Debug, PartialEq)]
struct Config {
    frames: Option<u64>,
    simulate: bool,
    rate_hz: u32,
    profile: Option<String>,
    profiles_dir: Option<PathBuf>,
    bus: Option<String>,
    name: String,
    source: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Run(Config),
}

/// The source-id rule shared by `gamepad-in`, `gamepad-map` and `virtual-pad-out`: 1 to 64
/// characters of ASCII letters, digits, `.`, `_` and `-`. The id becomes the last segment of
/// a bus topic, so `*`, `/` and whitespace are refused.
fn valid_source(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A cogbus socket path: absolute, so it cannot depend on the working directory.
fn valid_bus(s: &str) -> bool {
    s.starts_with('/') && s.len() <= 4096
}

fn parse_args(args: &[String], bus_env: Option<String>) -> Result<Command, String> {
    let mut c = Config {
        frames: None,
        simulate: false,
        rate_hz: 50,
        profile: None,
        profiles_dir: None,
        bus: bus_env
            .filter(|s| !s.is_empty())
            .map(|v| {
                // The bus exists on Unix only; elsewhere the variable is not ours to judge.
                if !cfg!(unix) || valid_bus(&v) {
                    Ok(v)
                } else {
                    Err(format!(
                        "WEFTOS_COGBUS must be an absolute socket path, got {v:?}"
                    ))
                }
            })
            .transpose()?,
        name: "gamepad0".to_string(),
        source: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match a.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--once" => c.frames = Some(1),
            "--simulate" => c.simulate = true,
            "--frames" => {
                let n: u64 = value("--frames")?
                    .parse()
                    .map_err(|_| "--frames needs a whole number".to_string())?;
                // 0 means no limit, as the cog.toml default says.
                c.frames = (n > 0).then_some(n);
            }
            "--rate-hz" => {
                let n: u32 = value("--rate-hz")?
                    .parse()
                    .map_err(|_| "--rate-hz needs a whole number".to_string())?;
                if !(1..=1000).contains(&n) {
                    return Err("--rate-hz must be 1 to 1000".into());
                }
                c.rate_hz = n;
            }
            "--profile" => c.profile = Some(value("--profile")?),
            "--profiles-dir" => c.profiles_dir = Some(PathBuf::from(value("--profiles-dir")?)),
            "--bus" => {
                let v = value("--bus")?;
                // Empty keeps its old meaning: no bus.
                if cfg!(unix) && !v.is_empty() && !valid_bus(&v) {
                    return Err(format!("--bus must be an absolute socket path, got {v:?}"));
                }
                c.bus = Some(v).filter(|s| !s.is_empty());
            }
            "--name" => {
                let v = value("--name")?;
                if !valid_source(&v) {
                    return Err(format!(
                        "--name must be 1 to 64 characters of letters, digits, '.', '_' or '-', got {v:?}"
                    ));
                }
                c.name = v;
            }
            "--source" => {
                let v = value("--source")?;
                if !valid_source(&v) {
                    return Err(format!(
                        "--source must be 1 to 64 characters of letters, digits, '.', '_' or '-', got {v:?}"
                    ));
                }
                c.source = Some(v);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Command::Run(c))
}

fn spawn_stdin(tx: Sender<Event>) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let r = input::read_lines(stdin.lock(), input::MAX_LINE, |l| {
            let ev = match l {
                input::Line::Data(d) => Event::Line(d),
                input::Line::Oversized => Event::Oversized,
            };
            tx.send(ev).is_ok()
        });
        if let Err(e) = r {
            eprintln!("[gamepad-map] stdin: {e}");
        }
        let _ = tx.send(Event::SourceDone);
    });
}

fn spawn_sim(tx: Sender<Event>, rate_hz: u32, limit: Option<u64>) {
    std::thread::spawn(move || {
        let period = Duration::from_micros(1_000_000 / u64::from(rate_hz));
        let mut i = 0u64;
        while limit.is_none_or(|n| i < n) {
            let f = sim::frame(i);
            let v = serde_json::json!({
                "schema": cog_gamepad_map::wire::FRAME_SCHEMA,
                "axes": f.axes, "buttons": f.buttons, "hats": f.hats,
                "t_ns": f.t_ns, "provenance": f.provenance,
            });
            if tx.send(Event::Value(v)).is_err() {
                return;
            }
            i += 1;
            std::thread::sleep(period);
        }
        let _ = tx.send(Event::SourceDone);
    });
}

/// How many skip reasons are printed before only the final summary reports them.
const MAX_LOGGED_SKIPS: u32 = 5;

fn run(cfg: Config) -> ExitCode {
    let dir = cfg.profiles_dir.clone().or_else(FsStore::default_dir);
    let Some(dir) = dir else {
        eprintln!("[gamepad-map] no config directory on this platform; pass --profiles-dir");
        return ExitCode::from(2);
    };
    let mut engine = Engine::new(FsStore::new(dir));
    if let Some(p) = &cfg.profile {
        if let Err(e) = engine.select(p) {
            eprintln!("[gamepad-map] --profile: {e}");
            return ExitCode::from(2);
        }
    }
    eprintln!(
        "[gamepad-map] start (profile={}, simulate={}, bus={})",
        engine.profile_name(),
        cfg.simulate,
        cfg.bus.as_deref().unwrap_or("none")
    );

    let (tx, rx) = channel::<Event>();
    #[cfg(unix)]
    let out_queue = cfg.bus.clone().map(|path| {
        link::spawn(
            link::LinkConfig {
                path,
                name: cfg.name.clone(),
                source: cfg.source.clone(),
                subscribe: !cfg.simulate,
            },
            tx.clone(),
        )
    });
    #[cfg(not(unix))]
    if cfg.bus.is_some() {
        eprintln!("[gamepad-map] the cogbus is not available on this platform; using stdin and stdout only");
    }
    // The bus keeps the cog alive after stdin ends; the simulator and a bare pipe do not.
    #[cfg(unix)]
    let keep_alive = out_queue.is_some() && !cfg.simulate;
    #[cfg(not(unix))]
    let keep_alive = false;

    if cfg.simulate {
        spawn_sim(tx.clone(), cfg.rate_hz, cfg.frames);
    } else {
        spawn_stdin(tx.clone());
    }
    drop(tx);

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut logged = 0u32;
    #[cfg(unix)]
    let mut dropped = 0u64;
    let mut exit = ExitCode::SUCCESS;
    while let Ok(ev) = rx.recv() {
        let outcome = match ev {
            Event::Line(l) => engine.handle_line(&l),
            Event::Value(v) => engine.handle_value(v),
            Event::Oversized => {
                engine.count_oversized();
                continue;
            }
            Event::SourceDone => {
                if keep_alive {
                    continue;
                }
                break;
            }
        };
        match outcome {
            Outcome::Mapped(m) => {
                let line = m.to_line();
                if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                    break; // the reader of our stdout has gone away
                }
                #[cfg(unix)]
                if let Some(q) = &out_queue {
                    let o = link::Outgoing {
                        t_ns: m.t_ns,
                        body: serde_json::to_value(&m).unwrap_or(Value::Null),
                    };
                    if q.try_send(o).is_err() {
                        dropped += 1;
                    }
                }
                if cfg.frames.is_some_and(|n| engine.stats().mapped >= n) {
                    break;
                }
            }
            Outcome::ProfileApplied(n) => eprintln!("[gamepad-map] profile: now {n}"),
            Outcome::Skipped(s) => {
                // Counted in the stats either way; only the first few are worth a line.
                let always = matches!(s, Skip::Profile(_));
                // Another cog's message on a shared pipe: counted, never logged, and it
                // does not use up the log budget of the skips that are worth a line.
                if matches!(s, Skip::Foreign(_)) {
                    continue;
                }
                if always || logged < MAX_LOGGED_SKIPS {
                    logged += 1;
                    match s {
                        Skip::Malformed(w) => eprintln!("[gamepad-map] skipped input: {w}"),
                        Skip::Foreign(_) => unreachable!("skipped above"),
                        Skip::NoReading(h) => {
                            eprintln!("[gamepad-map] dropped a frame with health {h:?}");
                        }
                        Skip::Unmappable(e) => eprintln!("[gamepad-map] skipped frame: {e}"),
                        Skip::Profile(e) => eprintln!("[gamepad-map] profile refused: {e}"),
                    }
                }
            }
        }
    }
    #[cfg(unix)]
    let summary = {
        let mut v = serde_json::to_value(engine.stats()).unwrap_or(Value::Null);
        v["bus_dropped"] = dropped.into();
        v
    };
    #[cfg(not(unix))]
    let summary = serde_json::to_value(engine.stats()).unwrap_or(Value::Null);
    eprintln!(
        "{}",
        serde_json::json!({"event": "summary", "cog": "gamepad-map", "stats": summary})
    );
    if cfg.simulate && engine.stats().mapped == 0 {
        exit = ExitCode::FAILURE;
    }
    exit
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args, std::env::var("WEFTOS_COGBUS").ok()) {
        Ok(Command::Help) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Command::Run(cfg)) => run(cfg),
        Err(e) => {
            eprintln!("[gamepad-map] {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn once_and_simulate_parse() {
        let Ok(Command::Run(c)) = parse_args(&args(&["--once", "--simulate"]), None) else {
            panic!("parse")
        };
        assert_eq!((c.frames, c.simulate, c.rate_hz), (Some(1), true, 50));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for a in [
            &["--exec", "sh"][..],
            &["--frames"],
            &["--frames", "x"],
            &["--rate-hz", "0"],
            &["--rate-hz", "5000"],
            &["--name", "Bad Name"],
            &["--source", ""],
            &["--source", "*"],
            &["--source", "a/b"],
            &["--name", "*"],
            &["--profile"],
        ] {
            assert!(parse_args(&args(a), None).is_err(), "{a:?}");
        }
    }

    /// The same source-id rule as gamepad-in and virtual-pad-out; keep the three tables equal.
    #[test]
    fn source_id_rule_is_the_one_all_three_cogs_share() {
        for ok in ["default", "pad.1", "Radio_T8L-2", "a", &"a".repeat(64)] {
            assert!(valid_source(ok), "{ok}");
            assert!(parse_args(&args(&["--source", ok]), None).is_ok(), "{ok}");
            assert!(parse_args(&args(&["--name", ok]), None).is_ok(), "{ok}");
        }
        for bad in ["", "*", "a/b", "a b", "é", "a:b", &"a".repeat(65)] {
            assert!(!valid_source(bad), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn bus_must_be_an_absolute_path_from_the_flag_or_the_environment() {
        for bad in ["relative.sock", "./x", "sock", " /x"] {
            assert!(
                parse_args(&args(&["--bus", bad]), None).is_err(),
                "--bus {bad}"
            );
            assert!(parse_args(&[], Some(bad.to_string())).is_err(), "env {bad}");
        }
        let Ok(Command::Run(c)) = parse_args(&args(&["--bus", "/run/weftos/bus.sock"]), None)
        else {
            panic!("parse")
        };
        assert_eq!(c.bus.as_deref(), Some("/run/weftos/bus.sock"));
        let Ok(Command::Run(c)) = parse_args(&args(&["--bus", ""]), Some("/x".into())) else {
            panic!("parse")
        };
        assert_eq!(c.bus, None, "an empty --bus still means no bus");
    }

    #[test]
    fn bus_comes_from_the_environment_unless_empty() {
        let Ok(Command::Run(c)) = parse_args(&[], Some("/run/bus".into())) else {
            panic!("parse")
        };
        assert_eq!(c.bus.as_deref(), Some("/run/bus"));
        let Ok(Command::Run(c)) = parse_args(&[], Some(String::new())) else {
            panic!("parse")
        };
        assert_eq!(c.bus, None);
    }
}
