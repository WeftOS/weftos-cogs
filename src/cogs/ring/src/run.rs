//! The run loop: one thread takes input, commits, reads reader counts and publishes.
//!
//! Each pass: take input (intake lines or bus deliveries) and commit it; every poll period
//! read the broker's reader counts; let the gate pass the cursor over what was held long
//! enough and publish what it hands out. A health line goes to stdout and to
//! `telemetry/<name>` every interval, and `status.json` in the ring directory is rewritten
//! for `--once`.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use cog_ring::config::{Config, Mode};
use cog_ring::gate::{Gate, Pace, Readers, observe};
use cog_ring::record::Stored;
use cog_ring_core::{FileStorage, OrderedConfig, OrderedRing, RingConfig, RingError, pause_point};
use serde_json::{Value, json};

use crate::bus;
use crate::intake::Intake;

const TAG: &str = "cog-ring:";
/// Most bus deliveries taken per pass.
const DRAIN: usize = 1024;

fn now_ms() -> u64 {
    bus::wall_ns() / 1_000_000
}

fn log(v: Value) {
    eprintln!("{TAG} {v}");
}

struct Link {
    bus: Option<bus::Bus>,
    msgs: Option<Receiver<bus::Msg>>,
    retry_at: Instant,
    error: Option<String>,
    connects: u64,
}

/// Counters for the health line.
#[derive(Default)]
struct Counts {
    received: u64,
    lost_full: u64,
    published: u64,
    publish_errors: u64,
}

pub struct Runner {
    cfg: Config,
    ring: OrderedRing<FileStorage>,
    gate: Gate,
    intake: Option<Intake>,
    link: Link,
    readers: Readers,
    gated: Vec<(String, usize)>,
    /// Broker drops on the gated topics at the last poll.
    drops: Option<u64>,
    /// Times the broker dropped from a gated reader queue (each one replayed).
    drop_events: u64,
    pace: Pace,
    counts: Counts,
    last_poll: Instant,
    last_health: Instant,
    /// Log the first position published after an open or a rewind.
    announce: bool,
}

impl Runner {
    /// Opens the ring (replaying past its cursor) and the intake endpoint.
    ///
    /// # Errors
    /// A message for an unusable ring or endpoint.
    pub fn open(cfg: Config) -> Result<Self, String> {
        let oc = OrderedConfig {
            ring: RingConfig {
                slots: cfg.slots,
                slot_bytes: cfg.slot_kib * 1024,
            },
            when_full: cfg.when_full,
        };
        let ring = OrderedRing::open(&cfg.dir, oc).map_err(|e| format!("ring {}: {e}", cfg.dir))?;
        log(
            json!({"event": "open", "mode": cfg.mode.name(), "cursor": ring.cursor(),
            "head": ring.head(), "replay": ring.stats().replayed}),
        );
        let intake = match &cfg.mode {
            Mode::Intake { listen } => {
                Some(Intake::bind(listen).map_err(|e| format!("listen {listen}: {e}"))?)
            }
            _ => None,
        };
        let out = match &cfg.out_source {
            Some(s) => format!("{}/{s}", cfg.out_kind),
            None => format!("{}/*", cfg.out_kind),
        };
        let mut gated = vec![(out, cfg.min_readers)];
        gated.extend(cfg.require.iter().map(|f| (f.topic(), 1)));
        Ok(Self {
            gate: Gate::new(u64::try_from(cfg.hold.as_millis()).unwrap_or(u64::MAX)),
            cfg,
            ring,
            intake,
            link: Link {
                bus: None,
                msgs: None,
                retry_at: Instant::now(),
                error: None,
                connects: 0,
            },
            readers: Readers::Missing,
            gated,
            drops: None,
            drop_events: 0,
            // Half the broker's default reader queue (256) per poll period to start.
            pace: Pace::new(128, 4096),
            counts: Counts::default(),
            last_poll: Instant::now(),
            last_health: Instant::now(),
            announce: true,
        })
    }

