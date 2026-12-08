#![no_main]

use libfuzzer_sys::fuzz_target;

// A shard histogram blob is untrusted input from a sibling process; decoding
// must fail cleanly, never panic.
fuzz_target!(|data: &[u8]| {
    let _ = lat::shard::decode(data);
});
