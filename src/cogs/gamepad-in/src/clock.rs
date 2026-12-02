//! Wall-clock nanoseconds since the Unix epoch. The one place the platforms differ:
//! `SystemTime::now` panics on `wasm32-unknown-unknown`, so the browser reads `Date.now`.

#[cfg(not(target_arch = "wasm32"))]
pub fn wall_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

#[cfg(target_arch = "wasm32")]
pub fn wall_ns() -> u64 {
    (js_sys::Date::now() * 1_000_000.0) as u64
}

/// A monotonic clock for scheduling (heartbeats): nanoseconds since it was created. Unlike
/// [`wall_ns`] it never steps backwards or jumps when the system time is set.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
pub struct Mono(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl Mono {
    pub fn start() -> Self {
        Self(std::time::Instant::now())
    }

    pub fn now_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn mono_never_goes_backwards() {
        let c = Mono::start();
        let mut last = c.now_ns();
        for _ in 0..1000 {
            let n = c.now_ns();
            assert!(n >= last);
            last = n;
        }
    }
}
