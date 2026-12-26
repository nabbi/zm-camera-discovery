//! One host: is it a camera, whose, and what does it stream?

use std::net::Ipv4Addr;

use futures::future::join_all;
use url::Url;

use crate::hello::{self, Hello};
use crate::known::Known;
use crate::ledger::MAX_FAILED;
use crate::model::{Confidence, Credentials, Login, LoginSource, LoginState, Report, Stream};
use crate::onvif::{Announcement, Details, OnvifError};
use crate::rtsp::Attempt;
use crate::scan::Scanner;
use crate::vendor::{self, Vendor};
use crate::{baichuan, http, net, rtsp};

const RTSP_PORTS: [u16; 5] = [554, 5554, 7070, 8554, 10554];
const HTTPS_PORTS: [u16; 2] = [443, 8443];
/// Foscam serves RTSP and web pages on the same one.
const BOTH: u16 = 88;
const HTTP_PORTS: [u16; 10] = [80, 81, BOTH, 888, 2020, 5000, 8000, 8080, 8081, 8899];
const BAICHUAN_PORT: u16 = 9000;
/// Tried without a login on RTSP servers of unknown make.
const COMMON_PATHS: [&str; 6] = [
    "/",
    "/live",
    "/stream1",
    "/live.sdp",
    "/h264",
    "/ch0_0.h264",
];
const MAX_STREAMS: usize = 8;
/// Protocols that lead to video. The others only find a camera.
const USABLE: [&str; 4] = ["onvif", "rtsp", "mjpeg", "baichuan"];
const NO_SUCH_PAGE: &str = "/zm-discover-no-such-page";

pub fn default_ports() -> Vec<u16> {
    [&HTTP_PORTS[..], &HTTPS_PORTS, &RTSP_PORTS, &[BAICHUAN_PORT]].concat()
}

#[derive(Debug, Clone, Default)]
pub struct Seed {
    pub ip: Option<Ipv4Addr>,
    pub mac: Option<String>,
    pub announced: Option<Announcement>,
    pub hellos: Vec<Hello>,
    pub known: Known,
    /// Why factory logins are off, if they are.
    pub factory_off: Option<String>,
    /// Look for unusual ports even if nothing suggests a camera.
    pub deep: bool,
}

/// A place on this camera where a login can be tried.
enum Door {
    Rtsp(u16, String),
    Http(Url),
    Onvif(Url),
}

enum Outcome {
    Accepted,
    Refused,
    /// Refused in a way that may mean the account is locked, or no answer. Stop.
    Stop(&'static str),
    NotSent,
}

struct Candidate {
    /// For RTSP and web pages.
    creds: Credentials,
    onvif: Credentials,
    source: LoginSource,
}

impl Candidate {
    fn new(creds: Credentials, source: LoginSource) -> Self {
        Self {
            onvif: creds.clone(),
            creds,
            source,
        }
    }

    fn factory(&self) -> bool {
        self.source == LoginSource::Factory
    }

    fn at(&self, door: &Door) -> &Credentials {
        match door {
            Door::Onvif(_) => &self.onvif,
            Door::Rtsp(..) | Door::Http(_) => &self.creds,
        }
    }

    /// Factory passwords are public, so the record may name them.
    fn id(&self, place: &str) -> String {
        format!("{place} {}:{}", self.creds.username, self.creds.password)
    }
}

/// Note what a camera said about itself. What is there already stays.
fn introduce(r: &mut Report, h: &Hello) {
    if !h.camera {
        return;
    }
    r.protocols.insert(h.protocol);
    r.evidence
        .push(format!("answered {} discovery", h.protocol.to_uppercase()));
    for (to, from) in [
        (&mut r.model, &h.model),
        (&mut r.serial, &h.serial),
        (&mut r.firmware, &h.firmware),
        (&mut r.name, &h.name),
        (&mut r.mac, &h.mac),
    ] {
        if to.is_none() {
            to.clone_from(from);
        }
    }
    if h.activated.is_some() && r.activated != Some(false) {
        r.activated = h.activated;
    }
}

fn url(scheme: &str, ip: Ipv4Addr, port: u16, path: &str) -> Option<Url> {
    Url::parse(&format!("{scheme}://{ip}:{port}{path}")).ok()
}

fn web(ip: Ipv4Addr, port: u16, path: &str) -> Option<Url> {
    url(
        if HTTPS_PORTS.contains(&port) {
            "https"
        } else {
            "http"
        },
        ip,
        port,
        path,
    )
}

fn path_of(u: &Url) -> String {
    match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_owned(),
    }
}

