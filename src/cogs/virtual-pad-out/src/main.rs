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
mod outbox;
#[cfg(windows)]
mod vigem;

use cog_virtual_pad_out::driver::{Driver, Notice, Reason};
use cog_virtual_pad_out::input::{pump_lines, Event};
use cog_virtual_pad_out::pad::{DryRunPad, VirtualPad};
use outbox::{LineWriter, Outbox};
use serde_json::{json, Value};
use std::io::Write;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const TAG: &str = "virtual-pad-out";
const DEFAULT_TIMEOUT_MS: u64 = 250;
const EXIT_USAGE: i32 = 2;
const EXIT_NO_BACKEND: i32 = 3;
/// The source `gamepad-map` publishes under by default (its `--name`).
const DEFAULT_SOURCE: &str = "gamepad0";
/// Lines queued for stdout and for stderr before the oldest are dropped.
const OUT_QUEUE: usize = 256;
const ERR_QUEUE: usize = 64;
/// How long shutdown waits for the last lines to be written to a reader that may be stuck.
const FLUSH_LIMIT: Duration = Duration::from_millis(500);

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
  --source NAME    cogbus source to read: input.gamepad.mapped/NAME, default gamepad0 (Unix only).
                   1..=64 of letters, digits, '.', '_' or '-'; no wildcard, so only that source
                   can keep the pad alive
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
        source: DEFAULT_SOURCE.into(),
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
                if !valid_source(&v) {
                    return Err(format!(
                        "--source must be 1..=64 characters of letters, digits, '.', '_' or '-' (no wildcard), got {v:?}"
                    ));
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

/// The source-id rule shared by `gamepad-in`, `gamepad-map` and `virtual-pad-out`: 1 to 64
/// characters of ASCII letters, digits, `.`, `_` and `-`. The id becomes the last segment of
/// a bus topic, so `*`, `/` and whitespace are refused.
fn valid_source(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Print one line straight to stdout. Only for output before the loop starts, while no
/// button can be held; the loop itself goes through an [`Outbox`].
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

/// Timing and input count for [`event_loop`].
struct LoopCtl {
    /// How long one wait for an event lasts.
    tick: Duration,
    /// The instant the elapsed times handed to the driver count from.
    origin: Instant,
    /// Inputs (stdin, the bus) that have not ended yet.
    open_inputs: usize,
}

/// The main loop: feed every event to the driver, then run the stall check.
///
/// The stall check (`Driver::tick`) runs after **every** event, not only when the wait times
/// out. Otherwise a pipe of refused frames arriving faster than `tick` would keep the wait
/// from ever timing out, the check would never run, and a held button would stay held.
/// `say` and `warn` must not block (they queue); `output_ok` says whether stdout still has
/// a reader. Returns when every input has ended, the senders are gone, or output is closed.
fn event_loop(
    driver: &mut Driver,
    rx: &Receiver<Event>,
    mut ctl: LoopCtl,
    say: &mut dyn FnMut(&Notice),
    warn: &mut dyn FnMut(String),
    output_ok: &dyn Fn() -> bool,
) {
    while output_ok() {
        let mut notices: Vec<Notice> = Vec::new();
        let mut finished = false;
        match rx.recv_timeout(ctl.tick) {
            Ok(Event::Frame(Ok(m))) => notices.extend(driver.frame(&m, ctl.origin.elapsed())),
            Ok(Event::Frame(Err(e))) => {
                driver.refused();
                warn(format!("{TAG}: refused frame: {e}"));
            }
            Ok(Event::StdinEnded) => {
                ctl.open_inputs = ctl.open_inputs.saturating_sub(1);
                notices.extend(driver.neutralise(Reason::InputEnded));
                finished = ctl.open_inputs == 0;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => finished = true,
        }
        if !finished {
            notices.extend(driver.tick(ctl.origin.elapsed()));
        }
        for n in &notices {
            say(n);
        }
        if finished {
            break;
        }
    }
}

fn run(cfg: &Config, pad: Box<dyn VirtualPad>, out: &Outbox, err: &Outbox) -> i32 {
    let mut driver = Driver::new(pad, cfg.timeout);
    out.push(
        json!({"event": "ready", "backend": driver.backend(),
                         "timeout_ms": cfg.timeout.as_millis() as u64})
        .to_string(),
    );
    let (tx, rx) = channel();
    {
        let tx = tx.clone();
        std::thread::spawn(move || pump_lines(std::io::stdin().lock(), &tx));
    }
    // stdin is one input. On Unix the bus is a second one that never ends by itself, so the
    // run continues after stdin does.
    #[cfg(unix)]
    let open_inputs = match cfg.bus.clone() {
        Some(path) => {
            bus_input::spawn(path, cfg.source.clone(), tx.clone());
            2usize
        }
        None => 1usize,
    };
    #[cfg(not(unix))]
    let open_inputs = 1usize;
    drop(tx);

    let ctl = LoopCtl {
        tick: (cfg.timeout / 4).clamp(Duration::from_millis(5), Duration::from_millis(50)),
        origin: Instant::now(),
        open_inputs,
    };
    event_loop(
        &mut driver,
        &rx,
        ctl,
        &mut |n| out.push(notice_json(n).to_string()),
        &mut |line| err.push(line),
        &|| !out.is_broken(),
    );
    // Whatever ended the loop, leave no button held.
    if let Some(n) = driver.neutralise(Reason::Shutdown) {
        out.push(notice_json(&n).to_string());
    }
    let s = driver.stats;
    out.push(
        json!({"event": "ended", "frames": s.frames, "refused": s.refused,
                         "neutralised": s.neutralised, "pad_errors": s.pad_errors,
                         "lines_dropped": out.dropped()})
        .to_string(),
    );
    // A reader that has stopped draining costs at most this long; the process then exits.
    out.flush(FLUSH_LIMIT);
    err.flush(FLUSH_LIMIT);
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
    // From here the loop never writes to a pipe itself: output goes through these queues.
    let out = Outbox::spawn(std::io::stdout(), OUT_QUEUE);
    let err = Outbox::spawn(std::io::stderr(), ERR_QUEUE);
    let pad: Box<dyn VirtualPad> = if cfg.dry_run {
        Box::new(DryRunPad::new(LineWriter::new(out.clone())))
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
    std::process::exit(run(&cfg, pad, &out, &err));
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
            &["--source", "*"],
            &["--source", "a/b"],
            &["--bus", "relative.sock"],
            &["--dry-run", "--probe"],
            &["--exec", "sh"],
        ] {
            assert!(parse_args(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_bus_source_defaults_to_the_one_gamepad_map_publishes_not_a_wildcard() {
        let c = parse_args(&a(&["--dry-run"])).unwrap();
        assert_eq!(c.source, "gamepad0");
        assert!(!c.source.contains('*'));
    }

    /// The same source-id rule as gamepad-in and gamepad-map; keep the three tables equal.
    #[test]
    fn source_id_rule_is_the_one_all_three_cogs_share() {
        for ok in ["default", "pad.1", "Radio_T8L-2", "a", &"a".repeat(64)] {
            assert!(valid_source(ok), "{ok}");
            assert!(parse_args(&a(&["--source", ok])).is_ok(), "{ok}");
        }
        for bad in ["", "*", "a/b", "a b", "é", "a:b", &"a".repeat(65)] {
            assert!(!valid_source(bad), "{bad:?}");
        }
    }

    #[test]
    fn guide_module_is_linked() {
        assert!(guide::TOML.contains("virtual-pad-out"));
    }

    // --- the real loop -----------------------------------------------------------------

    use cog_virtual_pad_out::pad::PadError;
    use cog_virtual_pad_out::report::{Mapped, XusbReport};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    struct Recorder(Arc<Mutex<Vec<XusbReport>>>);

    impl VirtualPad for Recorder {
        fn backend(&self) -> &'static str {
            "rec"
        }
        fn update(&mut self, r: &XusbReport) -> Result<(), PadError> {
            self.0.lock().unwrap().push(*r);
            Ok(())
        }
    }

    fn held() -> Mapped {
        Mapped {
            lx: 1.0,
            ly: 0.0,
            rx: 0.0,
            ry: 0.0,
            lt: 0.0,
            rt: 0.0,
            buttons: 0x1000,
            profile: None,
            t_ns: None,
        }
    }

    fn ctl(tick_ms: u64, inputs: usize) -> LoopCtl {
        LoopCtl {
            tick: Duration::from_millis(tick_ms),
            origin: Instant::now(),
            open_inputs: inputs,
        }
    }

    type SentReports = Arc<Mutex<Vec<XusbReport>>>;

    /// Run `event_loop` and return every notice with whether the sender was still sending
    /// when the notice was produced.
    fn drive(
        timeout_ms: u64,
        tick_ms: u64,
        feed: impl FnOnce(std::sync::mpsc::Sender<Event>, Arc<AtomicBool>) + Send + 'static,
    ) -> (Vec<(Notice, bool)>, SentReports) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut driver = Driver::new(
            Box::new(Recorder(Arc::clone(&sent))),
            Duration::from_millis(timeout_ms),
        );
        let (tx, rx) = channel();
        let sending = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&sending);
        let feeder = std::thread::spawn(move || feed(tx, flag));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let flag = Arc::clone(&sending);
        event_loop(
            &mut driver,
            &rx,
            ctl(tick_ms, 1),
            &mut |n| {
                log.lock()
                    .unwrap()
                    .push((n.clone(), flag.load(Ordering::SeqCst)))
            },
            &mut |_| {},
            &|| true,
        );
        feeder.join().unwrap();
        let notices = seen.lock().unwrap().clone();
        (notices, sent)
    }

    /// Refused frames arriving faster than the loop's tick must not hold the pad: the wait
    /// never times out, so the stall check has to run after every event.
    #[test]
    fn garbage_faster_than_the_tick_still_releases_a_held_button() {
        // timeout 60 ms, tick 15 ms; garbage every millisecond for 500 ms.
        let (notices, sent) = drive(60, 15, |tx, sending| {
            tx.send(Event::Frame(Ok(held()))).unwrap();
            for _ in 0..500 {
                tx.send(Event::Frame(Err("junk".into()))).unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            sending.store(false, Ordering::SeqCst);
        });
        let stale_while_garbage_flowed = notices
            .iter()
            .any(|(n, sending)| *n == Notice::Neutralised(Reason::Stale) && *sending);
        assert!(
            stale_while_garbage_flowed,
            "the pad was not released while garbage was still arriving: {notices:?}"
        );
        assert_eq!(
            *sent.lock().unwrap().last().unwrap(),
            XusbReport::NEUTRAL,
            "the last report on the pad is neutral"
        );
    }

    #[test]
    fn valid_frames_keep_the_pad_held_and_a_silent_input_releases_it() {
        // Frames every 10 ms keep a 60 ms timeout from firing; then silence.
        let (notices, _) = drive(60, 15, |tx, sending| {
            for _ in 0..30 {
                tx.send(Event::Frame(Ok(held()))).unwrap();
                std::thread::sleep(Duration::from_millis(10));
            }
            sending.store(false, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(250));
        });
        let stale: Vec<_> = notices
            .iter()
            .filter(|(n, _)| *n == Notice::Neutralised(Reason::Stale))
            .collect();
        assert_eq!(stale.len(), 1, "{notices:?}");
        assert!(
            !stale[0].1,
            "released only after the frames stopped: {notices:?}"
        );
    }

    #[test]
    fn end_of_the_last_input_neutralises_and_stops_the_loop() {
        let (notices, sent) = drive(5_000, 15, |tx, _| {
            tx.send(Event::Frame(Ok(held()))).unwrap();
            tx.send(Event::StdinEnded).unwrap();
            // Keep the sender alive: only the input count may end the loop.
            std::thread::sleep(Duration::from_millis(100));
        });
        assert!(notices
            .iter()
            .any(|(n, _)| *n == Notice::Neutralised(Reason::InputEnded)));
        assert_eq!(*sent.lock().unwrap().last().unwrap(), XusbReport::NEUTRAL);
    }
}
