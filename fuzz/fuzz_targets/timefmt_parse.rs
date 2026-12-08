#![no_main]

use libfuzzer_sys::fuzz_target;

// Duration strings come from flags and scenario files; parsing must not panic.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = lat::timefmt::parse(text);
    }
});
