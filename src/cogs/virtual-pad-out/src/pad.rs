//! The virtual-pad backend seam. The cog talks to a `VirtualPad`; ViGEm is one
//! implementation (Windows only, `vigem.rs`) and can be replaced without touching the
//! safety logic in `driver.rs`.

use crate::report::XusbReport;
use std::fmt;

/// Why a backend could not be opened or refused an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PadError {
    /// No backend exists here (wrong platform, or the driver is not installed).
    Unavailable(String),
    /// The backend is present but refused this operation.
    Rejected(String),
}

impl fmt::Display for PadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(s) => write!(f, "no virtual-pad backend: {s}"),
            Self::Rejected(s) => write!(f, "virtual pad rejected the update: {s}"),
        }
    }
}

impl std::error::Error for PadError {}

/// A virtual controller that can be told its whole state.
pub trait VirtualPad {
    fn backend(&self) -> &'static str;
    fn update(&mut self, report: &XusbReport) -> Result<(), PadError>;
}

/// Prints each report instead of sending it (`--dry-run`).
pub struct DryRunPad<W: std::io::Write> {
    out: W,
}

impl<W: std::io::Write> DryRunPad<W> {
    pub fn new(out: W) -> Self {
        Self { out }
    }
}

impl<W: std::io::Write> VirtualPad for DryRunPad<W> {
    fn backend(&self) -> &'static str {
        "dry-run"
    }

    fn update(&mut self, report: &XusbReport) -> Result<(), PadError> {
        let line = serde_json::json!({"event": "report", "report": report.to_json()});
        writeln!(self.out, "{line}").map_err(|e| PadError::Rejected(e.to_string()))
    }
}
