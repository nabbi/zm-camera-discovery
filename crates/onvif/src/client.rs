use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use url::{Host, Url};

use crate::soap::{check, envelope, escape, find, security, text};
use crate::time::{iso, to_unix};
use crate::{Credentials, Error};

const TDS: &str = "http://www.onvif.org/ver10/device/wsdl";
const TRT: &str = "http://www.onvif.org/ver10/media/wsdl";
const TT: &str = "http://www.onvif.org/ver10/schema";
const MAX_BODY: usize = 1 << 20;
const MAX_PROFILES: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub token: String,
    pub name: Option<String>,
    pub encoding: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Device {
    pub info: Info,
    pub ptz: bool,
    pub profiles: Vec<Profile>,
}

pub struct Client {
    http: reqwest::Client,
}

impl Client {
    /// `http` must not follow redirects: they could take a login to another host.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    async fn call(&self, url: &Url, header: &str, body: &str, want: &str) -> Result<String, Error> {
        let io = |e: reqwest::Error| Error::Io(e.without_url().to_string());
        let mut resp = self
            .http
            .post(url.clone())
            .header("Content-Type", "application/soap+xml; charset=utf-8")
            .body(envelope(header, body))
            .send()
            .await
            .map_err(io)?;
        let status = resp.status().as_u16();
        let mut raw = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(io)? {
            raw.extend_from_slice(&chunk);
            if raw.len() > MAX_BODY {
                return Err(Error::Io("answer too large".into()));
            }
        }
        let xml = String::from_utf8_lossy(&raw).into_owned();
        check(status, &xml, want)?;
        Ok(xml)
    }

    /// Ask for the device's clock, which ONVIF allows without a login. Returns
    /// how far it is from ours, in seconds; an answer proves the host speaks ONVIF.
    pub async fn clock_offset(&self, url: &Url) -> Result<i64, Error> {
        let body = format!("<GetSystemDateAndTime xmlns=\"{TDS}\"/>");
        let xml = match self
            .call(url, "", &body, "GetSystemDateAndTimeResponse")
            .await
        {
            Ok(xml) => xml,
            // A SOAP refusal is still ONVIF; a bare HTTP 401 could be any web server.
            Err(Error::Fault(_)) => return Ok(0),
            Err(e) => return Err(e),
        };
        clock_offset(&xml)
    }

    /// Identity and streams. Stops at the first refused call, so a wrong login
    /// costs the camera exactly one failed attempt.
    pub async fn inspect(
        &self,
        url: &Url,
        creds: Option<&Credentials>,
        clock_offset: i64,
    ) -> Result<Device, Error> {
        let header = || match creds {
            None => String::new(),
            Some(c) => {
                let mut nonce = [0u8; 16];
                let _ = getrandom::fill(&mut nonce);
                security(c, &iso(now() + clock_offset), &nonce)
            }
        };
        let mut dev = Device::default();

        let body = format!("<GetDeviceInformation xmlns=\"{TDS}\"/>");
        let want = "GetDeviceInformationResponse";
        match self.call(url, &header(), &body, want).await {
            Ok(xml) => {
                let doc = check(200, &xml, want)?;
                let t = |n| text(doc.root(), n);
                dev.info = Info {
                    manufacturer: t("Manufacturer"),
                    model: t("Model"),
                    firmware: t("FirmwareVersion"),
                    serial: t("SerialNumber"),
                };
            }
            Err(Error::Fault(_)) => {}
            Err(e) => return Err(e),
        }

        let body =
            format!("<GetCapabilities xmlns=\"{TDS}\"><Category>All</Category></GetCapabilities>");
        let mut media = url.clone();
        match self
            .call(url, &header(), &body, "GetCapabilitiesResponse")
            .await
        {
            Ok(xml) => {
                let doc = check(200, &xml, "GetCapabilitiesResponse")?;
                let xaddr = |name| find(doc.root(), name).and_then(|n| text(n, "XAddr"));
                dev.ptz = xaddr("PTZ").is_some();
                if let Some(u) = xaddr("Media").and_then(|x| Url::parse(&x).ok()) {
                    // Only its port and path: the login stays with the host we were given.
                    media.set_path(u.path());
                    if u.scheme() == url.scheme() && same_host(&u, url) {
                        let _ = media.set_port(u.port());
                    }
                }
            }
            Err(Error::Fault(_)) => {}
            Err(e) => return Err(e),
        }

        let body = format!("<GetProfiles xmlns=\"{TRT}\"/>");
        let xml = match self
            .call(&media, &header(), &body, "GetProfilesResponse")
            .await
        {
            Ok(xml) => xml,
            Err(Error::Fault(_)) => return Ok(dev),
            Err(e) => return Err(e),
        };
        dev.profiles = parse_profiles(&xml)?;
        for p in &mut dev.profiles {
            let body = format!(
                "<GetStreamUri xmlns=\"{TRT}\"><StreamSetup><Stream xmlns=\"{TT}\">RTP-Unicast</Stream>\
                 <Transport xmlns=\"{TT}\"><Protocol>RTSP</Protocol></Transport></StreamSetup>\
                 <ProfileToken>{}</ProfileToken></GetStreamUri>",
                escape(&p.token)
            );
            match self
                .call(&media, &header(), &body, "GetStreamUriResponse")
                .await
            {
                Ok(xml) => {
                    p.uri = text(check(200, &xml, "GetStreamUriResponse")?.root(), "Uri");
                }
                Err(Error::Auth) => return Err(Error::Auth),
                Err(_) => {}
            }
        }
        Ok(dev)
    }
}

