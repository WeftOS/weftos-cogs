//! cog-gamepad-in: read any HID joystick or gamepad through gilrs and publish
//! `gamepad.frame.v1`. ADR-190. A thin binary over the `cog_gamepad_in` library.
//!
//! Usage: cog-gamepad-in [--once] [--list] [--device NAME_OR_UUID] [--rate HZ]
//!                       [--source ID] [--bus SOCKET] [--simulate]
//!
//! One JSON line per frame on stdout, always. On Unix a frame is also published on the
//! cogbus. With no device the cog prints a `no_device` report with null values (and
//! publishes nothing); it never fabricates input. Usage errors exit 2.

#[cfg(target_arch = "wasm32")]
fn main() {
    // The wasm build is the library (`GamepadIn`); there is no binary to run there.
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::Write;
    use std::time::{Duration, Instant};

    use cog_gamepad_in::clock::wall_ns;
    use cog_gamepad_in::frame::{Frame, Throttle};
    use cog_gamepad_in::pad::{poll_frame, PadSource, Unavailable};
    use cog_gamepad_in::{args, hid, link, report, sim};

    const HEARTBEAT_NS: u64 = 1_000_000_000;
    /// How long `--once` and `--list` pump events so devices and their first state arrive.
    const SETTLE: Duration = Duration::from_millis(300);

    fn open_source(simulate: bool) -> Box<dyn PadSource> {
        if simulate {
            return Box::new(sim::Simulator::new());
        }
        match hid::GilrsPads::open() {
            Ok(p) => Box::new(p),
            Err(e) => Box::new(Unavailable(e)),
        }
    }

    /// Print one JSON line.
    fn emit(line: &str) -> std::io::Result<()> {
        let mut out = std::io::stdout().lock();
        out.write_all(line.as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()
    }

    fn emit_frame(f: &Frame) -> std::io::Result<()> {
        let line = report::frame_line(f).map_err(std::io::Error::other)?;
        emit(&line)
    }

    fn settle(src: &mut dyn PadSource) {
        let end = Instant::now() + SETTLE;
        while Instant::now() < end {
            src.pump();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run(cfg: args::Config) -> std::io::Result<()> {
        let mut src = open_source(cfg.simulate);
        let live = !cfg.simulate && src.unavailable().is_none();
        if cfg.list {
            if live {
                settle(&mut *src);
            }
            return emit(&report::list_report(&*src, wall_ns()).to_string());
        }
        let mut link = link::Link::new(cfg.bus.clone(), &cfg.source);
        let filter = cfg.device.as_deref();
        if cfg.once {
            if live {
                settle(&mut *src);
            }
            let f = poll_frame(&mut *src, filter, 1, wall_ns());
            link.publish(&f);
            return emit_frame(&f);
        }
        let tick = Duration::from_secs_f64(1.0 / f64::from(cfg.rate));
        let mut throttle = Throttle::new(HEARTBEAT_NS);
        let mut seq = 0u64;
        loop {
            seq += 1;
            let f = poll_frame(&mut *src, filter, seq, wall_ns());
            if throttle.should_emit(&f) {
                emit_frame(&f)?;
                link.publish(&f);
            }
            std::thread::sleep(tick);
        }
    }

    pub fn main() {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let cfg = match args::parse_args(&argv, std::env::var("WEFTOS_COGBUS").ok()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("cog-gamepad-in: {e}");
                std::process::exit(2);
            }
        };
        if cfg.help {
            print!("{}", args::help_text());
            return;
        }
        match run(cfg) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(e) => {
                eprintln!("cog-gamepad-in: stdout: {e}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    native::main();
}
