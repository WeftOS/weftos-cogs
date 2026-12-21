//! Core of the `virtual-pad-out` cog: everything except platform I/O.
//!
//! - [`report`]: the pure conversion from a `gamepad.mapped.v1` frame to an XUSB report.
//! - [`driver`]: the neutralise-on-stall and neutralise-on-end safety logic.
//! - [`pad`]: the `VirtualPad` backend trait.
//! - [`input`]: JSON-lines framing and parsing.
//!
//! It has no platform code, so it builds for `wasm32-unknown-unknown` (the report-conversion
//! core for Android, iOS and the browser; the virtual device itself is Windows only) as well
//! as natively. The ViGEm backend, the cogbus client and the CLI live in the binary.

pub mod driver;
pub mod ffi;
pub mod input;
pub mod pad;
pub mod report;
