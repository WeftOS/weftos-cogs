//! JSON lines on stdin (commands) and stdout (state and events). Works on every platform.

use std::io::{BufRead, Read, Write};
use std::sync::mpsc::Sender;

use cog_t8l_link::transport::Sink;
use cog_t8l_link::wire::{
    envelope, oversize_refusal, parse_command, Cmd, Refusal, Topic, MAX_LINE,
};
use serde_json::Value;

/// A command from stdin or the bus, already parsed or refused.
pub type Incoming = Result<(Value, Cmd), Refusal>;

/// Read command lines until stdin closes. A closed stdin is normal (a supervisor may start the
/// cog with none): the cog keeps running without commands.
pub fn spawn_reader(tx: Sender<Incoming>) {
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut line = Vec::new();
            // Never buffer more than one line's limit (plus the newline that ends it).
            let n = (&mut input)
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line);
            match n {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let complete = line.last() == Some(&b'\n');
            if !complete && line.len() > MAX_LINE {
                // Oversize: discard the rest of the line, then refuse it.
                let mut sink = Vec::new();
                while input
                    .read_until(b'\n', &mut sink)
                    .map(|n| n > 0 && sink.last() != Some(&b'\n'))
                    .unwrap_or(false)
                {
                    sink.clear();
                }
                if tx.send(Err(oversize_refusal())).is_err() {
                    return;
                }
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if tx.send(parse_command(text)).is_err() {
                return;
            }
        }
    });
}

/// Prints every published body as one envelope line on stdout.
pub struct StdoutSink {
    pub source: String,
}

impl Sink for StdoutSink {
    fn publish(&mut self, topic: Topic, body: &Value) {
        let line = envelope(topic, &self.source, wall_ms(), body);
        let mut out = std::io::stdout().lock();
        // A closed stdout (the runner is gone) is not recoverable; stop cleanly.
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            std::process::exit(0);
        }
    }
}

pub fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
