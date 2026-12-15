//! Crash-test hook, as in the seed-store ring.
//!
//! `RING_PAUSE_AT=<point>:<n>` makes the n-th pass through `point` write the point's name
//! to the file named by `RING_PAUSE_MARK` and then sleep forever, so a harness can kill the
//! process at exactly that step. Without the variable the hook does nothing.
//!
//! Points: `append` (a record is written, not yet fsynced), `commit` (an fsync finished,
//! before the caller acknowledges), `publish` (an entry was published, the cursor not yet
//! advanced), `cursor-written` (cursor bytes written, not yet fsynced), `cursor-synced`
//! (cursor durable, covered slots not yet retired).

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, OnceLock};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

/// Environment variable that arms the hook: `<point>:<n>`.
pub const ENV_PAUSE_AT: &str = "RING_PAUSE_AT";
/// Environment variable naming the file the hook writes when it pauses.
pub const ENV_PAUSE_MARK: &str = "RING_PAUSE_MARK";

#[cfg(not(target_arch = "wasm32"))]
fn armed() -> Option<&'static (String, u64)> {
    static SPEC: OnceLock<Option<(String, u64)>> = OnceLock::new();
    SPEC.get_or_init(|| {
        let spec = std::env::var(ENV_PAUSE_AT).ok()?;
        let (point, n) = spec.split_once(':')?;
        Some((point.to_owned(), n.parse().unwrap_or(1)))
    })
    .as_ref()
}

/// Passes through `point`; pauses forever on the armed pass. A no-op on wasm32.
#[cfg(target_arch = "wasm32")]
pub fn hook(_point: &str) {}

/// Passes through `point`; pauses forever on the armed pass. A caller may add its own
/// points (the ring cog marks its publish step).
#[cfg(not(target_arch = "wasm32"))]
pub fn hook(point: &str) {
    let Some((want, n)) = armed() else { return };
    if want != point {
        return;
    }
    static COUNTS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
    let hit = {
        let mut g = COUNTS.lock().expect("hook counter lock poisoned");
        let c = g
            .get_or_insert_with(HashMap::new)
            .entry(point.to_owned())
            .or_insert(0);
        *c += 1;
        *c == *n
    };
    if hit {
        if let Ok(mark) = std::env::var(ENV_PAUSE_MARK) {
            // Best effort: the harness also times out if the mark never appears.
            let _ = std::fs::write(mark, point);
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
}
