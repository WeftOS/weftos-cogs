//! The platform input layers behind [`PadSource`]: the only code that touches an input
//! library.
//!
//! - Windows and macOS: gilrs (`hid_gilrs`).
//! - Linux: the pure-Rust evdev crate over `/dev/input/event*` (`hid_evdev`). gilrs on
//!   Linux needs the system libudev, which the CI build and the ARM cross-builds lack.
//! - Anything else native: no backend; the cog reports `no_source` and says so.
//!
//! The browser build reads the Gamepad API in `web` instead.

use crate::pad::PadSource;

#[cfg(any(windows, target_os = "macos"))]
mod gilrs_backend {
    pub use crate::hid_gilrs::GilrsPads as Pads;
}

#[cfg(target_os = "linux")]
mod evdev_backend {
    pub use crate::hid_evdev::EvdevPads as Pads;
}

/// Open the input layer this platform has.
///
/// # Errors
/// The reason it could not be opened (no backend on this platform, or the backend failed
/// to start). The caller reports it as `no_source`.
pub fn open() -> Result<Box<dyn PadSource>, String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        gilrs_backend::Pads::open().map(|p| Box::new(p) as Box<dyn PadSource>)
    }
    #[cfg(target_os = "linux")]
    {
        evdev_backend::Pads::open().map(|p| Box::new(p) as Box<dyn PadSource>)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Err(
            "no joystick backend for this platform (Windows, macOS and Linux are supported)"
                .to_string(),
        )
    }
}
