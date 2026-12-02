//! C-ABI exports of the pure conversion, so the `wasm32-unknown-unknown` cdylib carries
//! the report-conversion core that Android, iOS and browser hosts call. Plain numbers in
//! and out; no pointers, no allocation.
//!
//! The symbols are unmangled only on `wasm32`. A native build keeps the functions (the
//! tests call them) but exports nothing: an unmangled `vpad_*` symbol in a Windows or Unix
//! executable could collide with another library's.

use crate::report::{stick, trigger, BUTTON_MASK};

/// Stick value -1..1 to the XUSB i16. NaN is 0.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn vpad_stick(v: f64) -> i32 {
    i32::from(stick(v))
}

/// Trigger value 0..1 to the XUSB u8. NaN is 0.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn vpad_trigger(v: f64) -> u32 {
    u32::from(trigger(v))
}

/// XInput button mask with the undefined bits cleared.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn vpad_buttons(raw: u32) -> u32 {
    raw & u32::from(BUTTON_MASK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_agree_with_the_conversion() {
        assert_eq!(vpad_stick(1.0), 32767);
        assert_eq!(vpad_stick(f64::NAN), 0);
        assert_eq!(vpad_trigger(1.0), 255);
        assert_eq!(vpad_buttons(0xFFFF), 0xF7FF);
        assert_eq!(vpad_buttons(0x1_0000), 0, "bits above 16 are dropped");
    }
}