impl Scanner {
    pub(crate) async fn probe_host(&self, seed: Seed, ports: &[u16]) -> Option<Report> {
        let r = self.probe_ports(&seed, ports).await?;
        // It may be a camera, but on ports we don't try.
        if !r.protocols.iter().any(|p| USABLE.contains(p))
            && r.activated != Some(false)
            && r.login.source.is_none()
            && (seed.deep || r.confidence > Confidence::None)
        {
            let mut more = net::all_open_ports(seed.ip?, &self.sweeps).await;
            more.retain(|p| !ports.contains(p) && !r.open_ports.contains(p));
            if !more.is_empty() {
                let mut again = self.probe_ports(&seed, &[ports, &more].concat()).await?;
                // Another web server among the new ports can hide the camera's own.
                if again.confidence < r.confidence {
                    again = r;
                }
                let list: Vec<String> = more.iter().map(ToString::to_string).collect();
                let note = format!("also has open ports {}", list.join(", "));
                again.evidence.insert(0, note);
                return Some(again);
            }
        }
        Some(r)
    }

    /// A camera whose address belongs to a network this machine isn't on. It could only be
    /// asked through the router, where that address may be someone else's.
    pub(crate) fn stray(&self, seed: Seed) -> Option<Report> {
        if seed.announced.is_none() && !seed.hellos.iter().any(|h| h.camera) {
            return None;
        }
        let mut r = Report {
            ip: seed.ip,
            confidence: Confidence::Confirmed,
            wrong_subnet: true,
            monitors: seed.known.monitors,
            ..Report::default()
        };
        if let Some(a) = seed.announced {
            r.protocols.insert("onvif");
            r.evidence.push("answered ONVIF discovery".into());
            (r.name, r.model) = (a.name, a.hardware);
        }
        for h in &seed.hellos {
            introduce(&mut r, h);
        }
        r.mac_vendor = self.mac_vendor(&r);
        if let Some(v) = self.speaks(&seed.hellos) {
            (r.vendor, r.manufacturer) = (Some(v.id.clone()), Some(v.name.clone()));
        }
        r.evidence
            .push("its address is not on this machine's network, so it wasn't looked at".into());
        Some(r)
    }

    fn mac_vendor(&self, r: &Report) -> Option<String> {
        self.macs.company(r.mac.as_deref()?).map(str::to_owned)
    }

    /// The one maker whose protocols were answered.
    fn speaks(&self, hellos: &[Hello]) -> Option<&Vendor> {
        let mut ids = hellos.iter().filter_map(|h| h.vendor);
        let id = ids.next()?;
        ids.all(|other| other == id)
            .then(|| self.vendors.iter().find(|v| v.id == id))?
    }

