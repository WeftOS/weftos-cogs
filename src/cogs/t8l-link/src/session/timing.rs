//! Session timings and the small public types shared with the host.

use serde_json::Value;

use crate::wire::Topic;

/// Spec timings (the vendor page's) plus the cog's own spacing. `Timing::fast()` is for tests.
#[derive(Debug, Clone)]
pub struct Timing {
    /// Device-info request: 2000 ms, 3 tries.
    pub info_timeout: u64,
    pub info_tries: u8,
    /// Channel-map and trim/centre requests: 500 ms, 3 tries.
    pub query_timeout: u64,
    pub query_tries: u8,
    pub status_period: u64,
    pub sweep_period: u64,
    /// Minimum spacing between two frames. One frame per write; the host drains each write.
    pub send_gap: u64,
    /// Wait after a settings write before reading it back.
    pub settle: u64,
    /// Calibration write: 3 sends, 500 ms apart.
    pub calib_gap: u64,
    pub calib_sends: u8,
    /// Bind: 2000 ms between start and end.
    pub bind_wait: u64,
    pub state_min_gap: u64,
    pub state_heartbeat: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            info_timeout: 2000,
            info_tries: 3,
            query_timeout: 500,
            query_tries: 3,
            status_period: 1000,
            sweep_period: 20,
            send_gap: 20,
            settle: 120,
            calib_gap: 500,
            calib_sends: 3,
            bind_wait: 2000,
            state_min_gap: 200,
            state_heartbeat: 5000,
        }
    }
}

impl Timing {
    pub fn fast() -> Self {
        Self {
            info_timeout: 50,
            query_timeout: 50,
            status_period: 100,
            sweep_period: 5,
            send_gap: 1,
            settle: 2,
            calib_gap: 10,
            bind_wait: 20,
            state_min_gap: 1,
            state_heartbeat: 1000,
            ..Self::default()
        }
    }
}

/// Where the session's radio is, for the state body.
#[derive(Debug, Clone)]
pub struct Origin {
    pub device: String,
    pub baud: u32,
    pub simulated: bool,
}

/// What the session asks the host to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Write this one frame, then drain the port before asking for the next.
    Send(Vec<u8>),
    Publish(Topic, Value),
}
