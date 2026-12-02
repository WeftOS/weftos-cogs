//! Publishing on the cogbus. On Unix the frame goes to `input.gamepad.frame/<source>`; on
//! other platforms `Link` is a no-op, so stdout JSON lines are the only transport.

use crate::frame::Frame;

#[cfg(all(unix, not(target_arch = "wasm32")))]
mod imp {
    use super::Frame;
    use crate::bus::{retry_after, Bus};
    use serde_json::Value;
    use std::time::{Duration, Instant};

    pub const KIND: &str = "input.gamepad.frame";

    pub struct Link {
        path: Option<String>,
        source: String,
        bus: Option<Bus>,
        last_try: Option<Instant>,
        retry: Duration,
        last_error: Option<String>,
        pub published: u64,
    }

    impl Link {
        pub fn new(path: Option<String>, source: &str) -> Self {
            Self {
                path,
                source: source.into(),
                bus: None,
                last_try: None,
                retry: Duration::from_secs(2),
                last_error: None,
                published: 0,
            }
        }

        fn connect(&mut self) {
            let Some(path) = self.path.clone() else {
                return;
            };
            if self.bus.as_ref().is_some_and(|b| b.is_closed()) {
                self.bus = None;
            }
            if self.bus.is_some() || self.last_try.is_some_and(|t| t.elapsed() < self.retry) {
                return;
            }
            self.last_try = Some(Instant::now());
            let token = std::env::var("WEFTOS_COGBUS_TOKEN").unwrap_or_default();
            match Bus::connect(&path, &token) {
                Ok(b) => {
                    eprintln!("cog-gamepad-in: connected to {path} (node {})", b.node_id);
                    self.last_error = None;
                    self.bus = Some(b);
                }
                Err(e) => {
                    self.retry = retry_after(&e);
                    self.note_error(format!("bus: {e}"));
                }
            }
        }

        /// Log an error once until it changes, so a dead broker does not flood stderr.
        fn note_error(&mut self, e: String) {
            if self.last_error.as_deref() != Some(e.as_str()) {
                eprintln!("cog-gamepad-in: {e}");
                self.last_error = Some(e);
            }
        }

        /// Publish a reading frame. Frames without a reading (no device) are not published:
        /// the bus carries input or nothing.
        pub fn publish(&mut self, f: &Frame) {
            if f.device.is_none() || self.path.is_none() {
                return;
            }
            self.connect();
            let Some(b) = self.bus.as_ref().filter(|b| !b.is_closed()) else {
                return;
            };
            let mut body = match serde_json::to_value(f) {
                Ok(v) => v,
                Err(e) => {
                    self.note_error(format!("encode: {e}"));
                    return;
                }
            };
            if let Value::Object(m) = &mut body {
                m.insert("source_id".into(), Value::String(self.source.clone()));
                m.insert("node_id".into(), Value::String(b.node_id.to_string()));
            }
            match b.publish(KIND, &self.source, crate::frame::SCHEMA, f.t_ns, body) {
                Ok(()) => self.published += 1,
                Err(e) => self.note_error(format!("publish: {e}")),
            }
        }
    }
}

#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
mod imp {
    use super::Frame;

    pub struct Link;

    impl Link {
        pub fn new(_path: Option<String>, _source: &str) -> Self {
            Link
        }
        pub fn publish(&mut self, _f: &Frame) {}
    }
}

pub use imp::Link;
