//! cog-t8l-link: talks to a RadioMaster T8L over its USB VCP serial port. ADR-193.
//!
//! Usage:
//!   cog-t8l-link --device /dev/ttyACM0 [--baud 460800] [--name t8l0] [--bus SOCKET] [--once]
//!   cog-t8l-link --simulate [--once]
//!   cog-t8l-link --guide        # print the ADR-104 guide bundle as JSON
//!
//! Reads JSON-line commands (`radio.t8l.cmd`, `t8l.cmd.v1`) on stdin and prints `t8l.state.v1`
//! and `t8l.event.v1` envelopes on stdout; on unix it also publishes and subscribes on the
//! cogbus. Nothing is written to the radio at start: the default run reads the version and the
//! settings and then only polls the status. A write, bind, trim reset or calibration happens
//! only on an explicit command.

mod args;
#[cfg(unix)]
mod bus;
#[cfg(unix)]
mod busio;
mod guide;
mod serial;
mod stdio;

use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use cog_t8l_link::session::{Origin, Out, Session, Timing};
use cog_t8l_link::transport::{drive, flush, SimTransport, Sink, Transport};
use cog_t8l_link::wire::Topic;
use serde_json::Value;

use args::{baud_plan, parse_args, Config, BAUD_DEFAULT};
use stdio::{Incoming, StdoutSink};

const RECONNECT_WAIT: Duration = Duration::from_secs(2);
/// How long `--once` waits for the startup read before giving up.
const ONCE_LIMIT: Duration = Duration::from_secs(12);

/// Every body goes to stdout, and to the bus when there is one.
struct Fanout {
    stdout: StdoutSink,
    #[cfg(unix)]
    bus: Option<busio::BusSink>,
}

impl Sink for Fanout {
    fn publish(&mut self, topic: Topic, body: &Value) {
        self.stdout.publish(topic, body);
        #[cfg(unix)]
        if let Some(b) = self.bus.as_mut() {
            b.publish(topic, body);
        }
    }
}

fn origin(cfg: &Config, baud: u32) -> Origin {
    Origin {
        device: cfg.device.clone().unwrap_or_else(|| "simulator".into()),
        baud,
        simulated: cfg.simulate,
    }
}

fn publish_all(outs: Vec<Out>, sink: &mut impl Sink) {
    for o in outs {
        if let Out::Publish(t, b) = o {
            sink.publish(t, &b);
        }
    }
}

/// Hand every waiting command to the session, or refuse it.
fn take_commands(
    rx: &Receiver<Incoming>,
    session: &mut Session,
    sink: &mut impl Sink,
    simulated: bool,
    now: u64,
) {
    while let Ok(inc) = rx.try_recv() {
        match inc {
            Ok((id, cmd)) => session.command(now, id, cmd),
            Err(refusal) => sink.publish(Topic::Event, &refusal.to_event(simulated)),
        }
    }
}

enum Ended {
    LinkLost,
    Done,
}

/// Run one session over `transport` until the link fails or (with `--once`) the startup read ends.
fn run_session(
    cfg: &Config,
    baud: u32,
    transport: &mut impl Transport,
    pause_when_idle: bool,
    rx: &Receiver<Incoming>,
    sink: &mut Fanout,
    clock: Instant,
) -> Ended {
    let mut session = Session::new(origin(cfg, baud), Timing::default());
    let now = || clock.elapsed().as_millis() as u64;
    session.start(now());
    let deadline = Instant::now() + ONCE_LIMIT;
    loop {
        take_commands(rx, &mut session, sink, cfg.simulate, now());
        if let Err(e) = drive(&mut session, transport, sink, now()) {
            eprintln!("t8l-link: link lost: {e}");
            session.link_lost(now(), &e.to_string());
            publish_all(session.take_out(), sink);
            return Ended::LinkLost;
        }
        if cfg.once && session.is_idle() && session.startup_result().is_some() {
            session.flush_state(now());
            let _ = flush(&mut session, transport, sink);
            return Ended::Done;
        }
        if cfg.once && Instant::now() > deadline {
            return Ended::Done;
        }
        if pause_when_idle {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    cog_sensor_sources::handle_help(
        &args,
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        include_str!("../cog.toml"),
    );
    if args.iter().any(|a| a == "--guide") {
        println!("{}", guide::bundle_json());
        return;
    }
    let env_bus = if cfg!(unix) {
        std::env::var("WEFTOS_COGBUS").ok()
    } else {
        None
    };
    let cfg = match parse_args(&args[1..], cfg!(windows), env_bus) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("t8l-link: {e}");
            std::process::exit(2);
        }
    };
    eprintln!(
        "t8l-link: start (once={}, simulate={}, device={}, name={}, bus={})",
        cfg.once,
        cfg.simulate,
        cfg.device.as_deref().unwrap_or("-"),
        cfg.name,
        cfg.bus.as_deref().unwrap_or("none"),
    );
    let (tx, rx) = channel::<Incoming>();
    stdio::spawn_reader(tx.clone());
    let mut sink = Fanout {
        stdout: StdoutSink {
            source: cfg.name.clone(),
        },
        #[cfg(unix)]
        bus: cfg
            .bus
            .clone()
            .map(|p| busio::spawn(p, cfg.name.clone(), tx.clone())),
    };
    drop(tx);
    let clock = Instant::now();

    if cfg.simulate {
        let mut t = SimTransport::new();
        run_session(&cfg, BAUD_DEFAULT, &mut t, true, &rx, &mut sink, clock);
        return;
    }
    let device = cfg.device.clone().expect("checked by parse_args");
    let plan = baud_plan(cfg.baud, cfg!(windows));
    loop {
        match serial::open(&device, &plan) {
            Ok((mut t, baud)) => {
                eprintln!("t8l-link: opened {device} at {baud}");
                if matches!(
                    run_session(&cfg, baud, &mut t, false, &rx, &mut sink, clock),
                    Ended::Done
                ) {
                    return;
                }
            }
            Err(e) => {
                eprintln!("t8l-link: {e}");
                // Say so, answer any commands with not_connected, and try again.
                let mut s = Session::new(origin(&cfg, plan[0]), Timing::default());
                s.link_lost(clock.elapsed().as_millis() as u64, &e);
                publish_all(s.take_out(), &mut sink);
                if cfg.once {
                    return;
                }
                let until = Instant::now() + RECONNECT_WAIT;
                while Instant::now() < until {
                    take_commands(
                        &rx,
                        &mut s,
                        &mut sink,
                        false,
                        clock.elapsed().as_millis() as u64,
                    );
                    publish_all(s.take_out(), &mut sink);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        if cfg.once {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
