//! cog-virtual-pad-out: presents `gamepad.mapped.v1` frames to Windows as a virtual Xbox 360
//! (XInput) controller, and neutralises the pad when input stalls or ends.
//!
//!   ... | cog-virtual-pad-out                  # JSON lines on stdin, every platform
//!   cog-virtual-pad-out --dry-run              # print the XInput reports, send nothing
//!   cog-virtual-pad-out --probe                # report whether a backend is present
//!
//! On Unix the cog also reads `input.gamepad.mapped/<source>` from the cogbus when
//! `WEFTOS_COGBUS` (or `--bus`) names a socket. The virtual device exists only on Windows.

mod backend;
#[cfg(unix)]
mod bus;
#[cfg(unix)]
mod bus_input;
mod guide;
#[cfg(windows)]
mod vigem;

use cog_virtual_pad_out::driver::{Driver, Notice, Reason};
use cog_virtual_pad_out::input::{pump_lines, Event};
use cog_virtual_pad_out::pad::{DryRunPad, VirtualPad};
use serde_json::{json, Value};
use std::io::Write;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

const TAG: &str = "virtual-pad-out";
const DEFAULT_TIMEOUT_MS: u64 = 250;
const EXIT_USAGE: i32 = 2;
const EXIT_NO_BACKEND: i32 = 3;

const HELP: &str = "cog-virtual-pad-out: present gamepad.mapped.v1 frames as a virtual Xbox 360 controller (Windows, ViGEmBus)

usage: ... | cog-virtual-pad-out [--timeout-ms N] [--source NAME] [--bus PATH]
       cog-virtual-pad-out --dry-run [--timeout-ms N]
       cog-virtual-pad-out --probe
       cog-virtual-pad-out --guide
       cog-virtual-pad-out --help

  --timeout-ms N   neutralise the pad when no valid frame arrives for N ms (20..=10000, default 250)
  --dry-run        print the XInput report for each frame instead of sending it (any platform)
  --probe          print whether a virtual-pad backend is present and exit 0
  --guide          print the guide bundle as JSON and exit
  --source NAME    cogbus source to read, default * (Unix only)
  --bus PATH       cogbus socket; default $WEFTOS_COGBUS (Unix only)

Input is one JSON object per line on stdin. End of input neutralises the pad.
Exit 2: bad usage. Exit 3: no virtual-pad backend here (use --dry-run).";

