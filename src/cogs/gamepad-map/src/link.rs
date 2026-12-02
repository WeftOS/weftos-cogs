//! The cogbus side (Unix only): subscribe to frames and profile messages, publish mapped
//! frames. Runs on its own threads and reconnects when the broker goes away.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::Arc;
use std::time::Duration;

use cog_gamepad_map::profile;
use cog_gamepad_map::wire::{FRAME_SCHEMA, MAPPED_SCHEMA};
use serde_json::Value;

use crate::bus::{retry_after, Bus};
use crate::Event;

const FRAME_KIND: &str = "input.gamepad.frame";
const PROFILE_KIND: &str = "input.gamepad.profile";
const MAPPED_KIND: &str = "input.gamepad.mapped";
const POLL: Duration = Duration::from_millis(100);
/// Mapped frames queued for the bus before new ones are dropped (and counted).
pub const OUT_QUEUE: usize = 256;

/// One mapped frame to publish.
pub struct Outgoing {
    pub t_ns: u64,
    pub body: Value,
}

/// Where to connect and what to call ourselves.
pub struct LinkConfig {
    pub path: String,
    pub name: String,
    /// Restrict the frame subscription to one source id (default: all).
    pub source: Option<String>,
    /// Subscribe to inputs; false when frames come from `--simulate`.
    pub subscribe: bool,
}

/// Start the bus worker. Returns the queue mapped frames go into.
pub fn spawn(cfg: LinkConfig, events: Sender<Event>) -> SyncSender<Outgoing> {
    let (tx, rx) = std::sync::mpsc::sync_channel(OUT_QUEUE);
    std::thread::spawn(move || run(&cfg, &events, &rx));
    tx
}

fn run(cfg: &LinkConfig, events: &Sender<Event>, out: &Receiver<Outgoing>) {
    let token = std::env::var("WEFTOS_COGBUS_TOKEN").unwrap_or_default();
    loop {
        let bus = match connect(cfg, &token) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[gamepad-map] bus: {e}");
                std::thread::sleep(retry_after(&e));
                continue;
            }
        };
        eprintln!(
            "[gamepad-map] bus: connected to {} (node {})",
            cfg.path, bus.node_id
        );
        let bus = Arc::new(bus);
        let msgs = if cfg.subscribe { bus.take_msgs() } else { None };
        let mut alive = true;
        std::thread::scope(|s| {
            if let Some(msgs) = msgs {
                let bus = Arc::clone(&bus);
                s.spawn(move || {
                    while !bus.is_closed() {
                        match msgs.recv_timeout(POLL) {
                            Ok(m) => {
                                let kind = m.topic.split('/').next().unwrap_or("");
                                let schema = if kind == PROFILE_KIND {
                                    profile::SCHEMA
                                } else {
                                    FRAME_SCHEMA
                                };
                                let mut body = m.body;
                                if let Some(o) = body.as_object_mut() {
                                    o.entry("schema")
                                        .or_insert_with(|| Value::String(schema.into()));
                                }
                                if events.send(Event::Value(body)).is_err() {
                                    return;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                });
            }
            let mut logged = false;
            while !bus.is_closed() {
                match out.recv_timeout(POLL) {
                    Ok(o) => {
                        let r = bus.publish(MAPPED_KIND, &cfg.name, MAPPED_SCHEMA, o.t_ns, o.body);
                        if let Err(e) = r {
                            if !logged {
                                eprintln!("[gamepad-map] bus publish: {e}");
                                logged = true;
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        alive = false;
                        break;
                    }
                }
            }
        });
        if !alive {
            return;
        }
    }
}

fn connect(cfg: &LinkConfig, token: &str) -> Result<Bus, String> {
    let bus = Bus::connect(&cfg.path, token)?;
    if cfg.subscribe {
        let src = cfg.source.as_deref().unwrap_or("*");
        bus.subscribe(&format!("{FRAME_KIND}/{src}"), FRAME_SCHEMA)?;
        bus.subscribe(&format!("{PROFILE_KIND}/*"), profile::SCHEMA)?;
    }
    Ok(bus)
}
