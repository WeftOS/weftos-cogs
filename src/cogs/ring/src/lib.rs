//! The ring cog: a durable buffer to put in front of a cog's input or behind its output,
//! with no change to that cog.
//!
//! - [`config`]: the command line (modes, topics, sizes, the gate).
//! - [`record`]: what is stored per message: the body unchanged, and its time.
//! - [`gate`]: when to publish, when the cursor may pass a message, when to replay.
//!
//! The ring itself is `cog-ring-core`. The native binary (`src/main.rs`) adds the bus
//! client, the TCP intake and the directory lock; `wasm` is the surface for wasm32 hosts.

#![forbid(unsafe_code)]

pub mod config;
pub mod gate;
pub mod record;
#[cfg(target_arch = "wasm32")]
pub mod wasm;

pub use cog_ring_core as core;
