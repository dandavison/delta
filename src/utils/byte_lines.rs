use std::io::{BufRead, Result};

/// Read lines as bytes, reusing one buffer. Each line is returned without its trailing \n, but
/// with any \r before the \n, so that a change to a line ending can be shown.
pub struct ByteLines<B: BufRead> {
    buffer: Vec<u8>,
    reader: B,
}

impl<B: BufRead> ByteLines<B> {
    pub fn new(reader: B) -> Self {
        Self {
            buffer: Vec::new(),
            reader,
        }
    }

    pub fn next(&mut self) -> Option<Result<&[u8]>> {
        self.buffer.clear();
        match self.reader.read_until(b'\n', &mut self.buffer) {
            Err(e) => Some(Err(e)),
            Ok(0) => None,
            Ok(_) => Some(Ok(self.buffer.strip_suffix(b"\n").unwrap_or(&self.buffer))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_line_endings() {
        let mut lines = ByteLines::new(&b"a\nb\r\n\r\nc"[..]);
        assert_eq!(lines.next().unwrap().unwrap(), b"a");
        assert_eq!(lines.next().unwrap().unwrap(), b"b\r");
        assert_eq!(lines.next().unwrap().unwrap(), b"\r");
        assert_eq!(lines.next().unwrap().unwrap(), b"c");
        assert!(lines.next().is_none());
    }
}