    /// Runs until the process is stopped. Returns only on a ring failure, which the
    /// supervisor answers with a restart (the ring recovers on open).
    pub fn run(&mut self) -> String {
        loop {
            match self.pass() {
                Ok(busy) => {
                    if !busy {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Err(e) => return format!("ring failure: {e}"),
            }
        }
    }

    fn pass(&mut self) -> Result<bool, RingError> {
        self.connect();
        let mut busy = self.take_input()?;
        if self.last_poll.elapsed() >= self.cfg.poll {
            self.last_poll = Instant::now();
            let seen = match self.link.bus.as_ref().map(bus::Bus::list) {
                Some(Ok(list)) => Some(observe(&list, &self.gated)),
                _ => None,
            };
            let dropped = match (seen, self.drops) {
                (Some(o), Some(last)) => o.drops > last,
                _ => false,
            };
            self.drops = seen.map(|o| o.drops);
            self.pace.period(dropped);
            self.readers = match seen {
                // A reader queue dropped what the ring counted as sent: replay it.
                Some(_) if dropped => {
                    self.drop_events += 1;
                    Readers::Missing
                }
                Some(o) => o.readers,
                None => Readers::Missing,
            };
        }
        let before = self.gate.rewinds();
        // At 0 nothing more goes out this period, but held messages may still be passed.
        let max = self.cfg.batch.min(self.pace.left());
        let batch = self
            .gate
            .tick(&mut self.ring, now_ms(), self.readers, max)?;
        self.pace.spent(batch.len());
        if self.gate.rewinds() > before {
            log(json!({"event": "rewind", "cursor": self.ring.cursor()}));
            self.announce = true;
        }
        busy |= !batch.is_empty();
        for e in batch {
            let Some(b) = self.link.bus.as_ref() else {
                self.gate.rewind();
                break;
            };
            let stored = Stored::decode(&e.body).map_err(RingError::Corrupt)?;
            let (kind, source) = e.topic.split_once('/').unwrap_or((&e.topic, "ring"));
            match b.publish(kind, source, &self.cfg.schema, stored.t_ns, stored.body) {
                Ok(()) => {
                    pause_point("publish");
                    if self.announce {
                        log(
                            json!({"event": "publish-from", "pos": e.pos, "cursor": self.ring.cursor()}),
                        );
                        self.announce = false;
                    }
                    self.gate.sent(e.pos, now_ms());
                    self.counts.published += 1;
                }
                Err(err) => {
                    self.counts.publish_errors += 1;
                    self.link.error = Some(err);
                    self.gate.rewind();
                    self.announce = true;
                    break;
                }
            }
        }
        if self.last_health.elapsed() >= self.cfg.interval {
            self.last_health = Instant::now();
            self.health();
        }
        Ok(busy)
    }

    fn connect(&mut self) {
        if self.link.bus.as_ref().is_some_and(|b| !b.is_closed()) {
            return;
        }
        if self.link.bus.take().is_some() {
            self.link.msgs = None;
            self.readers = Readers::Missing;
            self.gate.rewind();
            self.announce = true;
            log(json!({"event": "bus-lost"}));
        }
        if Instant::now() < self.link.retry_at {
            return;
        }
        let Some(path) = self.cfg.bus.clone() else {
            self.link.error = Some("no bus (--bus or WEFTOS_COGBUS)".into());
            self.link.retry_at = Instant::now() + Duration::from_secs(5);
            return;
        };
        let token = std::env::var("WEFTOS_COGBUS_TOKEN").unwrap_or_default();
        let r = bus::Bus::connect(&path, &token).and_then(|b| {
            if let Mode::Relay { input } | Mode::Output { input } = &self.cfg.mode {
                b.subscribe(&input.topic(), &self.cfg.schema)?;
            }
            Ok(b)
        });
        match r {
            Ok(b) => {
                self.link.msgs = b.take_msgs();
                self.link.bus = Some(b);
                self.link.error = None;
                self.link.connects += 1;
                log(json!({"event": "bus-up", "connects": self.link.connects}));
            }
            Err(e) => {
                self.link.retry_at = Instant::now() + bus::retry_after(&e);
                self.link.error = Some(e);
            }
        }
    }

    fn take_input(&mut self) -> Result<bool, RingError> {
        if let Some(intake) = &mut self.intake {
            let p = intake.pass(&mut self.ring, &self.cfg, bus::wall_ns())?;
            self.counts.received += p.stored as u64;
            return Ok(p.stored + p.busy > 0);
        }
        let Some(rx) = &self.link.msgs else {
            return Ok(false);
        };
        let mut n = 0;
        while n < DRAIN {
            let Ok(m) = rx.try_recv() else { break };
            n += 1;
            let source = self.cfg.out_source.as_deref().unwrap_or(&m.source_id);
            let topic = format!("{}/{source}", self.cfg.out_kind);
            let data = Stored {
                t_ns: m.t_ns,
                body: m.body,
            }
            .encode()
            .map_err(RingError::Corrupt);
            match data.and_then(|d| self.ring.append(&topic, &d)) {
                Ok(_) => self.counts.received += 1,
                // Under backpressure a bus input cannot be refused upstream: it is lost,
                // and counted (codex I6).
                Err(RingError::Full | RingError::TooLarge { .. } | RingError::Corrupt(_)) => {
                    self.counts.lost_full += 1;
                }
                Err(e) => return Err(e),
            }
        }
        if n > 0 {
            self.ring.commit()?;
        }
        Ok(n > 0)
    }

    fn health(&mut self) {
        let st = self.ring.stats();
        let connected = self.link.bus.is_some();
        let status = if connected { "ok" } else { "no_source" };
        let line = json!({
            "status": status, "mode": self.cfg.mode.name(),
            "cursor": self.ring.cursor(), "head": self.ring.head(),
            "durable_head": self.ring.durable_head(), "backlog": self.ring.backlog(),
            "in_flight": self.gate.in_flight(),
            "readers": matches!(self.readers, Readers::Present),
            "received": self.counts.received, "published": self.counts.published,
            "lost_full": self.counts.lost_full, "dropped_oldest": st.dropped,
            "replayed_at_open": st.replayed, "rewinds": self.gate.rewinds(),
            "broker_drop_events": self.drop_events, "pace_per_poll": self.pace.quota(),
            "publish_errors": self.counts.publish_errors,
            "bus": {"connected": connected, "connects": self.link.connects, "error": self.link.error},
            "timestamp": now_ms() / 1000,
        });
        println!("{line}");
        crate::write_status(&self.cfg.dir, &line);
        if let Some(b) = &self.link.bus {
            let i = |n: &str, v: f64| json!({"name": n, "value": v, "unit": ""});
            let items = vec![
                i("ring.cursor", self.ring.cursor() as f64),
                i("ring.backlog", self.ring.backlog() as f64),
                i("ring.received", self.counts.received as f64),
                i("ring.published", self.counts.published as f64),
                i("ring.lost", (self.counts.lost_full + st.dropped) as f64),
                i("ring.rewinds", self.gate.rewinds() as f64),
                i("bus.connected", 1.0),
            ];
            let body = json!({"source_id": self.cfg.name, "node_id": b.node_id, "t_ns": bus::wall_ns(),
                "seq": self.last_health_seq(), "items": items});
            if let Err(e) = b.publish(
                "telemetry",
                &self.cfg.name,
                "telemetry.v1",
                bus::wall_ns(),
                body,
            ) {
                log(json!({"event": "telemetry-error", "error": e}));
            }
        }
    }

    fn last_health_seq(&self) -> u64 {
        now_ms() / self.cfg.interval.as_millis().max(1) as u64
    }
}
