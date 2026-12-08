#![no_main]

use libfuzzer_sys::fuzz_target;

// Server-sent event chunks are arbitrary network data; framing must not panic.
fuzz_target!(|data: &[u8]| {
    let mut events = lat::sse::Events::new();
    let mut found = Vec::new();
    let _ = events.push(data, &mut found);
});
