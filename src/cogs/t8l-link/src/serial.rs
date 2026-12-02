//! The native [`Transport`]: a serial port opened with `serialport`, 8N1, no flow control, held
//! exclusively while the cog runs.

use std::io::{self, ErrorKind, Read, Write};
use std::time::Duration;

use cog_t8l_link::transport::Transport;

/// Reads wait at most this long, which sets the loop cadence (the radio is polled at 20 ms
/// while a calibration sweep runs).
const READ_TIMEOUT: Duration = Duration::from_millis(20);

pub struct SerialTransport(Box<dyn serialport::SerialPort>);

impl Transport for SerialTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match Read::read(&mut self.0, buf) {
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(0),
            other => other,
        }
    }

    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        Write::write_all(&mut self.0, frame)?;
        // flush drains the port, so the next frame is a separate USB write.
        self.0.flush()
    }
}

fn open_at(device: &str, baud: u32) -> Result<SerialTransport, String> {
    serialport::new(device, baud)
        .data_bits(serialport::DataBits::Eight)
        .stop_bits(serialport::StopBits::One)
        .parity(serialport::Parity::None)
        .flow_control(serialport::FlowControl::None)
        .timeout(READ_TIMEOUT)
        .open()
        .map(SerialTransport)
        .map_err(|e| e.to_string())
}

/// Open at the first rate in `plan` that works; returns the transport and the rate used.
pub fn open(device: &str, plan: &[u32]) -> Result<(SerialTransport, u32), String> {
    let mut last = "no baud rate to try".to_string();
    for &baud in plan {
        match open_at(device, baud) {
            Ok(t) => return Ok((t, baud)),
            Err(e) => last = format!("{device} at {baud}: {e}"),
        }
    }
    Err(last)
}
