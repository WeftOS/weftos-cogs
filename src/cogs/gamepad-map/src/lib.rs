//! cog-gamepad-map: deadzone, response curve, calibration and per-game profiles for
//! gamepad frames (ADR-191).
//!
//! The library holds everything except platform I/O, so it builds for native hosts and for
//! `wasm32-unknown-unknown`. Reading stdin, writing stdout, the cogbus and (natively) the
//! profile directory live in the `cog-gamepad-map` binary and in [`fs_store`].

pub mod engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod fs_store;
pub mod mapper;
pub mod profile;
pub mod sim;
pub mod storage;
#[cfg(target_arch = "wasm32")]
pub mod wasm;
pub mod wire;
