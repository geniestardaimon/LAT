#![no_main]

use libfuzzer_sys::fuzz_target;

// sade / malformed OpenAPI documents must never panic, only return an error.
fuzz_target!(|data: &[u8]| {
    let options = lat::import::Options::default();
    let _ = lat::import::from_openapi(data, &options);
});