    async fn probe_ports(&self, seed: &Seed, ports: &[u16]) -> Option<Report> {
        let ip = seed.ip?;
        let mut r = Report {
            ip: Some(ip),
            mac: seed.mac.clone(),
            monitors: seed.known.monitors.clone(),
            ..Report::default()
        };
        let mut ports = ports.to_vec();
        for h in &seed.hellos {
            introduce(&mut r, h);
            ports.extend(&h.ports);
        }
        r.mac_vendor = self.mac_vendor(&r);
        let mac_hint = r
            .mac_vendor
            .as_deref()
            .and_then(|c| vendor::by_mac(&self.vendors, c));

        let mut services: Vec<(u16, String)> = Vec::new();
        // Text the camera sent that its owner can't easily change.
        let mut said: Vec<String> = Vec::new();
        if let Some(a) = &seed.announced {
            r.protocols.insert("onvif");
            r.evidence.push("answered ONVIF discovery".into());
            r.name = a.name.clone().or(r.name.take());
            r.model = a.hardware.clone().or(r.model.take());
            said.extend(a.hardware.clone());
            services.clone_from(&a.services);
            ports.extend(a.services.iter().map(|s| s.0));
        }
        ports.extend(&seed.known.ports);
        ports.extend(seed.known.streams.iter().map(|s| s.0));
        ports.sort_unstable();
        ports.dedup();
        r.open_ports = net::open_ports(ip, &ports, &self.slots).await;
        let open = r.open_ports.clone();

        for u in seed.hellos.iter().filter_map(|h| h.location.as_ref()) {
            if let Some(page) = http::get(&self.http, u).await
                && let Some([maker, model, serial]) = hello::description(&page.body)
            {
                said.extend(maker);
                r.model = r.model.take().or(model);
                r.serial = r.serial.take().or(serial);
            }
        }

        // RTSP
        let asked = join_all(
            open.iter()
                .filter(|p| {
                    let web = HTTPS_PORTS.contains(p) || HTTP_PORTS.contains(p);
                    **p == BOTH || !web && **p != BAICHUAN_PORT
                })
                .map(|&p| async move { Some((p, rtsp::options(ip, p).await?)) }),
        )
        .await;
        let mut rtsp_ports = Vec::new();
        for (p, a) in asked.into_iter().flatten() {
            r.evidence.push(format!("RTSP on port {p}"));
            r.protocols.insert("rtsp");
            said.extend(a.header("server").map(str::to_owned));
            said.extend(a.challenge().map(|c| c.realm().to_owned()));
            rtsp_ports.push(p);
        }

        // Baichuan
        if open.contains(&BAICHUAN_PORT) && baichuan::answers(ip, BAICHUAN_PORT).await {
            r.protocols.insert("baichuan");
            r.evidence
                .push(format!("Reolink Baichuan on port {BAICHUAN_PORT}"));
            said.push("reolink".into());
        }

        // Web pages
        let web_ports: Vec<u16> = open
            .iter()
            .copied()
            .filter(|p| *p != BAICHUAN_PORT && (*p == BOTH || !rtsp_ports.contains(p)))
            .collect();
        let pages =
            join_all(web_ports.iter().map(|&p| async move {
                Some((p, http::get(&self.http, &web(ip, p, "/")?).await?))
            }))
            .await;
        let mut http_ports = Vec::new();
        let mut mjpeg = Vec::new();
        for (p, page) in pages.into_iter().flatten() {
            http_ports.push(p);
            if page.mjpeg {
                r.protocols.insert("mjpeg");
                r.evidence.push(format!("motion JPEG on port {p}"));
                mjpeg.extend(mjpeg_stream(ip, p, "/", true));
            }
            said.extend(page.title());
            said.extend(page.server.clone());
            said.extend(page.challenge.as_ref().map(|c| c.realm().to_owned()));
        }

        // ONVIF
        for &p in &http_ports {
            if !services.iter().any(|s| s.0 == p) {
                services.push((p, "/onvif/device_service".into()));
            }
        }
        let mut service = None;
        for (p, path) in services.iter().filter(|s| open.contains(&s.0)) {
            if let Some(u) = web(ip, *p, path)
                && self.onvif.is_device(&u).await
            {
                r.protocols.insert("onvif");
                r.evidence.push(format!("ONVIF service on port {p}"));
                r.onvif_url = Some(u.to_string());
                service = Some(u);
                break;
            }
        }
        let mut details = None;
        let mut onvif_locked = false;
        if let Some(u) = &service {
            match self.onvif.inspect(u, None).await {
                Ok(d) => details = Some(d),
                Err(OnvifError::Auth) => onvif_locked = true,
                Err(OnvifError::Other(e)) => r.evidence.push(format!("ONVIF: {e}")),
            }
        }
        said.extend(details.as_ref().and_then(|d| d.manufacturer.clone()));

        // Whose is it? Vendor pages are only asked of hosts that already look like cameras.
        let spoke = !r.protocols.is_empty() || vendor::by_words(&self.vendors, &said).is_some();
        // A MAC address shared with light bulbs is a reason to ask for one page, not for all.
        let only = mac_hint.filter(|m| m.broad && !spoke);
        let mut by_check = (None, None);
        if (spoke || mac_hint.is_some())
            && let Some(&p) = http_ports.first()
        {
            by_check = self.check_vendor_pages(ip, p, only, &mut said).await;
        }
        let has_api = by_check.0.is_some();
        let by_hello = self
            .speaks(&seed.hellos)
            .map(|v| (v, "it speaks this maker's discovery protocol"));
        let maker = match vendor::by_words(&self.vendors, &said) {
            Some(v) => Some((v, "it named its maker")),
            None => by_check
                .0
                .map(|v| (v, "it has this maker's web API"))
                .or(by_hello),
        };
        if let Some((v, why)) = maker {
            r.vendor = Some(v.id.clone());
            r.manufacturer = Some(v.name.clone());
            r.evidence.push(format!("{}: {why}", v.name));
        } else if mac_hint.is_some()
            && let Some(company) = &r.mac_vendor
        {
            r.evidence.push(format!("MAC address belongs to {company}"));
        }
        let maker = maker.map(|m| m.0);
        let http_door = by_check
            .1
            .filter(|(id, _)| maker.is_some_and(|m| m.id == *id));

        r.confidence = match () {
            () if seed.hellos.iter().any(|h| h.camera)
                || ["onvif", "baichuan", "mjpeg"]
                    .iter()
                    .any(|p| r.protocols.contains(p)) =>
            {
                Confidence::Confirmed
            }
            () if r.protocols.contains("rtsp") && maker.is_some() => Confidence::Confirmed,
            () if r.protocols.contains("rtsp") || maker.is_some_and(|m| !m.broad || has_api) => {
                Confidence::Likely
            }
            () if !r.monitors.is_empty() => Confidence::Likely,
            () if mac_hint.is_some_and(|m| !m.broad) => Confidence::Possible,
            () => Confidence::None,
        };
        if r.confidence < Confidence::Likely {
            return Some(r);
        }
        if let Some(d) = details {
            apply_details(&mut r, d, ip);
            r.login.state = LoginState::NotNeeded;
        }

        let hint = maker.or(mac_hint);
        let locked = self
            .find_streams(
                &mut r,
                ip,
                rtsp_ports.first().copied(),
                hint,
                &seed.known.streams,
            )
            .await;
        let mut mjpeg_door = None;
        if r.streams.is_empty() && rtsp_ports.is_empty() {
            r.streams = mjpeg;
            if r.streams.is_empty()
                && let Some(v) = hint
            {
                mjpeg_door = self.find_mjpeg(&mut r, ip, &http_ports, v).await;
            }
        }
        let door = locked
            .map(|(p, path)| Door::Rtsp(p, path))
            .or(mjpeg_door.map(Door::Http))
            .or(http_door.map(|(_, u)| Door::Http(u)))
            .or(service.clone().filter(|_| onvif_locked).map(Door::Onvif));
        if r.streams.iter().any(|s| s.verified) {
            r.login.state = LoginState::NotNeeded;
        }
        if let Some(door) = door {
            self.log_in(&mut r, seed, &door, service.filter(|_| onvif_locked), maker)
                .await;
        }
        if r.protocols.contains("baichuan") && r.streams.is_empty() {
            // The address ZoneMinder takes for these; it runs neolink to read them.
            r.streams.push(Stream {
                url: format!("neolink://{ip}"),
                ..Stream::default()
            });
            if r.login.source.is_none() {
                r.login.state = LoginState::NotTried;
                r.login.note = Some("only neolink can log in to this camera".into());
            }
        }
        if r.streams.iter().any(|s| s.verified) {
            r.confidence = Confidence::Confirmed;
        }
        Some(r)
    }

