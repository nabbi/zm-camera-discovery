#![no_main]
//! zm.conf, and monitor rows written as COLUMN=value lines with a blank line between rows.
use std::collections::HashMap;
use zmcd_core::fuzzing::{Row, build, names, parse_conf};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    parse_conf(&text, &mut HashMap::new());
    let rows: Vec<Row> = text
        .split("\n\n")
        .map(|r| r.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect())
        .collect();
    let names = names(&rows).into_iter().map(|n| (n, vec![[10, 0, 0, 1].into()])).collect();
    for k in build(&rows, &names).values() {
        assert!(!k.monitors.is_empty());
        let logins = [&k.stream_login, &k.onvif_login];
        // Debug output ends up in logs, so it must be this and nothing more.
        let safe = |c: &zmcd_core::Credentials| format!("{c:?}") == format!("Credentials({:?}, ***)", c.username);
        assert!(logins.into_iter().flatten().all(safe));
        assert!(k.streams.iter().all(|s| !s.1.to_lowercase().contains("password")));
    }
});
