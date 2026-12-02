//! gamepad-in: everything except platform I/O. Frame building, normalisation, device
//! selection, the simulator, argument parsing and the JSON-lines reports live here so the
//! native binary and the wasm build share them (ADR-190).
//!
//! Platform input: gilrs on Windows and macOS, evdev on Linux (`hid`), the browser Gamepad
//! API on `wasm32` (`web`). The cogbus client is Unix-only (`bus`, `link`).

pub mod args;
pub mod clock;
pub mod evmap;
pub mod frame;
pub mod guide;
pub mod pad;
pub mod report;
pub mod sim;

#[cfg(not(target_arch = "wasm32"))]
pub mod hid;
#[cfg(target_os = "linux")]
mod hid_evdev;
#[cfg(any(windows, target_os = "macos"))]
mod hid_gilrs;
#[cfg(target_arch = "wasm32")]
pub mod web;

// bus.rs is the one file every bus cog carries unchanged, so the lint is allowed here rather
// than edited there.
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[allow(clippy::should_implement_trait)]
pub mod bus;
pub mod link;
