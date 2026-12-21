//! Opening the platform backend. Only Windows has one.

use cog_virtual_pad_out::pad::{PadError, VirtualPad};

#[cfg(windows)]
pub fn open() -> Result<Box<dyn VirtualPad>, PadError> {
    crate::vigem::ViGEmPad::open().map(|p| Box::new(p) as Box<dyn VirtualPad>)
}

#[cfg(not(windows))]
pub fn open() -> Result<Box<dyn VirtualPad>, PadError> {
    Err(PadError::Unavailable(
        "the virtual Xbox 360 device exists only on Windows (ViGEmBus); use --dry-run to see the reports"
            .into(),
    ))
}

/// Check the backend is present without plugging a device in.
#[cfg(windows)]
pub fn probe() -> Result<&'static str, PadError> {
    crate::vigem::probe()
}

/// Check the backend is present without plugging a device in.
#[cfg(not(windows))]
pub fn probe() -> Result<&'static str, PadError> {
    open().map(|b| b.backend())
}
