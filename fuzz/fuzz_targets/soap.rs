#![no_main]
use zmcd_onvif::fuzzing::{check, clock_offset, parse_profiles};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let xml = String::from_utf8_lossy(data);
    let _ = check(400, &xml, "GetProfilesResponse");
    let _ = clock_offset(&xml);
    if let Ok(p) = parse_profiles(&xml) {
        assert!(p.len() <= 16);
    }
});
