//! The intake endpoint: newline-delimited JSON over TCP, one loop, no thread per client.
//!
//! Each line is one message. The ring answers every line, in order, on the same
//! connection: `ok <seq>` once the message is on disk (after the group fsync of the pass),
//! `busy` when the ring is full (backpressure; the client sends that line again later), and
//! `bad <why>` for a line that is not a JSON object or has no source. After a `busy`, the
//! rest of that pass's lines on the connection are `busy` too, so a client that resends
//! from its first `busy` keeps its order.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

use cog_ring::config::Config;
use cog_ring::record::{MAX_BODY, Stored, source_of};
use cog_ring_core::{OrderedRing, RingError, Storage};
use serde_json::Value;

/// Most clients at once; further connections are closed on accept.
const MAX_CONNS: usize = 64;
/// Longest line accepted, with room for the JSON around a body.
const MAX_LINE: usize = MAX_BODY + 1024;

struct Conn {
    s: TcpStream,
    inbuf: Vec<u8>,
    out: Vec<u8>,
    /// Replies of this pass; `Ok` ones are sent only after the commit.
    replies: Vec<Reply>,
    refusing: bool,
    dead: bool,
}

enum Reply {
    Ok(u64),
    Text(String),
}

/// The listening endpoint and its clients.
pub struct Intake {
    listener: TcpListener,
    conns: Vec<Conn>,
}

/// What one pass did.
#[derive(Debug, Default, Clone, Copy)]
pub struct Pass {
    /// Lines stored and acknowledged.
    pub stored: usize,
    /// Lines answered `busy`.
    pub busy: usize,
}

impl Intake {
    /// Listens on `addr` (`HOST:PORT`).
    ///
    /// # Errors
    /// When the address cannot be bound.
    pub fn bind(addr: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            conns: Vec::new(),
        })
    }

    /// Accepts, reads every complete line, stores them, commits once, then answers.
    ///
    /// # Errors
    /// A ring failure other than `Full`. Nothing is acknowledged then; the clients'
    /// connections are closed so they send again.
    pub fn pass<S: Storage>(
        &mut self,
        ring: &mut OrderedRing<S>,
        cfg: &Config,
        now_ns: u64,
    ) -> Result<Pass, RingError> {
        self.accept();
        let mut pass = Pass::default();
        let mut failure = None;
        for c in &mut self.conns {
            read_available(c);
            c.refusing = false;
            while let Some(line) = take_line(c) {
                if failure.is_some() {
                    break;
                }
                let reply = if c.refusing {
                    pass.busy += 1;
                    Reply::Text("busy".into())
                } else {
                    match store_line(ring, cfg, &line, now_ns) {
                        Ok(seq) => {
                            pass.stored += 1;
                            Reply::Ok(seq)
                        }
                        Err(Stop::Busy) => {
                            c.refusing = true;
                            pass.busy += 1;
                            Reply::Text("busy".into())
                        }
                        Err(Stop::Bad(why)) => Reply::Text(format!("bad {why}")),
                        Err(Stop::Ring(e)) => {
                            failure = Some(e);
                            break;
                        }
                    }
                };
                c.replies.push(reply);
            }
        }
        let committed = match failure {
            Some(e) => Err(e),
            None => ring.commit().map(|_| ()),
        };
        if let Err(e) = committed {
            for c in &mut self.conns {
                c.dead = true;
            }
            self.conns.clear();
            return Err(e);
        }
        for c in &mut self.conns {
            for r in c.replies.drain(..) {
                match r {
                    Reply::Ok(seq) => c.out.extend_from_slice(format!("ok {seq}\n").as_bytes()),
                    Reply::Text(t) => {
                        c.out.extend_from_slice(t.as_bytes());
                        c.out.push(b'\n');
                    }
                }
            }
            flush(c);
        }
        self.conns.retain(|c| !c.dead);
        Ok(pass)
    }

    fn accept(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((s, _)) => {
                    if self.conns.len() >= MAX_CONNS || s.set_nonblocking(true).is_err() {
                        continue;
                    }
                    let _ = s.set_nodelay(true);
                    self.conns.push(Conn {
                        s,
                        inbuf: Vec::new(),
                        out: Vec::new(),
                        replies: Vec::new(),
                        refusing: false,
                        dead: false,
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => return,
            }
        }
    }
}

enum Stop {
    Busy,
    Bad(String),
    Ring(RingError),
}

fn store_line<S: Storage>(
    ring: &mut OrderedRing<S>,
    cfg: &Config,
    line: &[u8],
    now_ns: u64,
) -> Result<u64, Stop> {
    let body: Value = serde_json::from_slice(line).map_err(|_| Stop::Bad("not JSON".into()))?;
    if !body.is_object() {
        return Err(Stop::Bad("not a JSON object".into()));
    }
    let source = source_of(&body, cfg.key_field.as_deref(), cfg.out_source.as_deref())
        .map_err(Stop::Bad)?
        .to_owned();
    let data = Stored { t_ns: now_ns, body }.encode().map_err(Stop::Bad)?;
    let topic = format!("{}/{source}", cfg.out_kind);
    match ring.append(&topic, &data) {
        Ok(a) => Ok(a.seq),
        Err(RingError::Full) => Err(Stop::Busy),
        Err(RingError::TooLarge { .. }) => Err(Stop::Bad("too large for a slot".into())),
        Err(e) => Err(Stop::Ring(e)),
    }
}

fn read_available(c: &mut Conn) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match c.s.read(&mut buf) {
            Ok(0) => {
                c.dead = true;
                return;
            }
            Ok(n) => {
                c.inbuf.extend_from_slice(&buf[..n]);
                if c.inbuf.len() > 4 * MAX_LINE {
                    // Read no further this pass; the lines already here are handled first.
                    return;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => {
                c.dead = true;
                return;
            }
        }
    }
}

/// The next complete line, without its newline. A line over [`MAX_LINE`] closes the
/// connection.
fn take_line(c: &mut Conn) -> Option<Vec<u8>> {
    match c.inbuf.iter().position(|&b| b == b'\n') {
        Some(i) => {
            let mut line: Vec<u8> = c.inbuf.drain(..=i).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.is_empty() {
                return take_line(c);
            }
            Some(line)
        }
        None => {
            if c.inbuf.len() > MAX_LINE {
                c.inbuf.clear();
                c.out.extend_from_slice(b"bad line too long\n");
                c.dead = true;
            }
            None
        }
    }
}

fn flush(c: &mut Conn) {
    while !c.out.is_empty() {
        match c.s.write(&c.out) {
            Ok(0) => {
                c.dead = true;
                return;
            }
            Ok(n) => {
                c.out.drain(..n);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => {
                c.dead = true;
                c.out.clear();
                return;
            }
        }
    }
}
