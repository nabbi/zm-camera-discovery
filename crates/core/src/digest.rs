//! HTTP and RTSP authentication: Digest (MD5, SHA-256) and Basic.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use md5::{Digest as _, Md5};
use sha2::Sha256;

use crate::model::Credentials;

#[derive(Debug, Clone, PartialEq)]
pub enum Challenge {
    Digest {
        realm: String,
        nonce: String,
        opaque: Option<String>,
        qop: bool,
        sha256: bool,
    },
    Basic {
        realm: String,
    },
}

fn params(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some((k, v)) = rest.split_once('=') {
        let key = k
            .trim_matches(|c: char| c == ',' || c.is_whitespace())
            .to_ascii_lowercase();
        let v = v.trim_start();
        let (val, tail) = match v.strip_prefix('"') {
            Some(q) => q.split_once('"').unwrap_or((q, "")),
            None => v.split_once(',').unwrap_or((v, "")),
        };
        out.push((key, val.trim().to_owned()));
        rest = tail;
    }
    out
}

impl Challenge {
    /// The best challenge we can answer among the WWW-Authenticate headers.
    pub fn choose<'a>(headers: impl Iterator<Item = &'a str>) -> Option<Self> {
        headers.filter_map(Self::parse).min_by_key(|c| match c {
            Self::Digest { sha256: false, .. } => 0,
            Self::Digest { .. } => 1,
            Self::Basic { .. } => 2,
        })
    }

    fn parse(header: &str) -> Option<Self> {
        let (scheme, rest) = header.trim().split_once(' ')?;
        let p = params(rest);
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        if scheme.eq_ignore_ascii_case("basic") {
            return Some(Self::Basic {
                realm: get("realm").unwrap_or_default(),
            });
        }
        if !scheme.eq_ignore_ascii_case("digest") {
            return None;
        }
        let sha256 = match get("algorithm")
            .unwrap_or_default()
            .to_ascii_uppercase()
            .as_str()
        {
            "" | "MD5" => false,
            "SHA-256" => true,
            _ => return None,
        };
        let qop = get("qop");
        if qop
            .as_ref()
            .is_some_and(|q| !q.split(',').any(|q| q.trim() == "auth"))
        {
            return None;
        }
        Some(Self::Digest {
            realm: get("realm")?,
            nonce: get("nonce")?,
            opaque: get("opaque"),
            qop: qop.is_some(),
            sha256,
        })
    }

    pub fn realm(&self) -> &str {
        match self {
            Self::Digest { realm, .. } | Self::Basic { realm } => realm,
        }
    }

    pub fn answer(&self, creds: &Credentials, method: &str, uri: &str) -> String {
        let mut r = [0u8; 8];
        let _ = getrandom::fill(&mut r);
        self.answer_with(creds, method, uri, &hex(&r))
    }

    fn answer_with(&self, creds: &Credentials, method: &str, uri: &str, cnonce: &str) -> String {
        let (user, pass) = (&creds.username, &creds.password);
        let Self::Digest {
            realm,
            nonce,
            opaque,
            qop,
            sha256,
        } = self
        else {
            return format!("Basic {}", B64.encode(format!("{user}:{pass}")));
        };
        let h = |s: String| {
            if *sha256 {
                hex(&Sha256::digest(s))
            } else {
                hex(&Md5::digest(s))
            }
        };
        let ha1 = h(format!("{user}:{realm}:{pass}"));
        let ha2 = h(format!("{method}:{uri}"));
        let response = if *qop {
            h(format!("{ha1}:{nonce}:00000001:{cnonce}:auth:{ha2}"))
        } else {
            h(format!("{ha1}:{nonce}:{ha2}"))
        };
        let user = user.replace('\\', "\\\\").replace('"', "\\\"");
        let mut out = format!(
            "Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
             response=\"{response}\""
        );
        if *sha256 {
            out += ", algorithm=SHA-256";
        }
        if *qop {
            out += &format!(", qop=auth, nc=00000001, cnonce=\"{cnonce}\"");
        }
        if let Some(o) = opaque {
            out += &format!(", opaque=\"{o}\"");
        }
        out
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 7616, 3.9.1
    #[test]
    fn rfc7616_examples() {
        let tail = "realm=\"http-auth@example.org\", qop=\"auth, auth-int\", \
                    nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", opaque=\"FQhe\"";
        let creds = Credentials {
            username: "Mufasa".into(),
            password: "Circle of Life".into(),
        };
        let cnonce = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        let sha = format!("Digest algorithm=SHA-256, {tail}");
        let md5 = format!("Digest algorithm=MD5, {tail}");
        let both = Challenge::choose([sha.as_str(), md5.as_str(), "Basic realm=\"x\""].into_iter());
        let a = both
            .unwrap()
            .answer_with(&creds, "GET", "/dir/index.html", cnonce);
        assert!(
            a.contains("response=\"8ca523f5e9506fed4657c9700eebdbec\""),
            "{a}"
        );
        let a = Challenge::choose([sha.as_str()].into_iter()).unwrap();
        let a = a.answer_with(&creds, "GET", "/dir/index.html", cnonce);
        assert!(
            a.contains("753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"),
            "{a}"
        );
    }

    #[test]
    fn junk_is_not_a_challenge() {
        for h in [
            "",
            "Digest",
            "Digest realm=\"x\"",
            "Bearer x=y",
            "Digest realm=\"x",
        ] {
            assert_eq!(Challenge::choose([h].into_iter()), None, "{h}");
        }
    }
}
