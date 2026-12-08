#![no_main]

use libfuzzer_sys::fuzz_target;

// --fail-on values come from the command line; parsing must not panic.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = lat::threshold::parse(text);
    }
});
