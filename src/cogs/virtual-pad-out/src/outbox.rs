//! A writer thread behind a bounded queue, so the main loop never waits on an output pipe.
//!
//! While the pad is live, a buttons-held frame must be neutralised on time. If the loop
//! wrote to stdout or stderr itself, a reader that stopped draining the pipe would block it
//! mid-write and the pad would stay held. The loop only pushes a line here; a thread does
//! the blocking write. When the queue is full the oldest line is dropped and counted, never
//! the caller delayed.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    queue: VecDeque<String>,
    dropped: u64,
    /// A line has been taken off the queue and is being written.
    writing: bool,
    /// The writer failed (the reader of the stream went away); the thread has stopped.
    broken: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    cap: usize,
}

/// Handle to the queue. Cheap to clone; every clone feeds the same writer.
#[derive(Clone)]
pub struct Outbox {
    shared: Arc<Shared>,
}

impl Outbox {
    /// Start a writer thread over `out`, with room for `cap` pending lines.
    pub fn spawn<W: Write + Send + 'static>(mut out: W, cap: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            cap: cap.max(1),
        });
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || loop {
            let mut line = {
                let mut st = worker.state.lock().expect("outbox lock poisoned");
                loop {
                    if let Some(l) = st.queue.pop_front() {
                        st.writing = true;
                        break l;
                    }
                    st = worker.wake.wait(st).expect("outbox lock poisoned");
                }
            };
            // The blocking write happens with no lock held, as one buffer.
            line.push('\n');
            let ok = out
                .write_all(line.as_bytes())
                .and_then(|()| out.flush())
                .is_ok();
            let mut st = worker.state.lock().expect("outbox lock poisoned");
            st.writing = false;
            if !ok {
                st.broken = true;
                st.queue.clear();
                worker.wake.notify_all();
                return;
            }
            worker.wake.notify_all();
        });
        Self { shared }
    }

    /// Queue one line (no newline). Never blocks on the output: a full queue drops its
    /// oldest line.
    pub fn push(&self, line: String) {
        let mut st = self.shared.state.lock().expect("outbox lock poisoned");
        if st.broken {
            return;
        }
        if st.queue.len() >= self.shared.cap {
            st.queue.pop_front();
            st.dropped += 1;
        }
        st.queue.push_back(line);
        self.shared.wake.notify_all();
    }

    /// Lines dropped because the queue was full.
    pub fn dropped(&self) -> u64 {
        self.shared
            .state
            .lock()
            .expect("outbox lock poisoned")
            .dropped
    }

    /// True once a write failed: the reader of the stream has gone away.
    pub fn is_broken(&self) -> bool {
        self.shared
            .state
            .lock()
            .expect("outbox lock poisoned")
            .broken
    }

    /// Wait up to `limit` for everything queued to be written. `true` when it was; `false`
    /// on timeout or a broken stream. A stuck reader costs at most `limit`.
    pub fn flush(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut st = self.shared.state.lock().expect("outbox lock poisoned");
        loop {
            if st.broken {
                return false;
            }
            if st.queue.is_empty() && !st.writing {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            st = self
                .shared
                .wake
                .wait_timeout(st, left)
                .expect("outbox lock poisoned")
                .0;
        }
    }
}

/// A `Write` over an [`Outbox`] that queues each complete line, so a writer that emits a line
/// in several `write` calls (`writeln!` does) still arrives as one queue entry.
pub struct LineWriter {
    outbox: Outbox,
    partial: Vec<u8>,
}

impl LineWriter {
    pub fn new(outbox: Outbox) -> Self {
        Self {
            outbox,
            partial: Vec::new(),
        }
    }
}

impl Write for LineWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.outbox.is_broken() {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.partial.extend_from_slice(buf);
        while let Some(i) = self.partial.iter().position(|b| *b == b'\n') {
            let rest = self.partial.split_off(i + 1);
            self.partial.pop();
            let line = String::from_utf8_lossy(&self.partial).into_owned();
            self.outbox.push(line);
            self.partial = rest;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Sender};

    /// A writer that blocks inside `write` until released, like a full pipe.
    struct Stuck {
        gate: Gate,
        seen: Sender<String>,
    }

    impl Write for Stuck {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let (lock, cv) = &*self.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
            let _ = self
                .seen
                .send(String::from_utf8_lossy(buf).trim_end().to_string());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    type Gate = Arc<(Mutex<bool>, Condvar)>;

    fn stuck() -> (Stuck, Gate, std::sync::mpsc::Receiver<String>) {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (tx, rx) = channel();
        (
            Stuck {
                gate: Arc::clone(&gate),
                seen: tx,
            },
            gate,
            rx,
        )
    }

    fn open(gate: &Gate) {
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }

    #[test]
    fn push_never_blocks_on_a_stuck_reader_and_drops_the_oldest() {
        let (w, gate, rx) = stuck();
        let ob = Outbox::spawn(w, 4);
        let started = Instant::now();
        for i in 0..1000 {
            ob.push(format!("line {i}"));
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "1000 pushes against a blocked pipe must not wait on it"
        );
        assert!(ob.dropped() >= 990, "dropped {}", ob.dropped());
        assert!(!ob.flush(Duration::from_millis(50)), "still stuck");
        open(&gate);
        assert!(ob.flush(Duration::from_secs(5)));
        let got: Vec<String> = rx.try_iter().collect();
        assert_eq!(
            got.last().map(String::as_str),
            Some("line 999"),
            "the newest survives"
        );
        assert!(got.len() <= 6, "bounded: {got:?}");
    }

    #[test]
    fn lines_arrive_in_order_when_the_reader_keeps_up() {
        let (w, gate, rx) = stuck();
        open(&gate);
        let ob = Outbox::spawn(w, 8);
        for i in 0..5 {
            ob.push(format!("n{i}"));
            assert!(ob.flush(Duration::from_secs(5)));
        }
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            ["n0", "n1", "n2", "n3", "n4"]
        );
        assert_eq!(ob.dropped(), 0);
    }

    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_reader_is_reported_not_swallowed() {
        let ob = Outbox::spawn(Broken, 4);
        ob.push("x".into());
        assert!(!ob.flush(Duration::from_secs(5)));
        assert!(ob.is_broken());
        ob.push("y".into()); // must not panic or grow
    }

    #[test]
    fn a_line_writer_queues_whole_lines_whatever_the_write_sizes() {
        let (w, gate, rx) = stuck();
        open(&gate);
        let ob = Outbox::spawn(w, 8);
        let mut lw = LineWriter::new(ob.clone());
        write!(lw, "{{\"a\":").unwrap();
        write!(lw, "1}}\n{{\"b\":2}}").unwrap();
        writeln!(lw).unwrap();
        assert!(ob.flush(Duration::from_secs(5)));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            ["{\"a\":1}", "{\"b\":2}"]
        );
    }
}
