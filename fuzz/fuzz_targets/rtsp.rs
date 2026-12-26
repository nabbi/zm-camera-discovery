#![no_main]
use zmcd_core::fuzzing::parse_rtsp;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Some(Some(a)) = parse_rtsp(data) {
        let _ = (a.video(), a.challenge(), a.header("server"));
        // What is complete stays complete, and the same, when more arrives.
        let more = [data, b"RTSP/1.0"].concat();
        assert_eq!(parse_rtsp(&more).flatten().map(|b| (b.status, b.body)), Some((a.status, a.body)));
    }
});
