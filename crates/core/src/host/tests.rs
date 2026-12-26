//! Runs `probe_host` against a scripted camera that counts the logins it gets.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use super::*;
use crate::model::Monitor;
use crate::onvif::{Onvif, Profile};
use crate::scan::Config;

const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
const HIK_MAC: &str = "28:57:be:00:00:01";
const SDP: &str = "v=0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n";

/// What the fake camera answers to a request that carries a login.
#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Check,
    Forbidden,
    HangUp,
}

struct Fake {
    port: u16,
    logins: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    fn logins(&self) -> usize {
        self.logins.lock().unwrap().len()
    }
}

/// `user`: the Basic login that works; None needs no login. The realm is what the camera says.
async fn fake(
    proto: &'static str,
    realm: &'static str,
    user: Option<&str>,
    mood: Mood,
    pages: &[(&'static str, &'static str)],
) -> Fake {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let ok = user.map(|u| format!("Basic {}", STANDARD.encode(u)));
    let listener = TcpListener::bind((IP, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let logins = Arc::new(Mutex::new(Vec::new()));
    let seen = logins.clone();
    let pages: HashMap<&str, &str> = pages.iter().copied().collect();
    tokio::spawn(async move {
        loop {
            let Ok((mut tcp, _)) = listener.accept().await else {
                return;
            };
            let (ok, seen, pages) = (ok.clone(), seen.clone(), pages.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                loop {
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        let mut b = [0u8; 2048];
                        match tcp.read(&mut b).await {
                            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                            _ => return,
                        }
                    };
                    let req = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let body = req.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    });
                    let whole = end + body.unwrap_or(0);
                    while buf.len() < whole {
                        let mut b = [0u8; 2048];
                        match tcp.read(&mut b).await {
                            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                            _ => return,
                        }
                    }
                    buf.drain(..whole);
                    let first: Vec<&str> = req.lines().next().unwrap().split(' ').collect();
                    if !first[2].starts_with(proto) {
                        return;
                    }
                    let auth = req.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_owned())
                    });
                    if let Some(a) = &auth {
                        seen.lock().unwrap().push(a.clone());
                        if mood == Mood::HangUp {
                            return;
                        }
                    }
                    let page = pages.get(first[1]);
                    let (status, body) = match (&ok, &auth) {
                        _ if first[0] == "OPTIONS" => (200, ""),
                        // Web servers only guard the pages they have.
                        _ if proto == "HTTP" && page.is_none() => (404, ""),
                        _ if proto == "HTTP" && first[1] == "/" => (200, *page.unwrap()),
                        (Some(_), Some(_)) if mood == Mood::Forbidden => (403, ""),
                        (Some(ok), a) if a.as_ref() != Some(ok) => (401, ""),
                        _ => (200, if proto == "RTSP" { SDP } else { page.unwrap() }),
                    };
                    let ask = if status == 401 {
                        format!("WWW-Authenticate: Basic realm=\"{realm}\"\r\n")
                    } else {
                        String::new()
                    };
                    let ask = if status == 200 && body.starts_with("--") {
                        "Content-Type: multipart/x-mixed-replace;boundary=x\r\n".into()
                    } else {
                        ask
                    };
                    let msg = format!(
                        "{proto}/1.1 {status} X\r\nCSeq: 1\r\n{ask}Server: {}\r\nContent-Length: {}\r\n\r\n{body}",
                        if proto == "RTSP" { realm } else { "web" },
                        body.len()
                    );
                    if tcp.write_all(msg.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Fake { port, logins }
}

fn temp(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("zmcd-test-{}-{n}-{name}", std::process::id()))
}

struct Lab {
    cfg: Config,
    known: Known,
    factory_off: Option<String>,
    hellos: Vec<Hello>,
}

impl Lab {
    fn new() -> Self {
        let mac_list = temp("macs");
        std::fs::write(
            &mac_list,
            "2857BE\tHangzhou Hikvision Digital Technology\n240AC4\tEspressif Inc.\n",
        )
        .unwrap();
        let cfg = Config {
            ledger: Some(temp("ledger")),
            mac_list: Some(mac_list),
            ..Config::default()
        };
        Self {
            cfg,
            known: Known::default(),
            factory_off: None,
            hellos: vec![],
        }
    }

    async fn probe(&self, ports: &[u16], mac: Option<&str>) -> Report {
        self.probe_with(ports, mac, None).await
    }

    async fn probe_with(
        &self,
        ports: &[u16],
        mac: Option<&str>,
        onvif: Option<Arc<dyn Onvif>>,
    ) -> Report {
        let s = match onvif {
            Some(o) => Scanner::with_onvif(self.cfg.clone(), o),
            None => Scanner::new(self.cfg.clone()),
        };
        let seed = Seed {
            ip: Some(IP),
            mac: mac.map(str::to_owned),
            announced: None,
            hellos: self.hellos.clone(),
            known: self.known.clone(),
            factory_off: self.factory_off.clone(),
            deep: false,
        };
        s.unwrap().probe_host(seed, ports).await.unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for f in [&self.cfg.ledger, &self.cfg.mac_list].into_iter().flatten() {
            let _ = std::fs::remove_file(f);
        }
    }
}

#[tokio::test]
async fn unknown_maker_gets_no_login() {
    let cam = fake(
        "RTSP",
        "media server",
        Some("admin:12345"),
        Mood::Check,
        &[],
    )
    .await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(r.confidence, Confidence::Likely);
    assert_eq!(r.login.state, LoginState::NotTried);
    assert_eq!(cam.logins(), 0);
    assert_eq!(r.streams.len(), 1);
    assert!(!r.streams[0].verified);
}

#[tokio::test]
async fn a_mac_address_alone_is_not_confirmation() {
    let cam = fake(
        "RTSP",
        "media server",
        Some("admin:12345"),
        Mood::Check,
        &[],
    )
    .await;
    let r = Lab::new().probe(&[cam.port], Some(HIK_MAC)).await;
    assert_eq!(r.vendor, None);
    assert_eq!(cam.logins(), 0);
    // It still picks the likely stream path.
    assert!(
        r.streams[0].url.ends_with("/Streaming/Channels/101"),
        "{:?}",
        r.streams
    );
}

#[tokio::test]
async fn two_makers_named_is_not_confirmation() {
    let cam = fake(
        "RTSP",
        "Dahua Hikvision",
        Some("admin:admin"),
        Mood::Check,
        &[],
    )
    .await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!((r.vendor, cam.logins()), (None, 0));
}

#[tokio::test]
async fn confirmed_maker_with_factory_login() {
    let cam = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(r.confidence, Confidence::Confirmed);
    assert_eq!(r.login.state, LoginState::Accepted);
    assert!(r.login.factory_default);
    assert_eq!(
        (r.login.failed_attempts, r.login.password.clone()),
        (0, None)
    );
    assert_eq!(r.streams.len(), 2);
    assert!(
        r.streams
            .iter()
            .all(|s| s.verified && s.codec.as_deref() == Some("H264"))
    );
    assert!(
        !serde_json::to_string(&r).unwrap().contains("12345"),
        "password leaked"
    );
    lab.cfg.show_passwords = true;
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(r.login.password.as_deref(), Some("12345"));
}

#[tokio::test]
async fn a_refused_login_is_sent_once_ever() {
    let cam = fake("RTSP", "Hikvision", Some("admin:changed"), Mood::Check, &[]).await;
    let lab = Lab::new();
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(
        (r.login.state, r.login.failed_attempts),
        (LoginState::Rejected, 1)
    );
    for _ in 0..3 {
        let r = lab.probe(&[cam.port], None).await;
        assert_eq!(r.login.state, LoginState::NotTried);
    }
    assert_eq!(cam.logins(), 1);
}

#[tokio::test]
async fn never_more_than_two_logins() {
    // Panasonic has two factory logins.
    let cam = fake("RTSP", "Panasonic", Some("admin:changed"), Mood::Check, &[]).await;
    let lab = Lab::new();
    for _ in 0..3 {
        lab.probe(&[cam.port], None).await;
    }
    assert_eq!(cam.logins(), 2);
}

#[tokio::test]
async fn second_factory_login_works() {
    let cam = fake(
        "RTSP",
        "Panasonic",
        Some("admin1:password"),
        Mood::Check,
        &[],
    )
    .await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(
        (r.login.state, r.login.failed_attempts),
        (LoginState::Accepted, 1)
    );
    assert_eq!(r.login.username.as_deref(), Some("admin1"));
}

#[tokio::test]
async fn lockout_signs_stop_at_once() {
    for mood in [Mood::Forbidden, Mood::HangUp] {
        let cam = fake("RTSP", "Panasonic", Some("x:y"), mood, &[]).await;
        let r = Lab::new().probe(&[cam.port], None).await;
        assert_eq!((r.login.state, cam.logins()), (LoginState::Rejected, 1));
        assert!(r.login.note.is_some());
    }
}

#[tokio::test]
async fn logins_can_be_ruled_out() {
    let cam = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let off: [fn(&mut Config); 3] = [
        |c| c.no_login = vec![IP],
        |c| c.factory_logins = false,
        |c| c.ledger = None,
    ];
    for change in off {
        let mut lab = Lab::new();
        change(&mut lab.cfg);
        let r = lab.probe(&[cam.port], None).await;
        assert_eq!(r.login.state, LoginState::NotTried);
        assert!(r.login.note.is_some());
    }
    let mut lab = Lab::new();
    lab.cfg.no_login = vec![IP];
    lab.cfg.login = Some(Credentials {
        username: "admin".into(),
        password: "12345".into(),
    });
    lab.probe(&[cam.port], None).await;
    assert_eq!(cam.logins(), 0);
}

#[tokio::test]
async fn a_supplied_login_replaces_factory_ones() {
    let cam = fake("RTSP", "Hikvision", Some("me:secret"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.cfg.login = Some(Credentials {
        username: "me".into(),
        password: "wrong".into(),
    });
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::Rejected, 1));
    lab.cfg.login = Some(Credentials {
        username: "me".into(),
        password: "secret".into(),
    });
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(r.login.state, LoginState::Accepted);
    assert!(!r.login.factory_default);
}

#[tokio::test]
async fn open_camera_needs_no_login() {
    let cam = fake("RTSP", "Hikvision", None, Mood::Check, &[]).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::NotNeeded, 0));
    assert!(r.streams[0].verified);
}

