//! Splits a byte stream into lines.

use thiserror::Error;

/// Longest line in bytes, without the line break.
pub const MAX_LINE: usize = 4 * 1024 * 1024;

/// A line exceeds [`MAX_LINE`]. The connection must be closed.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("line is too long")]
pub struct LineTooLong;

/// Collects bytes and hands out complete lines.
#[derive(Debug, Default)]
pub struct LineReader {
    buffer: Vec<u8>,
    /// Bytes at the front that were already handed out.
    used: usize,
    /// Bytes at the front known to hold no unread line break.
    searched: usize,
}

impl LineReader {
    /// Adds received bytes. Read all lines before adding more.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.drain(..self.used);
        self.searched -= self.used;
        self.used = 0;
        self.buffer.extend_from_slice(bytes);
    }

    /// The next complete line without its line break, or `None` for now.
    pub fn next_line(&mut self) -> Result<Option<&[u8]>, LineTooLong> {
        let found = self.buffer[self.searched..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|offset| self.searched + offset);
        let start = self.used;
        let end = found.unwrap_or(self.buffer.len());
        if end - start > MAX_LINE {
            return Err(LineTooLong);
        }
        if found.is_none() {
            self.searched = end;
            return Ok(None);
        }
        self.used = end + 1;
        self.searched = self.used;
        Ok(Some(&self.buffer[start..end]))
    }

    /// How many bytes of an incomplete line are waiting.
    pub fn pending(&self) -> usize {
        self.buffer.len() - self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(reader: &mut LineReader) -> Vec<String> {
        let mut lines = Vec::new();
        while let Some(line) = reader.next_line().unwrap() {
            lines.push(String::from_utf8(line.to_vec()).unwrap());
        }
        lines
    }

    #[test]
    fn lines_do_not_depend_on_how_bytes_arrive() {
        let input = b"one\n\ntwo\nthree";
        for size in 1..=input.len() {
            let mut reader = LineReader::default();
            let mut found = Vec::new();
            for chunk in input.chunks(size) {
                reader.push(chunk);
                found.extend(lines(&mut reader));
            }
            assert_eq!(found, ["one", "", "two"], "chunks of {size}");
            assert_eq!(reader.pending(), 5);
            reader.push(b"\n");
            assert_eq!(lines(&mut reader), ["three"]);
            assert_eq!(reader.pending(), 0);
        }
    }

    #[test]
    fn longest_line_passes_and_one_more_byte_does_not() {
        let mut reader = LineReader::default();
        reader.push(b"short\n");
        reader.push(&vec![b'x'; MAX_LINE]);
        assert_eq!(reader.next_line().unwrap(), Some(&b"short"[..]));
        assert_eq!(reader.next_line(), Ok(None));
        reader.push(b"\n");
        assert_eq!(reader.next_line().unwrap().unwrap().len(), MAX_LINE);

        // The end of the line is not needed to notice, so memory stays bounded.
        reader.push(&vec![b'x'; MAX_LINE + 1]);
        assert_eq!(reader.next_line(), Err(LineTooLong));

        let mut complete = LineReader::default();
        complete.push(&vec![b'x'; MAX_LINE + 1]);
        complete.push(b"\n");
        assert_eq!(complete.next_line(), Err(LineTooLong));
    }
}
