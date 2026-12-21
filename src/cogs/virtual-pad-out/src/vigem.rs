//! ViGEm backend: a virtual wired Xbox 360 controller through `vigem-client`.
//! Windows only. ViGEmBus is retired upstream (ADR-192); this is the only file that
//! names the crate.

use cog_virtual_pad_out::pad::{PadError, VirtualPad};
use cog_virtual_pad_out::report::XusbReport;
use vigem_client::{Client, Error, TargetId, XButtons, XGamepad, Xbox360Wired};

const NAME: &str = "vigem-xbox360";

fn map(e: Error) -> PadError {
    match e {
        Error::BusNotFound => PadError::Unavailable(
            "the ViGEmBus driver is not installed (see the guide, page setup)".into(),
        ),
        other => PadError::Rejected(other.to_string()),
    }
}

/// Connect to the driver only; plugs nothing in.
pub fn probe() -> Result<&'static str, PadError> {
    Client::connect().map(|_| NAME).map_err(map)
}

pub struct ViGEmPad {
    target: Xbox360Wired<Client>,
}

impl ViGEmPad {
    pub fn open() -> Result<Self, PadError> {
        let client = Client::connect().map_err(map)?;
        let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        target.plugin().map_err(map)?;
        target.wait_ready().map_err(map)?;
        Ok(Self { target })
    }
}

impl VirtualPad for ViGEmPad {
    fn backend(&self) -> &'static str {
        NAME
    }

    fn update(&mut self, r: &XusbReport) -> Result<(), PadError> {
        let pad = XGamepad {
            buttons: XButtons(r.buttons),
            left_trigger: r.left_trigger,
            right_trigger: r.right_trigger,
            thumb_lx: r.thumb_lx,
            thumb_ly: r.thumb_ly,
            thumb_rx: r.thumb_rx,
            thumb_ry: r.thumb_ry,
        };
        self.target.update(&pad).map_err(map)
    }
}
