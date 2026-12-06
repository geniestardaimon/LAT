/// Largest single line the parser keeps buffered before discarding it.
const MAX_LINE_BYTES: usize = crate::limits::MAX_LINE_BYTES as usize;

/// Incremental parser for a Server-Sent Events stream.
///
/// The parser only cares about `data:` lines: every such line counts as one
/// event, and its byte length is reported so the caller can record the size.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
    /// Bytes of `pending` that have already been searched for a newline, so a
    /// long line is not re-scanned from the start on every chunk.
    scanned: usize,
}

impl Events {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of the response body and return the byte length of every
    /// complete `data:` line found so far.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<usize> {
        self.pending.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut consumed = 0usize;
        while self.scanned < self.pending.len() {
            let offset = match self.pending[self.scanned..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                Some(offset) => offset,
                None => {
                    self.scanned = self.pending.len();
                    break;
                }
            };
            let end = self.scanned + offset;
            let line = strip_carriage_return(&self.pending[consumed..end]);
            if let Some(payload) = line.strip_prefix(b"data:") {
                let payload = payload.strip_prefix(b" ").unwrap_or(payload);
                events.push(payload.len());
            }
            consumed = end + 1;
            self.scanned = consumed;
        }
        if consumed > 0 {
            self.pending.drain(..consumed);
            self.scanned -= consumed;
        }
        if self.pending.len() > MAX_LINE_BYTES {
            // A single line without a terminator cannot be an event; drop it so
            // the buffer stays bounded.
            self.pending.clear();
            self.scanned = 0;
        }
        events
    }
}

fn strip_carriage_return(line: &[u8]) -> &[u8] {
    match line.split_last() {
        Some((b'\r', rest)) => rest,
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_data_lines_across_chunks() {
        let mut events = Events::new();
        assert!(events.push(b"event: ping\nda").is_empty());
        assert_eq!(events.push(b"ta: hello\r\n\n"), vec![5]);
        assert_eq!(events.push(b"data:world\n"), vec![5]);
        assert_eq!(events.push(b": comment\n\n"), Vec::<usize>::new());
    }

    #[test]
    fn discards_an_oversized_line() {
        let mut events = Events::new();
        let huge = vec![b'x'; MAX_LINE_BYTES + 1];
        assert!(events.push(&huge).is_empty());
        assert!(events.pending.is_empty());
        assert_eq!(events.push(b"data: ok\n"), vec![2]);
    }
}
