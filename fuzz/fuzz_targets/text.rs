#![no_main]
//! Page titles, makers' names, the ARP table and MAC lists.
use zmcd_core::fuzzing::{MacRegistry, Page, by_mac, by_words, parse_arp, table};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    thread_local!(static TABLE: Vec<zmcd_core::fuzzing::Vendor> = table());
    let text = String::from_utf8_lossy(data).into_owned();
    let _ = parse_arp(&text);
    let _ = MacRegistry::parse(&text).company(&text);
    let page = Page { status: 200, server: None, challenge: None, body: text.clone() };
    let title = page.title();
    assert!(title.as_ref().is_none_or(|t| t.chars().count() <= 120));
    TABLE.with(|t| {
        let _ = by_mac(t, &text);
        let _ = by_words(t, &[text, title.unwrap_or_default()]);
    });
});