#[tokio::test]
async fn maker_confirmed_by_its_web_api() {
    // A rebranded Hikvision: nothing names the maker, but /ISAPI is there.
    let web = fake(
        "HTTP",
        "IP Camera(C1234)",
        Some("admin:12345"),
        Mood::Check,
        &[
            ("/", "<title>Login</title>"),
            ("/ISAPI/System/deviceInfo", "<DeviceInfo/>"),
        ],
    )
    .await;
    let rtsp = fake(
        "RTSP",
        "IP Camera(C1234)",
        Some("admin:12345"),
        Mood::Check,
        &[],
    )
    .await;
    let r = Lab::new().probe(&[rtsp.port, web.port], None).await;
    assert_eq!(r.vendor.as_deref(), Some("hikvision"));
    assert_eq!(r.login.state, LoginState::Accepted);
    assert_eq!(web.logins(), 0);
}

#[tokio::test]
async fn web_login_when_there_is_no_rtsp() {
    let web = fake(
        "HTTP",
        "Hikvision",
        Some("admin:changed"),
        Mood::Check,
        &[
            ("/", "<title>Hikvision</title>"),
            ("/ISAPI/System/deviceInfo", "<DeviceInfo/>"),
        ],
    )
    .await;
    let r = Lab::new().probe(&[web.port], None).await;
    assert_eq!(r.confidence, Confidence::Likely);
    assert_eq!((r.login.state, web.logins()), (LoginState::Rejected, 1));
}