    /// Ask for each maker's own page without a login.
    async fn check_vendor_pages(
        &self,
        ip: Ipv4Addr,
        port: u16,
        only: Option<&Vendor>,
        said: &mut Vec<String>,
    ) -> (Option<&Vendor>, Option<(String, Url)>) {
        let asked = self
            .vendors
            .iter()
            .filter(|v| only.is_none_or(|o| o.id == v.id));
        let pages = join_all(asked.filter_map(|v| {
            let u = web(ip, port, v.check.as_deref()?)?;
            Some(async move { Some((v, http::get(&self.http, &u).await?, u)) })
        }));
        let (guarded_everywhere, pages) = futures::join!(self.guards_everything(ip, port), pages);
        let mut hits = Vec::new();
        for (v, page, u) in pages.into_iter().flatten() {
            let hit = match v.check_body.as_deref() {
                Some(b) => page.body.contains(b),
                None => page.status == 401 && !guarded_everywhere,
            };
            if hit {
                said.extend(page.server.clone());
                said.extend(page.challenge.as_ref().map(|c| c.realm().to_owned()));
                hits.push((v, u, page.challenge));
            }
        }
        if hits.len() != 1 {
            return (None, None);
        }
        let (v, u, challenge) = hits.remove(0);
        (Some(v), challenge.map(|_| (v.id.clone(), u)))
    }

