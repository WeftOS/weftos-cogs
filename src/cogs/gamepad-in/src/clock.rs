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
