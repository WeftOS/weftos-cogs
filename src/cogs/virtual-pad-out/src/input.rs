//! Input sources: JSON lines on stdin (every platform) and, on Unix, the cogbus.
//! Each source runs on its own thread and sends `Event`s to the main loop.

use crate::report::{FrameError, Mapped};
use std::io::BufRead;
use std::sync::mpsc::Sender;

/// Longest accepted input line. A mapped frame is a few hundred bytes.
pub const MAX_LINE: usize = 4096;

pub enum Event {
    Frame(Result<Mapped, String>),
    /// stdin reached end of file or failed.
    StdinEnded,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Eof,
    Text,
    TooLong,
}

/// Read one line into `buf` (without the newline), never holding more than `max` bytes.
/// An over-long line is discarded up to its newline and reported as `TooLong`.
pub fn next_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> std::io::Result<Line> {
    buf.clear();
    let mut too_long = false;
    let mut any = false;
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok(if !any {
                Line::Eof
            } else if too_long {
                Line::TooLong
            } else {
                Line::Text
            });
        }
        any = true;
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (chunk.len(), false),
        };
        let body = if done { &chunk[..take - 1] } else { chunk };
        if !too_long {
            if buf.len() + body.len() > max {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(body);
            }
        }
        r.consume(take);
        if done {
            return Ok(if too_long { Line::TooLong } else { Line::Text });
        }
    }
}

/// Parse one text line. Blank lines are `None`.
pub fn parse_line(bytes: &[u8]) -> Option<Result<Mapped, String>> {
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.trim(),
        Err(_) => return Some(Err("line is not UTF-8".into())),
    };
    if text.is_empty() {
        return None;
    }
    Some(
        serde_json::from_str::<serde_json::Value>(text)
            .map_err(|e| format!("not JSON: {e}"))
            .and_then(|v| Mapped::from_json(&v).map_err(|e: FrameError| e.to_string())),
    )
}

/// Read frames from `r` until it ends, then send `StdinEnded`.
pub fn pump_lines<R: BufRead>(mut r: R, tx: &Sender<Event>) {
    let mut buf = Vec::new();
    loop {
        let ev = match next_line(&mut r, &mut buf, MAX_LINE) {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong) => Some(Err(format!("line longer than {MAX_LINE} bytes"))),
            Ok(Line::Text) => parse_line(&buf),
        };
        if let Some(e) = ev {
            if tx.send(Event::Frame(e)).is_err() {
                return;
            }
        }
    }
    let _ = tx.send(Event::StdinEnded);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::mpsc::channel;

    const OK: &str = r#"{"lx":0,"ly":0,"rx":0,"ry":0,"lt":0,"rt":0,"buttons":1}"#;

    #[test]
    fn lines_split_and_eof_reported() {
        let mut r = Cursor::new(b"ab\ncd".to_vec());
        let mut b = Vec::new();
        assert_eq!(next_line(&mut r, &mut b, 16).unwrap(), Line::Text);
        assert_eq!(b, b"ab");
        assert_eq!(next_line(&mut r, &mut b, 16).unwrap(), Line::Text);
        assert_eq!(b, b"cd");
        assert_eq!(next_line(&mut r, &mut b, 16).unwrap(), Line::Eof);
    }

    #[test]
    fn overlong_line_is_discarded_and_the_next_one_survives() {
        let mut data = vec![b'x'; 100];
        data.extend_from_slice(b"\nok\n");
        let mut r = Cursor::new(data);
        let mut b = Vec::new();
        assert_eq!(next_line(&mut r, &mut b, 10).unwrap(), Line::TooLong);
        assert_eq!(next_line(&mut r, &mut b, 10).unwrap(), Line::Text);
        assert_eq!(b, b"ok");
    }

    #[test]
    fn parse_line_refuses_garbage_and_skips_blanks() {
        assert!(parse_line(b"   ").is_none());
        assert!(parse_line(OK.as_bytes()).unwrap().is_ok());
        assert!(parse_line(b"{nope").unwrap().is_err());
        assert!(parse_line(&[0xff, 0xfe]).unwrap().is_err());
        assert!(parse_line(br#"{"lx":0}"#).unwrap().is_err());
    }

    #[test]
    fn pump_sends_frames_then_stdin_ended() {
        let input = format!("{OK}\nbad\n\n{OK}\n");
        let (tx, rx) = channel();
        pump_lines(Cursor::new(input.into_bytes()), &tx);
        let evs: Vec<Event> = rx.try_iter().collect();
        assert_eq!(evs.len(), 4);
        assert!(matches!(evs[0], Event::Frame(Ok(_))));
        assert!(matches!(evs[1], Event::Frame(Err(_))));
        assert!(matches!(evs[2], Event::Frame(Ok(_))));
        assert!(matches!(evs[3], Event::StdinEnded));
    }
}
