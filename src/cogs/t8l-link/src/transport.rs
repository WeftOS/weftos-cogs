//! The seam between the sans-IO session and a byte stream. Native builds implement
//! [`Transport`] with `serialport`; on wasm the host supplies it (Web Serial in a browser, the
//! native app's USB serial on a phone). The library never opens a port.

use std::collections::VecDeque;
use std::io;

use serde_json::Value;

use crate::session::{Out, Session};
use crate::sim::Simulator;
use crate::wire::Topic;

pub trait Transport {
    /// Read what is available, waiting at most a short while. `Ok(0)` means nothing yet; an
    /// `Err` means the link is gone.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// Write exactly one frame and drain it (so two frames never share a USB packet).
    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()>;
}

pub trait Sink {
    fn publish(&mut self, topic: Topic, body: &Value);
}

/// One pass of the loop: read, feed, tick, then act on what the session asked for.
pub fn drive(
    session: &mut Session,
    transport: &mut impl Transport,
    sink: &mut impl Sink,
    now: u64,
) -> io::Result<()> {
    let mut buf = [0u8; 512];
    let n = transport.read(&mut buf)?;
    if n > 0 {
        session.feed(now, &buf[..n]);
    }
    session.tick(now);
    flush(session, transport, sink)
}

/// Act on the session's pending output without reading.
pub fn flush(
    session: &mut Session,
    transport: &mut impl Transport,
    sink: &mut impl Sink,
) -> io::Result<()> {
    for out in session.take_out() {
        match out {
            Out::Send(frame) => transport.write_frame(&frame)?,
            Out::Publish(topic, body) => sink.publish(topic, &body),
        }
    }
    Ok(())
}

/// The simulated radio behind a [`Transport`].
#[derive(Default)]
pub struct SimTransport {
    sim: Simulator,
    rx: VecDeque<u8>,
    /// Every frame the session wrote, for tests and for `--simulate` diagnostics.
    pub written: Vec<Vec<u8>>,
}

impl SimTransport {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Transport for SimTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.rx.len());
        for slot in buf.iter_mut().take(n) {
            *slot = self.rx.pop_front().expect("length checked");
        }
        Ok(n)
    }

    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        self.rx.extend(self.sim.respond(frame));
        self.written.push(frame.to_vec());
        Ok(())
    }
}
