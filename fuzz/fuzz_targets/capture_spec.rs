#![no_main]

use libfuzzer_sys::fuzz_target;

// sade / capture specs come from scenario files, so hostile input must not panic.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = lat::capture::Capture::compile("probe", text);
    }
});
