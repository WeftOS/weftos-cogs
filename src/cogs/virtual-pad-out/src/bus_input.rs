//! The cogbus input (Unix only): subscribes to `input.gamepad.mapped/<source>` and feeds
//! the main loop, reconnecting with backoff.

use crate::bus;
use cog_virtual_pad_out::input::Event;
use cog_virtual_pad_out::report::Mapped;
use std::sync::mpsc::Sender;
use std::time::Duration;

pub fn spawn(path: String, source: String, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let token = std::env::var("WEFTOS_COGBUS_TOKEN").unwrap_or_default();
        let topic = format!("input.gamepad.mapped/{source}");
        loop {
            let session = bus::Bus::connect(&path, &token).and_then(|b| {
                b.subscribe(&topic, "gamepad.mapped.v1")?;
                let rx = b.take_msgs().ok_or("the bus gave no message receiver")?;
                Ok((b, rx))
            });
            match session {
                Ok((b, rx)) => {
                    eprintln!("virtual-pad-out: bus connected to {path}");
                    while !b.is_closed() {
                        if let Ok(m) = rx.recv_timeout(Duration::from_millis(100)) {
                            let ev = Mapped::from_json(&m.body).map_err(|e| e.to_string());
                            if tx.send(Event::Frame(ev)).is_err() {
                                return;
                            }
                        }
                    }
                    eprintln!("virtual-pad-out: bus closed, reconnecting");
                    std::thread::sleep(Duration::from_secs(1));
                }
                Err(e) => {
                    eprintln!("virtual-pad-out: bus: {e}");
                    std::thread::sleep(bus::retry_after(&e));
                }
            }
        }
    });
}
