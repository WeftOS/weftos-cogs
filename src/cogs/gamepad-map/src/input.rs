//! A line reader with a length cap, so one hostile line cannot exhaust memory.

use std::io::{BufRead, Read};

/// Longest accepted line in bytes, newline excluded. A frame is a few hundred bytes.
pub const MAX_LINE: usize = 64 * 1024;

/// One input line.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A line with its `\n` or `\r\n` removed. Blank lines are not reported.
    Data(Vec<u8>),
    /// A line longer than the cap; its bytes were discarded up to the next newline.
    Oversized,
}

/// Read lines until end of input or until `on_line` returns `false`.
///
/// # Errors
/// The reader's I/O error.
pub fn read_lines<R: BufRead>(
    mut r: R,
    max: usize,
    mut on_line: impl FnMut(Line) -> bool,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = (&mut r).take(max as u64 + 2).read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Ok(());
        }
        let line = if buf.ends_with(b"\n") {
            buf.pop();
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            if buf.len() > max {
                Line::Oversized
            } else if buf.is_empty() {
                continue;
            } else {
                Line::Data(buf.clone())
            }
        } else if buf.len() > max {
            // No newline yet and already too long: discard the rest of this line.
            loop {
                buf.clear();
                let m = (&mut r).take(8192).read_until(b'\n', &mut buf)?;
                if m == 0 || buf.ends_with(b"\n") {
                    break;
                }
            }
            Line::Oversized
        } else {
            // Last line, no trailing newline.
            Line::Data(buf.clone())
        };
        if !on_line(line) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn lines(input: &[u8], max: usize) -> Vec<Line> {
        let mut out = Vec::new();
        read_lines(Cursor::new(input.to_vec()), max, |l| {
            out.push(l);
            true
        })
        .unwrap();
        out
    }

    fn d(s: &str) -> Line {
        Line::Data(s.as_bytes().to_vec())
    }

    #[test]
    fn splits_on_lf_and_crlf_and_keeps_an_unterminated_last_line() {
        assert_eq!(lines(b"a\nb\r\nc", 10), vec![d("a"), d("b"), d("c")]);
    }

    #[test]
    fn blank_lines_are_skipped() {
        assert_eq!(lines(b"\n\r\na\n\n", 10), vec![d("a")]);
    }

    #[test]
    fn oversized_lines_are_reported_and_the_next_line_is_intact() {
        let mut input = vec![b'x'; 50];
        input.extend_from_slice(b"\nok\n");
        assert_eq!(lines(&input, 10), vec![Line::Oversized, d("ok")]);
        // exactly at the cap is fine, one over is not
        assert_eq!(lines(b"0123456789\n", 10), vec![d("0123456789")]);
        assert_eq!(
            lines(b"01234567890\nz\n", 10),
            vec![Line::Oversized, d("z")]
        );
        // an oversized final line with no newline
        assert_eq!(lines(&[b'y'; 40], 10), vec![Line::Oversized]);
    }

    #[test]
    fn stops_when_the_callback_says_so() {
        let mut n = 0;
        read_lines(Cursor::new(b"a\nb\nc\n".to_vec()), 10, |_| {
            n += 1;
            n < 2
        })
        .unwrap();
        assert_eq!(n, 2);
    }
}
