//! Iteration over the lines of a `BufRead`, yielding bytes including the line terminator.
//!
//! The `bytelines` crate strips both `\n` and a preceding `\r` from every line. Delta needs to
//! distinguish CRLF-terminated lines from LF-terminated ones so that it can retain the original
//! line ending in its output (see issue #754).

use std::io::{self, BufRead};

pub struct ByteLines<B>
where
    B: BufRead,
{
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

    /// Return the next line, including its `\n` (or `\r\n`) terminator if present.
    pub fn next(&mut self) -> Option<io::Result<&[u8]>> {
        self.buffer.clear();
        match self.reader.read_until(b'\n', &mut self.buffer) {
            Ok(0) => None,
            Ok(_) => Some(Ok(&self.buffer)),
            Err(err) => Some(Err(err)),
        }
    }
}

pub trait ByteLinesReader<B>
where
    B: BufRead,
{
    fn byte_lines(self) -> ByteLines<B>;
}

impl<B: BufRead> ByteLinesReader<B> for B {
    fn byte_lines(self) -> ByteLines<Self> {
        ByteLines::new(self)
    }
}
