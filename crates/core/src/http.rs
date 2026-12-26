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

#[derive(Debug)]
pub struct Page {
    pub status: u16,
    pub server: Option<String>,
    pub challenge: Option<Challenge>,
    pub body: String,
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
    let mut body = Vec::new();
    while let Ok(Some(c)) = resp.chunk().await {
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
    })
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
            status: 200,
            server: None,
            challenge: None,
            body: b.into(),
        };
        assert_eq!(
            page("<TITLE lang=x> É AXIS </TITLE>").title().as_deref(),
            Some("É AXIS")
        );
        assert_eq!(page("<title>").title(), None);
        assert_eq!(page("").title(), None);
    }
}
