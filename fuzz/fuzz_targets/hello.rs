#![no_main]
//! Any datagram on the network can reach these parsers.
use zmcd_core::fuzzing::{description, parse_any};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let from = [10, 0, 0, 7].into();
    for h in parse_any(data, from) {
        for text in [h.model, h.serial, h.firmware, h.name].into_iter().flatten() {
            assert!(!text.is_empty() && text.chars().count() <= 120);
        }
        assert!(h.location.is_none_or(|u| u.host_str() == Some("10.0.0.7")));
    }
    let _ = description(&String::from_utf8_lossy(data));
});
