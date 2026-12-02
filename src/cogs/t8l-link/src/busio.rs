//! The cogbus side (unix only): publish `radio.t8l.state/<name>` and `radio.t8l.event/<name>`
//! (and `input.gamepad.frame/<name>` with `--channels`), and take commands from the one source
//! named by `--cmd-source`: `radio.t8l.cmd/<source>`, never a wildcard. With no `--cmd-source`
//! the cog subscribes to nothing and takes no commands from the bus. A background thread owns
//! the connection and reconnects; the main loop publishes through [`BusSink`], which drops a
//! body when the bus is down (stdout still carries it).

use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cog_t8l_link::transport::Sink;
use cog_t8l_link::wire::{parse_command_value, Topic, SCHEMA_CMD, TOPIC_CMD};
use serde_json::Value;

use crate::bus::{retry_after, wall_ns, Bus};
use crate::stdio::Incoming;

type Shared = Arc<Mutex<Option<Arc<Bus>>>>;

#[derive(Clone)]
pub struct BusSink {
    shared: Shared,
    source: String,
}

impl Sink for BusSink {
    fn publish(&mut self, topic: Topic, body: &Value) {
        let bus = self.shared.lock().ok().and_then(|g| g.clone());
        let Some(bus) = bus.filter(|b| !b.is_closed()) else {
            return;
        };
        if let Err(e) = bus.publish(
            topic.name(),
            &self.source,
            topic.schema(),
            wall_ns(),
            body.clone(),
        ) {
            eprintln!("t8l-link: bus publish {}: {e}", topic.name());
        }
    }
}

/// Whether a delivered command is from the configured source. The subscription already names
/// that source; this is the second check, so a broker that delivers more than it was asked for
/// still cannot make the cog act on another publisher's command.
fn from_configured(msg_source: &str, configured: &str) -> bool {
    msg_source == configured
}

/// Connect (and keep reconnecting) to the broker at `path`; commands from `cmd_source` (when
/// there is one) go to `tx`.
pub fn spawn(
    path: String,
    source: String,
    cmd_source: Option<String>,
    tx: Sender<Incoming>,
) -> BusSink {
    let shared: Shared = Arc::default();
    let sink = BusSink {
        shared: shared.clone(),
        source,
    };
    std::thread::spawn(move || loop {
        let token = std::env::var("WEFTOS_COGBUS_TOKEN").unwrap_or_default();
        let wait = match Bus::connect(&path, &token) {
            Ok(bus) => match subscribe(&bus, cmd_source.as_deref()) {
                Ok(()) => {
                    eprintln!("t8l-link: bus connected to {path} (node {})", bus.node_id);
                    serve(bus, &shared, cmd_source.as_deref(), &tx);
                    Duration::from_secs(2)
                }
                Err(e) => {
                    eprintln!("t8l-link: bus subscribe: {e}");
                    retry_after(&e)
                }
            },
            Err(e) => {
                eprintln!("t8l-link: bus: {e}");
                retry_after(&e)
            }
        };
        std::thread::sleep(wait);
    });
    sink
}

/// Subscribe to the one command topic, or to nothing when no source is configured.
fn subscribe(bus: &Bus, cmd_source: Option<&str>) -> Result<(), String> {
    match cmd_source {
        Some(src) => bus
            .subscribe(&format!("{TOPIC_CMD}/{src}"), SCHEMA_CMD)
            .map(|_| ()),
        None => Ok(()),
    }
}

/// Forward commands until the connection closes.
fn serve(bus: Bus, shared: &Shared, cmd_source: Option<&str>, tx: &Sender<Incoming>) {
    let Some(msgs) = bus.take_msgs() else {
        return;
    };
    let bus = Arc::new(bus);
    if let Ok(mut g) = shared.lock() {
        *g = Some(bus.clone());
    }
    loop {
        match msgs.recv_timeout(Duration::from_millis(500)) {
            Ok(m) => {
                if !cmd_source.is_some_and(|c| from_configured(&m.source_id, c)) {
                    eprintln!(
                        "t8l-link: dropped a command from bus source {:?}",
                        m.source_id
                    );
                    continue;
                }
                if tx.send(parse_command_value(&m.body)).is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) if !bus.is_closed() => {}
            Err(_) => break,
        }
    }
    if let Ok(mut g) = shared.lock() {
        *g = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_configured_source_is_accepted() {
        assert!(from_configured("scope0", "scope0"));
        for other in ["scope1", "", "*", "scope0 ", "SCOPE0", "t8l0"] {
            assert!(!from_configured(other, "scope0"), "{other:?}");
        }
    }
}