    /// Fill in streams that open without a login. Returns the first that needs one.
    async fn find_streams(
        &self,
        r: &mut Report,
        ip: Ipv4Addr,
        port: Option<u16>,
        hint: Option<&Vendor>,
        known: &[(u16, String)],
    ) -> Option<(u16, String)> {
        if r.streams.is_empty() && port.is_some() {
            r.streams = known
                .iter()
                .filter_map(|(p, path)| guess(ip, *p, path))
                .collect();
        }
        let certain = !r.streams.is_empty();
        if !certain {
            let port = port?;
            let paths: Vec<String> = match hint.filter(|v| !v.streams.is_empty()) {
                Some(v) => v.streams.clone(),
                None => COMMON_PATHS.iter().map(|p| (*p).to_owned()).collect(),
            };
            r.streams = paths.iter().filter_map(|p| guess(ip, port, p)).collect();
        }
        let mut locked = None;
        for s in &mut r.streams {
            let Ok(u) = Url::parse(&s.url) else { continue };
            let (port, path) = (u.port().unwrap_or(554), path_of(&u));
            let Some(a) = rtsp::describe(ip, port, &path).await else {
                continue;
            };
            if a.status == 401 {
                // The rest will say the same.
                locked = Some((port, path));
                break;
            }
            verify(s, &a);
        }
        if locked.is_none() {
            r.streams.retain(|s| s.verified || certain);
        } else if hint.is_none() && !certain {
            // Unknown make: the address is all we know.
            r.streams.retain(|s| s.verified);
            r.streams.extend(guess(ip, port?, "/"));
        }
        locked
    }

    /// Fill in a motion JPEG stream. Returns its address if it needs a login.
    async fn find_mjpeg(
        &self,
        r: &mut Report,
        ip: Ipv4Addr,
        ports: &[u16],
        v: &Vendor,
    ) -> Option<Url> {
        for entry in &v.mjpeg {
            let (only, path) = vendor::mjpeg_place(entry);
            for &p in ports.iter().filter(|p| only.is_none_or(|o| o == **p)) {
                let Some(u) = web(ip, p, path) else { continue };
                let Some(page) = http::get(&self.http, &u).await else {
                    continue;
                };
                if page.mjpeg {
                    r.protocols.insert("mjpeg");
                    r.evidence.push(format!("motion JPEG on port {p}"));
                    r.streams.extend(mjpeg_stream(ip, p, path, true));
                    return None;
                }
                if page.status == 401 {
                    // Some servers guard even pages they don't have, so keep every address.
                    let all = v.mjpeg.iter().map(|m| vendor::mjpeg_place(m));
                    r.streams.extend(
                        all.filter_map(|(o, path)| mjpeg_stream(ip, o.unwrap_or(p), path, false)),
                    );
                    return Some(u);
                }
            }
        }
        None
    }

    /// Does it ask for a login even for a page that can't exist?
    async fn guards_everything(&self, ip: Ipv4Addr, port: u16) -> bool {
        match web(ip, port, NO_SUCH_PAGE) {
            Some(u) => http::get(&self.http, &u)
                .await
                .is_none_or(|p| p.status == 401),
            None => true,
        }
    }

    async fn knock(&self, door: &Door, ip: Ipv4Addr, creds: &Credentials) -> Outcome {
        let status = match door {
            Door::Rtsp(port, path) => match rtsp::describe_as(ip, *port, path, creds).await {
                Attempt::NotSent(_) => return Outcome::NotSent,
                Attempt::Sent(a) => a.map(|a| a.status),
            },
            Door::Http(u) => {
                // The challenge we saw first may have expired.
                let fresh = http::get(&self.http, u).await.and_then(|p| p.challenge);
                let Some(fresh) = fresh else {
                    return Outcome::NotSent;
                };
                http::get_as(&self.http, u, &fresh, creds)
                    .await
                    .map(|p| p.status)
            }
            Door::Onvif(u) => match self.onvif.inspect(u, Some(creds)).await {
                Ok(_) => Some(200),
                Err(OnvifError::Auth) => Some(401),
                Err(OnvifError::Other(_)) => None,
            },
        };
        match status {
            Some(401) => Outcome::Refused,
            Some(403 | 423 | 429) => Outcome::Stop("the account may be locked or not allowed"),
            Some(s) if s < 500 => Outcome::Accepted,
            _ => Outcome::Stop("the camera gave no usable answer to a login"),
        }
    }