#[derive(Debug, PartialEq, Eq)]
struct Config {
    dry_run: bool,
    probe: bool,
    help: bool,
    guide: bool,
    timeout: Duration,
    source: String,
    bus: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config {
        dry_run: false,
        probe: false,
        help: false,
        guide: false,
        timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
        source: "*".into(),
        bus: std::env::var("WEFTOS_COGBUS")
            .ok()
            .filter(|s| !s.is_empty()),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--help" | "-h" => cfg.help = true,
            "--dry-run" => cfg.dry_run = true,
            "--probe" => cfg.probe = true,
            "--guide" => cfg.guide = true,
            "--timeout-ms" => {
                let v = value()?;
                let ms: u64 =
                    v.parse()
                        .ok()
                        .filter(|n| (20..=10_000).contains(n))
                        .ok_or(format!(
                            "--timeout-ms must be an integer 20..=10000, got {v:?}"
                        ))?;
                cfg.timeout = Duration::from_millis(ms);
            }
            "--source" => {
                let v = value()?;
                let ok = !v.is_empty()
                    && v.len() <= 64
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_.*".contains(c));
                if !ok {
                    return Err(format!("--source must be a short name or *, got {v:?}"));
                }
                cfg.source = v;
            }
            "--bus" => {
                let v = value()?;
                if !v.starts_with('/') {
                    return Err(format!("--bus must be an absolute socket path, got {v:?}"));
                }
                cfg.bus = Some(v);
            }
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    if cfg.dry_run && cfg.probe {
        return Err("--dry-run and --probe are exclusive".into());
    }
    Ok(cfg)
}

fn emit(v: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{v}")?;
    out.flush()
}

fn notice_json(n: &Notice) -> Value {
    match n {
        Notice::Started => json!({"event": "started"}),
        Notice::Neutralised(r) => json!({"event": "neutralised", "reason": r.as_str()}),
        Notice::PadError(e) => json!({"event": "pad_error", "error": e}),
    }
}

fn run(cfg: &Config, pad: Box<dyn VirtualPad>) -> i32 {
    let mut driver = Driver::new(pad, cfg.timeout);
    let _ = emit(&json!({"event": "ready", "backend": driver.backend(),
                         "timeout_ms": cfg.timeout.as_millis() as u64}));
    let (tx, rx) = channel();
    let mut open_inputs = 1usize;
    {
        let tx = tx.clone();
        std::thread::spawn(move || pump_lines(std::io::stdin().lock(), &tx));
    }
    #[cfg(unix)]
    if let Some(path) = cfg.bus.clone() {
        // The bus never ends: the run continues after stdin does.
        open_inputs += 1;
        bus_input::spawn(path, cfg.source.clone(), tx.clone());
    }
    drop(tx);

    let origin = Instant::now();
    let tick = (cfg.timeout / 4).clamp(Duration::from_millis(5), Duration::from_millis(50));
    let mut stdout_ok = true;
    while stdout_ok {
        let ev = rx.recv_timeout(tick);
        let now = origin.elapsed();
        let notice = match ev {
            Ok(Event::Frame(Ok(m))) => driver.frame(&m, now),
            Ok(Event::Frame(Err(e))) => {
                driver.refused();
                eprintln!("{TAG}: refused frame: {e}");
                None
            }
            Ok(Event::StdinEnded) => {
                open_inputs -= 1;
                let n = driver.neutralise(Reason::InputEnded);
                if open_inputs == 0 {
                    if let Some(n) = &n {
                        let _ = emit(&notice_json(n));
                    }
                    break;
                }
                n
            }
            Err(RecvTimeoutError::Timeout) => driver.tick(now),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some(n) = notice {
            stdout_ok = emit(&notice_json(&n)).is_ok();
        }
    }
    // Whatever ended the loop, leave no button held.
    if let Some(n) = driver.neutralise(Reason::Shutdown) {
        let _ = emit(&notice_json(&n));
    }
    let s = driver.stats;
    let _ = emit(
        &json!({"event": "ended", "frames": s.frames, "refused": s.refused,
                         "neutralised": s.neutralised, "pad_errors": s.pad_errors}),
    );
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{TAG}: {e}");
            std::process::exit(EXIT_USAGE);
        }
    };
    if cfg.help {
        println!("{HELP}");
        return;
    }
    if cfg.guide {
        let _ = emit(&guide::bundle_json());
        return;
    }
    if cfg.probe {
        let line = match backend::probe() {
            Ok(name) => json!({"event": "status", "available": true, "backend": name}),
            Err(e) => json!({"event": "status", "available": false, "backend": null,
                             "error": "no_backend", "reason": e.to_string()}),
        };
        let _ = emit(&line);
        return;
    }
    let pad: Box<dyn VirtualPad> = if cfg.dry_run {
        Box::new(DryRunPad::new(std::io::stdout()))
    } else {
        match backend::open() {
            Ok(p) => p,
            Err(e) => {
                let _ = emit(
                    &json!({"event": "status", "available": false, "backend": null,
                                     "error": "no_backend", "reason": e.to_string()}),
                );
                eprintln!("{TAG}: {e}");
                std::process::exit(EXIT_NO_BACKEND);
            }
        }
    };
    std::process::exit(run(&cfg, pad));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn defaults_and_flags() {
        let c = parse_args(&a(&["--dry-run", "--timeout-ms", "100"])).unwrap();
        assert!(c.dry_run);
        assert_eq!(c.timeout, Duration::from_millis(100));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for bad in [
            &["--timeout-ms", "5"][..],
            &["--timeout-ms", "99999"],
            &["--timeout-ms", "x"],
            &["--timeout-ms"],
            &["--source", "a b"],
            &["--source", ""],
            &["--bus", "relative.sock"],
            &["--dry-run", "--probe"],
            &["--exec", "sh"],
        ] {
            assert!(parse_args(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn guide_module_is_linked() {
        assert!(guide::TOML.contains("virtual-pad-out"));
    }
}
