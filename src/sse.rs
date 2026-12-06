/// Incremental parser for a Server-Sent Events stream.
///
/// The parser only cares about `data:` lines: every such line counts as one
/// event, and its byte length is reported so the caller can record the size.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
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
        while let Some(offset) = self.pending[consumed..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            let end = consumed + offset;
            let line = &self.pending[consumed..end];
            let line = strip_carriage_return(line);
            if let Some(payload) = line.strip_prefix(b"data:") {
                let payload = payload.strip_prefix(b" ").unwrap_or(payload);
                events.push(payload.len());
            }
            consumed = end + 1;
        }
        if consumed > 0 {
            self.pending.drain(..consumed);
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
}