    /// Open a web page with a login that was accepted before.
    async fn watch(&self, u: &Url, creds: &Credentials) -> Option<http::Page> {
        let page = http::get(&self.http, u).await?;
        match &page.challenge {
            Some(ch) if page.status == 401 => http::get_as(&self.http, u, ch, creds).await,
            _ => Some(page),
        }
    }

    /// The logins allowed on this camera, or why there are none.
    fn candidates(&self, seed: &Seed, maker: Option<&Vendor>) -> Result<Vec<Candidate>, String> {
        if seed.ip.is_some_and(|ip| self.cfg.no_login.contains(&ip)) {
            return Err("logins are off for this address".into());
        }
        if seed.hellos.iter().any(|h| h.activated == Some(false)) {
            return Err("it has not been set up yet: do that, then scan again".into());
        }
        let k = &seed.known;
        let stored = k.stream_login.as_ref().or(k.onvif_login.as_ref());
        if let Some(creds) = stored {
            return Ok(vec![Candidate {
                creds: creds.clone(),
                onvif: k.onvif_login.as_ref().unwrap_or(creds).clone(),
                source: LoginSource::Zoneminder,
            }]);
        }
        if let Some(c) = &self.cfg.login {
            return Ok(vec![Candidate::new(c.clone(), LoginSource::Supplied)]);
        }
        if !k.monitors.is_empty() {
            return Err("ZoneMinder already uses this camera but has no login for it".into());
        }
        if !self.cfg.factory_logins {
            return Err("factory logins are off".into());
        }
        if let Some(why) = &seed.factory_off {
            return Err(why.clone());
        }
        let v = maker.ok_or("maker not confirmed, so no factory login was tried")?;
        if v.logins.is_empty() {
            return Err(format!("no factory login is known for {}", v.name));
        }
        if self.ledger.is_none() {
            return Err("no record of earlier attempts can be kept, so none was made".into());
        }
        let all = v.logins.iter().take(usize::from(MAX_FAILED));
        Ok(all
            .map(|(u, p)| {
                let creds = Credentials {
                    username: u.clone(),
                    password: p.clone(),
                };
                Candidate::new(creds, LoginSource::Factory)
            })
            .collect())
    }

    /// Record a factory login before sending it. False: don't send it.
    fn reserve(&self, key: &str, c: &Candidate, place: &str) -> bool {
        let id = c.id(place);
        !c.factory()
            || self
                .ledger
                .as_ref()
                .is_some_and(|l| l.reserve(key, &id).unwrap_or(false))
    }

    fn refund(&self, key: &str, c: &Candidate, place: &str) {
        if let Some(l) = self.ledger.as_ref().filter(|_| c.factory()) {
            // Failing to refund only makes us more careful next time.
            let _ = l.refund(key, &c.id(place));
        }
    }