#[tokio::test]
async fn an_ordinary_web_server_is_not_a_camera() {
    let web = fake(
        "HTTP",
        "Router",
        Some("admin:admin"),
        Mood::Check,
        &[("/", "<title>Router</title>")],
    )
    .await;
    let r = Lab::new().probe(&[web.port], None).await;
    assert_eq!((r.confidence, web.logins()), (Confidence::None, 0));
}

#[tokio::test]
async fn a_silent_port_does_not_hang_the_probe() {
    let l = TcpListener::bind((IP, 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let lab = Lab::new();
    let r = tokio::time::timeout(Duration::from_secs(20), lab.probe(&[port], None)).await;
    assert_eq!(r.unwrap().confidence, Confidence::None);
}

/// A stand-in ONVIF client: the rest of the crate must not care which one it has.
struct OtherOnvif {
    accepts: Option<&'static str>,
    uri: String,
    logins: AtomicU32,
}

#[async_trait]
impl Onvif for OtherOnvif {
    async fn discover(
        &self,
        _: Ipv4Addr,
        _: bool,
        _: &[Ipv4Addr],
        _: Duration,
    ) -> Result<Vec<Announcement>, OnvifError> {
        Ok(vec![])
    }
    async fn is_device(&self, _: &Url) -> bool {
        true
    }
    async fn inspect(&self, _: &Url, login: Option<&Credentials>) -> Result<Details, OnvifError> {
        self.logins
            .fetch_add(u32::from(login.is_some()), Ordering::Relaxed);
        if self.accepts.is_some() && login.map(|c| c.password.as_str()) != self.accepts {
            return Err(OnvifError::Auth);
        }
        let p = Profile {
            uri: Some(self.uri.clone()),
            width: Some(640),
            ..Profile::default()
        };
        Ok(Details {
            model: Some("X1".into()),
            profiles: vec![p],
            ..Details::default()
        })
    }
}

#[tokio::test]
async fn onvif_client_is_replaceable_and_its_hosts_are_not_trusted() {
    let web = fake("HTTP", "x", None, Mood::Check, &[("/", "")]).await;
    let rtsp = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    // The camera points at another machine and slips in a login.
    let uri = format!("rtsp://u:p@203.0.113.9:{}/main?x=1", rtsp.port);
    let other = Arc::new(OtherOnvif {
        accepts: Some("12345"),
        uri,
        logins: AtomicU32::new(0),
    });
    let r = Lab::new()
        .probe_with(&[web.port, rtsp.port], None, Some(other))
        .await;
    assert_eq!(r.model.as_deref(), Some("X1"));
    assert_eq!(
        r.streams[0].url,
        format!("rtsp://127.0.0.1:{}/main?x=1", rtsp.port)
    );
    assert!(r.streams[0].verified);
}

#[tokio::test]
async fn a_separate_onvif_account_counts_towards_the_limit() {
    let web = fake("HTTP", "x", None, Mood::Check, &[("/", "")]).await;
    let rtsp = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let other = Arc::new(OtherOnvif {
        accepts: Some("own"),
        uri: String::new(),
        logins: AtomicU32::new(0),
    });
    let lab = Lab::new();
    for _ in 0..3 {
        let r = lab
            .probe_with(&[web.port, rtsp.port], None, Some(other.clone()))
            .await;
        assert_eq!(r.login.state, LoginState::Accepted);
    }
    assert_eq!(other.logins.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_routers_brand_does_not_make_it_a_camera() {
    let web = fake(
        "HTTP",
        "x",
        None,
        Mood::Check,
        &[("/", "<title>TP-Link Archer</title>")],
    )
    .await;
    let r = Lab::new().probe(&[web.port], None).await;
    assert_eq!(r.confidence, Confidence::None);
    // With a camera protocol it counts.
    let cam = fake("RTSP", "TP-Link IP-Camera", None, Mood::Check, &[]).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(
        (r.confidence, r.vendor.as_deref()),
        (Confidence::Confirmed, Some("tplink"))
    );
}

fn known(user: &str, password: &str) -> Known {
    Known {
        monitors: vec![Monitor {
            id: 7,
            name: "Front".into(),
        }],
        stream_login: Some(Credentials {
            username: user.into(),
            password: password.into(),
        }),
        ..Known::default()
    }
}

#[tokio::test]
async fn a_stored_login_beats_supplied_and_factory_ones() {
    let cam = fake("RTSP", "Hikvision", Some("zm:stored"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.known = known("zm", "stored");
    lab.cfg.show_passwords = true;
    lab.cfg.login = Some(Credentials {
        username: "me".into(),
        password: "other".into(),
    });
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(r.login.state, LoginState::Accepted);
    assert_eq!(r.login.source, Some(LoginSource::Zoneminder));
    assert!(!r.login.factory_default);
    assert_eq!(r.monitors[0].name, "Front");
    assert_eq!(r.login.failed_attempts, 0);
    assert!(!serde_json::to_string(&r).unwrap().contains("stored\""));
}

#[tokio::test]
async fn a_wrong_stored_login_is_not_followed_by_a_factory_one() {
    let cam = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.known = known("admin", "stale");
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::Rejected, 1));
    assert!(r.login.note.unwrap().contains("ZoneMinder"));
    // Nothing of it is written down.
    let record = std::fs::read_to_string(lab.cfg.ledger.as_ref().unwrap()).unwrap();
    assert!(!record.contains("stale"));
}

#[tokio::test]
async fn cameras_in_use_get_no_factory_login() {
    let cam = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.known = Known {
        stream_login: None,
        ..known("", "")
    };
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::NotTried, 0));
    // The same when ZoneMinder is there but can't tell us.
    let mut lab = Lab::new();
    lab.factory_off = Some("unreadable".into());
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(
        (r.login.note.as_deref(), cam.logins()),
        (Some("unreadable"), 0)
    );
}

#[tokio::test]
async fn stored_port_and_path_reach_a_camera_we_would_miss() {
    let cam = fake("RTSP", "media server", Some("zm:pw1"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.known = Known {
        streams: vec![(cam.port, "/odd/path".into())],
        ..known("zm", "pw1")
    };
    let r = lab.probe(&[], None).await;
    assert_eq!(
        (r.confidence, r.login.state),
        (Confidence::Confirmed, LoginState::Accepted)
    );
    assert!(r.streams[0].url.ends_with("/odd/path") && r.streams[0].verified);
}

#[tokio::test]
async fn onvif_gets_its_own_stored_login() {
    let web = fake("HTTP", "x", None, Mood::Check, &[("/", "")]).await;
    let rtsp = fake("RTSP", "Hikvision", Some("zm:stream"), Mood::Check, &[]).await;
    let other = Arc::new(OtherOnvif {
        accepts: Some("onvif"),
        uri: format!("rtsp://x:{}/main", rtsp.port),
        logins: AtomicU32::new(0),
    });
    let mut lab = Lab::new();
    lab.known = known("zm", "stream");
    lab.known.onvif_login = Some(Credentials {
        username: "events".into(),
        password: "onvif".into(),
    });
    let r = lab
        .probe_with(&[web.port, rtsp.port], None, Some(other))
        .await;
    assert_eq!(
        (r.login.state, r.login.failed_attempts),
        (LoginState::Accepted, 0)
    );
    assert_eq!(
        (r.model.as_deref(), r.streams[0].verified),
        (Some("X1"), true)
    );
}

const ESP_MAC: &str = "24:0a:c4:00:00:01";
const FRAMES: &str = "--x\r\nContent-Type: image/jpeg\r\n\r\n";

#[tokio::test]
async fn a_bare_motion_jpeg_server_is_a_camera() {
    let cam = fake("HTTP", "x", None, Mood::Check, &[("/", FRAMES)]).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(r.confidence, Confidence::Confirmed);
    assert_eq!(r.login.state, LoginState::NotNeeded);
    assert_eq!(r.streams.len(), 1);
    assert_eq!(r.streams[0].url, format!("http://127.0.0.1:{}/", cam.port));
    assert!(r.streams[0].verified && r.protocols.contains("mjpeg"));
}

#[tokio::test]
async fn motion_jpeg_at_the_programs_own_address() {
    let pages = [
        ("/", "<title>MJPG-Streamer Demo Pages</title>"),
        ("/?action=stream", FRAMES),
    ];
    let cam = fake("HTTP", "x", None, Mood::Check, &pages).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(r.vendor.as_deref(), Some("mjpgstreamer"));
    assert_eq!(r.confidence, Confidence::Confirmed);
    assert!(r.streams[0].url.ends_with("/?action=stream"));
}

#[tokio::test]
async fn motion_jpeg_behind_a_login() {
    let pages = [("/", "<title>Foscam</title>"), ("/videostream.cgi", FRAMES)];
    let cam = fake("HTTP", "x", Some("admin:"), Mood::Check, &pages).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!(r.login.state, LoginState::Accepted);
    assert_eq!(r.streams.len(), 1, "{:?}", r.streams);
    assert!(r.streams[0].verified && r.streams[0].url.ends_with("/videostream.cgi"));

    let cam = fake("HTTP", "x", Some("admin:changed"), Mood::Check, &pages).await;
    let r = Lab::new().probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::Rejected, 1));
    assert!(r.streams.iter().all(|s| !s.verified));
}

#[tokio::test]
async fn an_esp32_is_a_camera_only_if_it_has_the_camera_api() {
    let pages = [("/", "x"), ("/status", "{\"xclk\":20,\"framesize\":8}")];
    let cam = fake("HTTP", "x", None, Mood::Check, &pages).await;
    let r = Lab::new().probe(&[cam.port], Some(ESP_MAC)).await;
    assert_eq!(
        (r.confidence, r.vendor.as_deref()),
        (Confidence::Likely, Some("esp32cam"))
    );
    let bulb = fake(
        "HTTP",
        "x",
        Some("a:b"),
        Mood::Check,
        &[("/", "x"), ("/status", "{}")],
    )
    .await;
    let r = Lab::new().probe(&[bulb.port], Some(ESP_MAC)).await;
    assert_eq!((r.confidence, bulb.logins()), (Confidence::None, 0));
}

fn hello(vendor: &'static str, protocol: &'static str) -> Hello {
    Hello {
        protocol,
        camera: true,
        vendor: Some(vendor),
        model: Some("M1".into()),
        ..Hello::default()
    }
}

#[tokio::test]
async fn a_makers_own_discovery_is_enough() {
    let mut lab = Lab::new();
    lab.hellos = vec![hello("dahua", "dhip"), hello("dahua", "dahua")];
    let cam = fake("RTSP", "x", None, Mood::Check, &[]).await;
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(
        (r.confidence, r.vendor.as_deref(), r.model.as_deref()),
        (Confidence::Confirmed, Some("dahua"), Some("M1"))
    );
    // The name on the label wins.
    let cam = fake("RTSP", "Amcrest", None, Mood::Check, &[]).await;
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!(r.vendor.as_deref(), Some("amcrest"));
    // Two makers' protocols: no telling whose it is.
    let cam = fake("RTSP", "x", Some("admin:admin"), Mood::Check, &[]).await;
    lab.hellos.push(hello("hikvision", "sadp"));
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!((r.vendor, cam.logins()), (None, 0));
}

#[tokio::test]
async fn a_camera_that_is_not_set_up_gets_no_login() {
    let cam = fake("RTSP", "Hikvision", Some("admin:12345"), Mood::Check, &[]).await;
    let mut lab = Lab::new();
    lab.hellos = vec![hello("hikvision", "sadp")];
    lab.hellos[0].activated = Some(false);
    let r = lab.probe(&[cam.port], None).await;
    assert_eq!((r.login.state, cam.logins()), (LoginState::NotTried, 0));
    assert_eq!(r.activated, Some(false));
    assert!(r.login.note.unwrap().contains("not been set up"));
}

#[tokio::test]
async fn a_upnp_description_names_the_maker() {
    let xml = "<root><device><manufacturer>Vivotek</manufacturer><modelName>IP8</modelName></device></root>";
    let web = fake(
        "HTTP",
        "x",
        None,
        Mood::Check,
        &[("/", "x"), ("/d.xml", xml)],
    )
    .await;
    let mut lab = Lab::new();
    lab.hellos = vec![Hello {
        protocol: "ssdp",
        location: url("http", IP, web.port, "/d.xml"),
        ..Hello::default()
    }];
    let r = lab.probe(&[web.port], None).await;
    assert_eq!(
        (r.confidence, r.vendor.as_deref(), r.model.as_deref()),
        (Confidence::Likely, Some("vivotek"), Some("IP8"))
    );
    assert!(!r.protocols.contains("ssdp"));
}
