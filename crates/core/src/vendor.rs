//! The table in data/vendors.toml, and the MAC registry.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vendor {
    pub id: String,
    pub name: String,
    pub words: Vec<String>,
    #[serde(default)]
    pub broad: bool,
    pub check: Option<String>,
    pub check_body: Option<String>,
    #[serde(default)]
    pub mac: Vec<String>,
    #[serde(default)]
    pub streams: Vec<String>,
    #[serde(default)]
    pub mjpeg: Vec<String>,
    #[serde(default)]
    pub logins: Vec<(String, String)>,
}

pub fn table() -> Vec<Vendor> {
    #[derive(Deserialize)]
    struct File {
        vendor: Vec<Vendor>,
    }
    let file: File =
        toml::from_str(include_str!("../data/vendors.toml")).expect("checked by a test");
    file.vendor
}

/// The port and path of an entry in `mjpeg`: "/path", or ":81/path" for one port only.
pub fn mjpeg_place(entry: &str) -> (Option<u16>, &str) {
    let ported = entry.strip_prefix(':').and_then(|e| {
        let slash = e.find('/')?;
        Some((e[..slash].parse().ok()?, &e[slash..]))
    });
    ported.map_or((None, entry), |(port, path)| (Some(port), path))
}

/// `word` in `text`, not as part of a longer word. Both lower case.
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        edge(text[..i].chars().next_back()) && edge(text[i + word.len()..].chars().next())
    })
}

/// The one maker named by what the camera said. Two different makers: no answer.
pub fn by_words<'a>(table: &'a [Vendor], said: &[String]) -> Option<&'a Vendor> {
    let said: Vec<String> = said.iter().map(|s| s.to_lowercase()).collect();
    let mut hits = table
        .iter()
        .filter(|v| v.words.iter().any(|w| said.iter().any(|s| has_word(s, w))));
    hits.next().filter(|_| hits.next().is_none())
}

pub fn by_mac<'a>(table: &'a [Vendor], company: &str) -> Option<&'a Vendor> {
    let c = company.to_lowercase();
    table
        .iter()
        .find(|v| v.mac.iter().any(|m| c.contains(m.as_str())))
}

/// MAC prefixes of 24, 28 and 36 bits, from whichever list the system has.
#[derive(Default)]
pub struct MacRegistry(HashMap<String, String>);

/// Lists made from the IEEE registry, as distributions install them.
const LISTS: [&str; 4] = [
    "/usr/share/arp-scan/ieee-oui.txt",
    "/usr/share/hwdata/oui.txt",
    "/usr/share/ieee-data/oui.txt",
    "/var/lib/ieee-data/oui.txt",
];

impl MacRegistry {
    pub fn load(file: Option<PathBuf>) -> std::io::Result<Self> {
        if let Some(f) = file {
            return Ok(Self::parse(&String::from_utf8_lossy(&std::fs::read(f)?)));
        }
        let mut all = Self::default();
        for text in LISTS.iter().filter_map(|p| std::fs::read(p).ok()) {
            for (k, v) in Self::parse(&String::from_utf8_lossy(&text)).0 {
                all.0.entry(k).or_insert(v);
            }
        }
        Ok(all)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn parse(text: &str) -> Self {
        let line = |l: &str| {
            let (key, name) = l.trim().split_once(char::is_whitespace)?;
            let key: String = key.chars().filter(|c| !matches!(c, '-' | ':')).collect();
            let name = name
                .trim()
                .trim_start_matches("(hex)")
                .trim_start_matches("(base 16)")
                .trim();
            let ok = matches!(key.len(), 6 | 7 | 9)
                && key.bytes().all(|b| b.is_ascii_hexdigit())
                && !name.is_empty();
            ok.then(|| (key.to_ascii_uppercase(), name.to_owned()))
        };
        Self(text.lines().filter_map(line).collect())
    }

    pub fn company(&self, mac: &str) -> Option<&str> {
        let hex: String = mac
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect::<String>()
            .to_ascii_uppercase();
        [9, 7, 6]
            .iter()
            .find_map(|&n| self.0.get(hex.get(..n)?))
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_loads_and_never_has_more_than_two_logins() {
        let t = table();
        assert!(t.len() > 10);
        for v in &t {
            assert!(v.logins.len() <= 2, "{}", v.id);
            assert!(v.streams.iter().all(|s| s.starts_with('/')), "{}", v.id);
            assert!(
                v.mjpeg.iter().all(|m| mjpeg_place(m).1.starts_with('/')),
                "{}",
                v.id
            );
            assert!(v.words.iter().all(|w| *w == w.to_lowercase()), "{}", v.id);
        }
    }

    #[test]
    fn words_match_whole_and_unambiguous_only() {
        let t = table();
        let id = |s: &[&str]| {
            by_words(&t, &s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
                .map(|v| v.id.clone())
        };
        assert_eq!(id(&["AXIS_ACCC8E012345"]).as_deref(), Some("axis"));
        assert_eq!(id(&["praxis office", "activity log"]), None);
        assert_eq!(id(&["Dahua", "Hikvision"]), None);
        assert_eq!(id(&["MJPG-Streamer/0.2"]).as_deref(), Some("mjpgstreamer"));
        assert_eq!(id(&["ESP32 OV2640"]).as_deref(), Some("esp32cam"));
        assert_eq!(id(&["ESP32 thermostat"]), None);
    }

    #[test]
    fn mjpeg_places() {
        assert_eq!(mjpeg_place("/a?b=:1/"), (None, "/a?b=:1/"));
        assert_eq!(mjpeg_place(":81/stream"), (Some(81), "/stream"));
    }

    #[test]
    fn mac_words_do_not_catch_other_companies() {
        let t = table();
        let id = |c: &str| by_mac(&t, c).map(|v| v.id.clone());
        assert_eq!(
            id("Hangzhou Ezviz Software Co.,Ltd.").as_deref(),
            Some("ezviz")
        );
        assert_eq!(id("Bosch Security Systems, Inc.").as_deref(), Some("bosch"));
        for other in [
            "Robert Bosch SRL",
            "PELCOMBE GROUP LTD.",
            "Sony Interactive Entertainment Inc.",
        ] {
            assert_eq!(id(other), None, "{other}");
        }
    }

    #[test]
    fn longest_mac_prefix_wins() {
        let r = MacRegistry::parse(
            "# c\n28-6F-B9   (hex)\t\tNokia\n70B3D5\tIEEE\n70B3D5123\tSmall Cam Co\nzz junk\n",
        );
        assert_eq!(r.company("28:6f:b9:00:00:01"), Some("Nokia"));
        assert_eq!(r.company("70:b3:d5:12:34:56"), Some("Small Cam Co"));
        assert_eq!(r.company("70:b3:d5:99:34:56"), Some("IEEE"));
        assert_eq!(r.company(""), None);
    }
}