pub fn clock_offset(xml: &str) -> Result<i64, Error> {
    let doc = check(200, xml, "GetSystemDateAndTimeResponse")?;
    let Some(utc) = find(doc.root(), "UTCDateTime") else {
        return Ok(0);
    };
    let n = |name, range: std::ops::RangeInclusive<i64>| {
        text(utc, name)?
            .parse::<i64>()
            .ok()
            .filter(|v| range.contains(v))
    };
    let (Some(y), Some(m), Some(d), Some(h), Some(mi), Some(s)) = (
        n("Year", 1970..=2200),
        n("Month", 1..=12),
        n("Day", 1..=31),
        n("Hour", 0..=23),
        n("Minute", 0..=59),
        n("Second", 0..=60),
    ) else {
        return Ok(0);
    };
    Ok(to_unix(y, m, d, h, mi, s) - now())
}

pub fn parse_profiles(xml: &str) -> Result<Vec<Profile>, Error> {
    let doc = check(200, xml, "GetProfilesResponse")?;
    Ok(doc
        .descendants()
        .filter(|n| n.tag_name().name() == "Profiles")
        .filter_map(|n| {
            let enc = find(n, "VideoEncoderConfiguration")?;
            let num = |name| text(enc, name).and_then(|t| t.parse().ok());
            Some(Profile {
                token: n.attribute("token")?.to_owned(),
                name: n
                    .children()
                    .find(|c| c.tag_name().name() == "Name")
                    .and_then(|c| c.text())
                    .map(str::to_owned),
                encoding: text(enc, "Encoding"),
                width: num("Width"),
                height: num("Height"),
                fps: num("FrameRateLimit"),
                uri: None,
            })
        })
        .take(MAX_PROFILES)
        .collect())
}

fn same_host(a: &Url, b: &Url) -> bool {
    let ip = |u: &Url| match u.host() {
        Some(Host::Ipv4(v)) => Some(IpAddr::V4(v)),
        Some(Host::Ipv6(v)) => Some(IpAddr::V6(v)),
        _ => None,
    };
    ip(a).is_some() && ip(a) == ip(b)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn profiles_without_video_are_dropped() {
        let xml = r#"<E:Envelope xmlns:E="x" xmlns:t="t"><E:Body><t:GetProfilesResponse>
          <t:Profiles token="p1"><t:Name>Main</t:Name><t:VideoEncoderConfiguration><t:Name>enc</t:Name>
          <t:Encoding>H264</t:Encoding><t:Resolution><t:Width>1280</t:Width><t:Height>720</t:Height></t:Resolution>
          <t:RateControl><t:FrameRateLimit>15</t:FrameRateLimit></t:RateControl></t:VideoEncoderConfiguration></t:Profiles>
          <t:Profiles token="audio"/></t:GetProfilesResponse></E:Body></E:Envelope>"#;
        let p = super::parse_profiles(xml).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(
            (p[0].name.as_deref(), p[0].width, p[0].fps),
            (Some("Main"), Some(1280), Some(15))
        );
    }
}
