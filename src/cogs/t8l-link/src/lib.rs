//! cog-t8l-link library: everything about the RadioMaster T8L except the port.
//!
//! - [`codec`]: the wire codec (pure).
//! - [`wire`]: the JSON-lines commands, events and state envelopes.
//! - [`gamepad`]: the optional `gamepad.frame.v1` stream built from the radio's raw channels.
//! - [`session`]: the sans-IO session (timers, request/response, write-and-verify).
//! - [`transport`]: the byte-stream seam the host implements, and the loop that drives it.
//! - [`sim`]: a fake radio built from the spec's vectors.
//!
//! Nothing here opens a port, reads a clock or spawns a thread, so the library builds for
//! `wasm32-unknown-unknown` as well as natively.

pub mod calib;
pub mod codec;
pub mod gamepad;
pub mod session;
pub mod sim;
pub mod transport;
pub mod vectors;
pub mod wire;
