//! HTTP requests to cameras: small answers, no redirects, no certificate checks
//! (cameras sign their own).

use std::time::Duration;

use url::Url;

use crate::digest::Challenge;
use crate::model::Credentials;

const MAX_BODY: usize = 64 * 1024;

pub fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .danger_accept_invalid_certs(true)
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(6))
        .user_agent("zm-discover")
        .build()
}

#[derive(Debug, Default)]
pub struct Page {
    pub status: u16,
    pub server: Option<String>,
    pub challenge: Option<Challenge>,
    /// Empty for a stream.
    pub body: String,
    /// The answer is motion JPEG: pictures without end.
    pub mjpeg: bool,
}

impl Page {
    pub fn title(&self) -> Option<String> {
        let lower = self.body.to_ascii_lowercase();
        let start = lower.find("<title")?;
        let start = start + lower[start..].find('>')? + 1;
        let end = start + lower[start..].find("</title")?;
        let t: String = self
            .body
            .get(start..end)?
            .trim()
            .chars()
            .take(120)
            .collect();
        (!t.is_empty()).then_some(t)
    }
}

async fn request(http: &reqwest::Client, url: &Url, auth: Option<String>) -> Option<Page> {
    let mut req = http.get(url.clone());
    if let Some(a) = auth {
        req = req.header("Authorization", a);
    }
    let mut resp = req.send().await.ok()?;
    let h = resp.headers();
    let server = h
        .get("server")
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let challenge = Challenge::choose(
        h.get_all("www-authenticate")
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    let status = resp.status().as_u16();
    let mjpeg = h
        .get("content-type")
        .is_some_and(|v| is_mjpeg(&String::from_utf8_lossy(v.as_bytes())));
    let mut body = Vec::new();
    while !mjpeg && let Ok(Some(c)) = resp.chunk().await {
        body.extend_from_slice(&c[..c.len().min(MAX_BODY - body.len())]);
        if body.len() >= MAX_BODY {
            break;
        }
    }
    Some(Page {
        status,
        server,
        challenge,
        body: String::from_utf8_lossy(&body).into_owned(),
        mjpeg: mjpeg && status == 200,
    })
}

fn is_mjpeg(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    kind.eq_ignore_ascii_case("multipart/x-mixed-replace")
}

pub async fn get(http: &reqwest::Client, url: &Url) -> Option<Page> {
    request(http, url, None).await
}

/// Answer a challenge from `url`, once.
pub async fn get_as(
    http: &reqwest::Client,
    url: &Url,
    challenge: &Challenge,
    creds: &Credentials,
) -> Option<Page> {
    let uri = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    request(http, url, Some(challenge.answer(creds, "GET", &uri))).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn title_survives_case_attributes_and_absence() {
        let page = |b: &str| super::Page {
            body: b.into(),
            ..super::Page::default()
        };
        assert_eq!(
            page("<TITLE lang=x> É AXIS </TITLE>").title().as_deref(),
            Some("É AXIS")
        );
        assert_eq!(page("<title>").title(), None);
        assert_eq!(page("").title(), None);
    }

    #[test]
    fn knows_motion_jpeg() {
        assert!(super::is_mjpeg("Multipart/X-Mixed-Replace;boundary=x"));
        assert!(!super::is_mjpeg("image/jpeg"));
        assert!(!super::is_mjpeg(""));
    }
}
