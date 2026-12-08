/// Largest single line the parser keeps buffered before discarding it.
const MAX_LINE_BYTES: usize = crate::limits::MAX_LINE_BYTES as usize;

/// Incremental parser for a Server-Sent Events stream.
///
/// The parser only cares about `data:` lines: every such line counts as one
/// event, and its byte length is reported so the caller can record the size.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
    /// Bytes of `pending` already searched for a line terminator.
    scanned: usize,
    /// Payload of the event currently being assembled.
    data: Vec<u8>,
    /// Whether the current event has at least one `data:` field.
    saw_data: bool,
    /// Whether the leading UTF-8 BOM has been checked.
    started: bool,
    /// A CR ended the previous chunk; swallow a leading LF that completes its
    /// CRLF pair.
    skip_lf: bool,
}

impl Events {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of the response body and return the byte length of every
    /// complete event found so far. A multi-line `data:` block is one event,
    /// dispatched by the blank line that ends it.
    pub fn push(&mut self, chunk: &[u8], events: &mut Vec<usize>) {
        self.pending.extend_from_slice(chunk);
        if self.skip_lf {
            if self.pending.first() == Some(&b'\n') {
                self.pending.remove(0);
            }
            self.skip_lf = false;
        }
        if !self.started && !self.pending.is_empty() {
            self.started = true;
            if self.pending.starts_with(&[0xEF, 0xBB, 0xBF]) {
                self.pending.drain(..3);
            }
        }
        events.clear();
        let mut consumed = 0usize;
        while self.scanned < self.pending.len() {
            let rest = &self.pending[self.scanned..];
            let Some(offset) = rest
                .iter()
                .position(|byte| *byte == b'\n' || *byte == b'\r')
            else {
                self.scanned = self.pending.len();
                break;
            };
            let end = self.scanned + offset;
            let terminator = if rest[offset] == b'\r' {
                if rest.get(offset + 1) == Some(&b'\n') {
                    2
                } else {
                    if self.scanned + offset + 1 == self.pending.len() {
                        self.skip_lf = true;
                    }
                    1
                }
            } else {
                1
            };
            let line = self.pending[consumed..end].to_vec();
            self.process_line(&line, events);
            consumed = end + terminator;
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
            self.data.clear();
            self.saw_data = false;
        }
    }

    fn process_line(&mut self, line: &[u8], events: &mut Vec<usize>) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            if self.saw_data {
                events.push(self.data.len());
            }
            self.data.clear();
            self.saw_data = false;
            return;
        }
        if line.starts_with(b":") {
            return;
        }
        let (field, value) = match line.iter().position(|byte| *byte == b':') {
            Some(colon) => (&line[..colon], &line[colon + 1..]),
            None => (line, &b""[..]),
        };
        if field == b"data" {
            if self.saw_data {
                self.data.push(b'\n');
            }
            let value = value.strip_prefix(b" ").unwrap_or(value);
            self.data.extend_from_slice(value);
            self.saw_data = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parser: &mut Events, chunk: &[u8]) -> Vec<usize> {
        let mut events = Vec::new();
        parser.push(chunk, &mut events);
        events
    }

    #[test]
    fn counts_events_not_lines() {
        let mut events = Events::new();
        assert!(feed(&mut events, b"event: ping\nda").is_empty());
        assert_eq!(feed(&mut events, b"ta: hello\r\n\n"), vec![5]);
        assert!(feed(&mut events, b"data:wor").is_empty());
        assert_eq!(feed(&mut events, b"ld\n\n"), vec![5]);
        assert!(feed(&mut events, b": comment\n\n").is_empty());
        assert_eq!(feed(&mut events, b"data: a\ndata: b\n\n"), vec![3]);
        assert_eq!(feed(&mut events, b"data: x\r\r"), vec![1]);
        let mut bom = Events::new();
        assert_eq!(feed(&mut bom, b"\xEF\xBB\xBFdata: bom\n\n"), vec![3]);
    }

    #[test]
    fn discards_an_oversized_line() {
        let mut events = Events::new();
        let huge = vec![b'x'; MAX_LINE_BYTES + 1];
        assert!(feed(&mut events, &huge).is_empty());
        assert!(events.pending.is_empty());
        assert_eq!(feed(&mut events, b"data: ok\n\n"), vec![2]);
    }
}
