#![no_main]
use zmcd_core::{Credentials, fuzzing::Challenge};
libfuzzer_sys::fuzz_target!(|data: &str| {
    // Header values can't contain line breaks: both of our parsers split on them.
    if data.contains(['\r', '\n']) {
        return;
    }
    let creds = Credentials { username: "ad\"min".into(), password: "se:cret".into() };
    if let Some(c) = Challenge::choose(data.split('\0')) {
        let a = c.answer(&creds, "GET", "/x");
        assert!(!a.contains(['\r', '\n']));
        // The realm is echoed, so only a password the input didn't contain is a leak.
        assert!(data.contains("se:cret") || !a.contains("se:cret"));
        let _ = c.realm();
    }
});