    async fn log_in(
        &self,
        r: &mut Report,
        seed: &Seed,
        door: &Door,
        onvif: Option<Url>,
        maker: Option<&Vendor>,
    ) {
        let Some(ip) = seed.ip else { return };
        let key = r.mac.clone().unwrap_or_else(|| ip.to_string());
        r.login = Login {
            state: LoginState::NotTried,
            ..Login::default()
        };
        let candidates = match self.candidates(seed, maker) {
            Ok(c) => c,
            Err(why) => {
                r.login.note = Some(why);
                return;
            }
        };
        let mut accepted = None;
        for c in candidates {
            if !self.reserve(&key, &c, "login") {
                r.login.note = Some("this camera refused its factory login before".into());
                continue;
            }
            r.login.source = Some(c.source);
            match self.knock(door, ip, c.at(door)).await {
                Outcome::Accepted => {
                    self.refund(&key, &c, "login");
                    accepted = Some(c);
                    break;
                }
                Outcome::Refused => {
                    r.login.failed_attempts += 1;
                    r.login.state = LoginState::Rejected;
                    if c.source == LoginSource::Zoneminder {
                        r.login.note = Some("the login stored in ZoneMinder was refused".into());
                    }
                }
                Outcome::Stop(why) => {
                    r.login.failed_attempts += 1;
                    r.login.state = LoginState::Rejected;
                    r.login.note = Some(why.into());
                    break;
                }
                Outcome::NotSent => {
                    self.refund(&key, &c, "login");
                    r.login.note = Some("the camera stopped asking for a login".into());
                    break;
                }
            }
        }
        let Some(c) = accepted else { return };
        r.login.state = LoginState::Accepted;
        r.login.factory_default = c.factory();
        let used = c.at(door);
        r.login.username = Some(used.username.clone());
        // ZoneMinder's are its own to show.
        let show = self.cfg.show_passwords && c.source != LoginSource::Zoneminder;
        r.login.password = show.then(|| used.password.clone());

        // Some makers keep separate ONVIF accounts, so this can be refused too.
        if let Some(u) = onvif
            && r.login.failed_attempts < MAX_FAILED
            && self.reserve(&key, &c, "onvif")
        {
            match self.onvif.inspect(&u, Some(&c.onvif)).await {
                Ok(d) => {
                    self.refund(&key, &c, "onvif");
                    apply_details(r, d, ip);
                }
                Err(OnvifError::Auth) => {
                    r.login.failed_attempts += 1;
                    r.login.note =
                        Some("ONVIF refused this login; it may need its own user".into());
                }
                Err(OnvifError::Other(e)) => {
                    self.refund(&key, &c, "onvif");
                    r.evidence.push(format!("ONVIF: {e}"));
                }
            }
        }
        for s in r
            .streams
            .iter_mut()
            .filter(|s| !s.verified)
            .take(MAX_STREAMS)
        {
            if r.login.failed_attempts >= MAX_FAILED || !self.reserve(&key, &c, "rtsp") {
                break;
            }
            let Some(u) = Url::parse(&s.url).ok() else {
                continue;
            };
            if u.scheme() != "rtsp" {
                match self.watch(&u, &c.creds).await {
                    Some(p) if matches!(p.status, 401 | 403) => {
                        r.login.failed_attempts += 1;
                        r.login.note = Some("the stream refused this login".into());
                        break;
                    }
                    Some(p) => {
                        self.refund(&key, &c, "rtsp");
                        if p.mjpeg {
                            s.verified = true;
                            r.protocols.insert("mjpeg");
                        }
                    }
                    None => break,
                }
                continue;
            }
            match rtsp::describe_as(ip, u.port().unwrap_or(554), &path_of(&u), &c.creds).await {
                Attempt::Sent(Some(a)) if matches!(a.status, 401 | 403) => {
                    r.login.failed_attempts += 1;
                    r.login.note = Some("RTSP refused this login".into());
                    break;
                }
                Attempt::Sent(Some(a)) | Attempt::NotSent(Some(a)) => {
                    self.refund(&key, &c, "rtsp");
                    verify(s, &a);
                }
                Attempt::NotSent(None) => self.refund(&key, &c, "rtsp"),
                Attempt::Sent(None) => break,
            }
        }
        if r.streams.iter().any(|s| s.verified) {
            r.streams.retain(|s| s.verified);
        }
    }
}

fn guess(ip: Ipv4Addr, port: u16, path: &str) -> Option<Stream> {
    Some(Stream {
        url: url("rtsp", ip, port, path)?.to_string(),
        ..Stream::default()
    })
}

fn mjpeg_stream(ip: Ipv4Addr, port: u16, path: &str, verified: bool) -> Option<Stream> {
    Some(Stream {
        url: web(ip, port, path)?.to_string(),
        codec: Some("MJPEG".into()),
        verified,
        ..Stream::default()
    })
}

fn verify(s: &mut Stream, a: &rtsp::Answer) {
    if a.status == 200
        && let Some(codec) = a.video()
    {
        s.verified = true;
        s.codec = codec.or(s.codec.take());
    }
}

fn apply_details(r: &mut Report, d: Details, ip: Ipv4Addr) {
    r.manufacturer = d.manufacturer.or(r.manufacturer.take());
    r.model = d.model.or(r.model.take());
    r.firmware = d.firmware.or(r.firmware.take());
    r.serial = d.serial.or(r.serial.take());
    r.ptz = d.ptz;
    let streams: Vec<Stream> = d
        .profiles
        .into_iter()
        .filter_map(|p| {
            // Keep the port and path, never the host or a login: the camera may give
            // an old address, or another machine's.
            let u = Url::parse(p.uri.as_deref()?)
                .ok()
                .filter(|u| u.scheme() == "rtsp")?;
            let mut s = guess(ip, u.port().unwrap_or(554), &path_of(&u))?;
            (s.name, s.codec) = (p.name, p.codec);
            (s.width, s.height, s.fps) = (p.width, p.height, p.fps);
            Some(s)
        })
        .take(MAX_STREAMS)
        .collect();
    if !streams.is_empty() {
        r.streams = streams;
    }
}

#[cfg(test)]
mod tests;
