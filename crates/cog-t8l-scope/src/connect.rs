//! What the connection bar selects and what this build can do: the sources the chain can start
//! on, and the [`ChainConfig`] a selection becomes.

use crate::chain::{ChainConfig, FrameSource, LinkSource, VirtualOut};

/// What this build can do; the UI offers only these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Real serial ports (native).
    pub serial: bool,
    /// `gamepad-in` as a child process (native).
    pub hid: bool,
    /// The browser Gamepad API (web).
    pub browser_pad: bool,
    /// `virtual-pad-out` (native; a live pad only on Windows).
    pub virtual_pad: bool,
    /// Running a profile's launch command (native).
    pub launch: bool,
}

impl Caps {
    #[must_use]
    pub fn native() -> Self {
        Self {
            serial: true,
            hid: true,
            browser_pad: false,
            virtual_pad: true,
            launch: true,
        }
    }

    #[must_use]
    pub fn web() -> Self {
        Self {
            serial: false,
            hid: false,
            browser_pad: true,
            virtual_pad: false,
            launch: false,
        }
    }

    /// Whether `virtual-pad-out` can present a real controller here.
    #[must_use]
    pub fn live_pad(self) -> bool {
        self.virtual_pad && cfg!(windows)
    }
}

/// A source the user can start the chain on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The simulated T8L inside `t8l-link`.
    Simulate,
    /// A T8L on a serial port.
    T8lPort,
    /// Any HID pad through `gamepad-in`.
    Hid,
    /// `gamepad-in`'s synthetic pad.
    HidSimulated,
    /// The browser Gamepad API.
    Browser,
}

impl Mode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Simulate => "Simulated T8L",
            Self::T8lPort => "T8L on a serial port",
            Self::Hid => "HID gamepad (gamepad-in)",
            Self::HidSimulated => "Simulated gamepad (gamepad-in)",
            Self::Browser => "Browser gamepad",
        }
    }

    /// The modes a build offers.
    #[must_use]
    pub fn available(caps: Caps) -> Vec<Mode> {
        let mut v = vec![Self::Simulate];
        if caps.serial {
            v.push(Self::T8lPort);
        }
        if caps.hid {
            v.push(Self::Hid);
            v.push(Self::HidSimulated);
        }
        if caps.browser_pad {
            v.push(Self::Browser);
        }
        v
    }
}

/// What the connection bar has selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connect {
    pub mode: Mode,
    pub port: String,
    /// Stream the radio's channels to the Controller tab (`t8l-link --channels`).
    pub channels: bool,
    pub virtual_out: VirtualOut,
}

impl Connect {
    /// The chain this selection starts.
    ///
    /// # Errors
    /// A sentence when the selection is incomplete (a serial port mode with no port).
    pub fn to_config(&self) -> Result<ChainConfig, String> {
        let t8l_frames = if self.channels {
            FrameSource::T8lChannels
        } else {
            FrameSource::None
        };
        let (link, frames) = match self.mode {
            Mode::Simulate => (Some(LinkSource::Simulate), t8l_frames),
            Mode::T8lPort => {
                let port = self.port.trim();
                if port.is_empty() {
                    return Err("choose a serial port first".into());
                }
                (Some(LinkSource::Port(port.to_string())), t8l_frames)
            }
            Mode::Hid => (None, FrameSource::GamepadIn { simulate: false }),
            Mode::HidSimulated => (None, FrameSource::GamepadIn { simulate: true }),
            Mode::Browser => (None, FrameSource::Browser),
        };
        Ok(ChainConfig {
            link,
            frames,
            virtual_out: self.virtual_out,
        })
    }
}
