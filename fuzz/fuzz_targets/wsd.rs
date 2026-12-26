#![no_main]
//! Any datagram on the network can reach this parser.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let from = [10, 0, 0, 1].into();
    for m in zmcd_onvif::wsd::parse(&String::from_utf8_lossy(data), from) {
        assert_eq!(m.ip, Some(from));
        let _ = (m.is_onvif(), m.scope("name"), m.scope("hardware"));
        assert!(m.services.iter().all(|(_, path)| path.starts_with('/')));
    }
});
