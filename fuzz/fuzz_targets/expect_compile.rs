#![no_main]

use libfuzzer_sys::fuzz_target;

// A scenario regex is untrusted input; compiling it must fail, never panic.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let expect = lat::check::Expect {
            regex: Some(text.to_owned()),
            ..Default::default()
        };
        let _ = expect.compile();
    }
});
