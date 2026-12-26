//! A whole scan: list USB cameras, find hosts, then look at each one.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::future::join_all;
use ipnet::Ipv4Net;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::UnboundedSender;

use crate::hello;
use crate::host::{Seed, default_ports};
use crate::http;
use crate::known::Inventory;
use crate::ledger::Ledger;
use crate::model::{Confidence, Credentials, Event, Report};
use crate::net::{self, Interface, MAX_HOSTS, MAX_PREFIX};
use crate::onvif::{self, Announcement, Onvif};
use crate::usb;
use crate::vendor::{self, MacRegistry, Vendor};

#[derive(Debug, Clone)]
pub struct Config {
    /// Empty: every interface that isn't a container bridge or VPN.
    pub interfaces: Vec<String>,
    /// Scan these private networks instead of the interfaces' own networks. May be behind a router.
    pub subnets: Vec<Ipv4Net>,
    /// Scan the interfaces' own networks as well as `subnets`.
    pub local_too: bool,
    /// List the USB cameras of this machine, unless only `subnets` are wanted.
    pub usb: bool,
    /// Allow `subnets` larger than a /20. They can take hours.
    pub large: bool,
    /// ZoneMinder's zm.conf. Its cameras are recognised and get the logins stored there, never a
    /// factory one. A missing file means no ZoneMinder. Needs the `zoneminder` feature.
    pub zoneminder: Option<PathBuf>,
    /// Try this login instead of factory ones.
    pub login: Option<Credentials>,
    /// Try a confirmed maker's factory logins.
    pub factory_logins: bool,
    /// Never log in here: cameras that are already in use.
    pub no_login: Vec<Ipv4Addr>,
    pub show_passwords: bool,
    /// Report hosts that don't look like cameras too.
    pub all_hosts: bool,
    pub mac_list: Option<PathBuf>,
    /// Where refused factory logins are remembered. None: don't try any.
    pub ledger: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            interfaces: vec![],
            subnets: vec![],
            local_too: false,
            usb: true,
            large: false,
            zoneminder: None,
            login: None,
            factory_logins: true,
            no_login: vec![],
            show_passwords: false,
            all_hosts: false,
            mac_list: None,
            ledger: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}: {1}")]
    Io(String, std::io::Error),
    #[error("HTTP client: {0}")]
    Http(#[from] reqwest::Error),
}

pub struct Scanner {
    pub(crate) cfg: Config,
    pub(crate) http: reqwest::Client,
    pub(crate) onvif: Arc<dyn Onvif>,
    pub(crate) vendors: Vec<Vendor>,
    pub(crate) macs: MacRegistry,
    pub(crate) ledger: Option<Ledger>,
    pub(crate) slots: Semaphore,
    /// Hosts having all their ports checked at once.
    pub(crate) sweeps: Semaphore,
    warnings: Vec<String>,
}

impl Scanner {
    pub fn new(cfg: Config) -> Result<Self, Error> {
        let http = http::client()?;
        let onvif = onvif::default(http.clone());
        Self::with_onvif(cfg, onvif)
    }

    /// Use another ONVIF client.
    pub fn with_onvif(cfg: Config, onvif: Arc<dyn Onvif>) -> Result<Self, Error> {
        for net in &cfg.subnets {
            if !net::may_scan(net.network()) || !net::may_scan(net.broadcast()) {
                return Err(Error::Invalid(format!("{net} is not a private network")));
            }
            if net.prefix_len() < MAX_PREFIX && !cfg.large {
                return Err(Error::Invalid(format!(
                    "{net} is larger than a /{MAX_PREFIX}. Scanning it could take {}. \
                     To do it anyway, allow large networks (--large)",
                    span(net::estimate(0, size(net), default_ports().len()))
                )));
            }
        }
        if let Some(c) = &cfg.login
            && (c
                .username
                .chars()
                .chain(c.password.chars())
                .any(char::is_control)
                || c.username.is_empty())
        {
            return Err(Error::Invalid(
                "the login has no user name, or a control character".into(),
            ));
        }
        let mut warnings = Vec::new();
        let macs = MacRegistry::load(cfg.mac_list.clone())
            .map_err(|e| Error::Io("MAC address list".into(), e))?;
        if macs.is_empty() {
            warnings.push("no MAC address list found, so makers can't be guessed from it".into());
        }
        let wanted = cfg
            .ledger
            .clone()
            .filter(|_| cfg.factory_logins && cfg.login.is_none());
        let ledger = wanted.and_then(|p| match Ledger::new(p) {
            Ok(l) => Some(l),
            Err(e) => {
                warnings.push(format!(
                    "factory logins are off, can't record attempts: {e}"
                ));
                None
            }
        });
        Ok(Self {
            http: http::client()?,
            onvif,
            vendors: vendor::table(),
            macs,
            ledger,
            slots: Semaphore::new(net::SLOTS),
            sweeps: Semaphore::new(2),
            cfg,
            warnings,
        })
    }

    /// Look at one address only.
    pub async fn inspect(
        &self,
        ip: Ipv4Addr,
        events: &UnboundedSender<Event>,
    ) -> Result<(), Error> {
        let started = Instant::now();
        if !net::may_scan(ip) || net::own_addresses().contains(&ip) {
            return Err(Error::Invalid(format!(
                "{ip} is not another machine on a private network"
            )));
        }
        self.warn(events);
        let zm = self.known_cameras(events).await;
        let mac = net::sweep(&[ip]).await.ok().and_then(|mut m| m.remove(&ip));
        let mut hellos = hello::each(&[ip], Duration::from_millis(1500)).await;
        let seed = Seed {
            ip: Some(ip),
            mac,
            announced: None,
            hellos: hellos.remove(&ip).unwrap_or_default(),
            known: zm.hosts.get(&ip).cloned().unwrap_or_default(),
            factory_off: zm.blocked,
            deep: true,
        };
        let report = self.probe_host(seed, &default_ports()).await;
        let cameras = usize::from(
            report
                .as_ref()
                .is_some_and(|r| r.confidence > Confidence::None),
        );
        if let Some(r) = report {
            let _ = events.send(Event::Camera(Box::new(r)));
        }
        finish(events, 1, cameras, started);
        Ok(())
    }

    pub async fn scan(&self, events: &UnboundedSender<Event>) -> Result<(), Error> {
        let started = Instant::now();
        let ifaces = net::interfaces(&self.cfg.interfaces)
            .map_err(|e| Error::Io("network interfaces".into(), e))?;
        if let Some(n) = self
            .cfg
            .interfaces
            .iter()
            .find(|n| !ifaces.iter().any(|i| i.name == **n))
        {
            return Err(Error::Invalid(format!(
                "interface {n} is down, missing or has no IPv4"
            )));
        }
        self.warn(events);
        let zm = self.known_cameras(events).await;
        let (nets, shrunk) = self.networks(&ifaces);
        for message in shrunk {
            let _ = events.send(Event::Warning { message });
        }
        let (plugged, trouble) = self.usb_cameras(&zm).await;
        let mut cameras = plugged.len();
        if nets.is_empty() && plugged.is_empty() {
            return Err(Error::Invalid(
                "no network to scan: name an interface or a subnet".into(),
            ));
        }
        let _ = events.send(Event::Started {
            networks: nets.iter().map(ToString::to_string).collect(),
        });
        for message in trouble {
            let _ = events.send(Event::Warning { message });
        }
        for r in plugged {
            let _ = events.send(Event::Camera(Box::new(r)));
        }
        if nets.is_empty() {
            let message = "no network to scan, so only USB cameras are listed".into();
            let _ = events.send(Event::Warning { message });
            finish(events, 0, cameras, started);
            return Ok(());
        }

        if let Some(message) = time_warning(&nets, &ifaces) {
            let _ = events.send(Event::Warning { message });
        }

        let own = net::own_addresses();
        let in_scope = |ip: &Ipv4Addr| {
            net::may_scan(*ip)
                && !own.contains(ip)
                && (self.cfg.subnets.is_empty()
                    || self.cfg.local_too
                    || nets.iter().any(|n| n.contains(ip)))
        };
        // A block at a time: a large network would fill the memory and the neighbour table.
        // `nets` don't overlap, so no address comes twice.
        let mut hosts = nets
            .iter()
            .flat_map(Ipv4Net::hosts)
            .filter(|ip| net::may_scan(*ip) && !own.contains(ip));
        let mut next_block = || -> Block {
            let block = hosts.by_ref().take(MAX_HOSTS);
            // Neighbours can be found by ARP. Hosts behind a router have to be asked directly.
            let (near, far) = block.partition(|ip| ifaces.iter().any(|i| i.net.contains(ip)));
            Block { near, far }
        };
        let mut block = next_block();
        let locals: Vec<Ipv4Addr> = ifaces.iter().map(|i| i.ip).collect();
        let (swept, announced, (hellos, trouble)) = tokio::join!(
            net::sweep(&block.near),
            join_all(ifaces.iter().map(|i| self.announcements(i, true, vec![]))),
            hello::everyone(&locals, WINDOW),
        );
        let mut heard = Heard::default();
        heard.announced(announced, events);
        hello::merge(&mut heard.hellos, hellos);
        for message in trouble {
            let _ = events.send(Event::Warning { message });
        }
        heard.keep(in_scope);

        let mut count = 0;
        let mut swept = swept;
        loop {
            let macs = swept.map_err(|e| Error::Io("neighbour sweep".into(), e))?;
            // Switches and Wi-Fi often drop multicast, so ask every live host as well.
            let live: Vec<Ipv4Addr> = macs.keys().chain(&block.far).copied().collect();
            let wait = window(live.len());
            let (announced, hellos) = tokio::join!(
                join_all(ifaces.iter().enumerate().map(|(n, i)| {
                    let mut ask: Vec<Ipv4Addr> = macs
                        .keys()
                        .copied()
                        .filter(|ip| i.net.contains(ip))
                        .collect();
                    if n == 0 {
                        ask.extend(&block.far);
                    }
                    self.announcements(i, false, ask)
                })),
                hello::each(&live, wait),
            );
            heard.announced(announced, events);
            hello::merge(&mut heard.hellos, hellos);
            heard.keep(in_scope);

            let following = next_block();
            let last = following.is_empty();
            // What answered from an address of a later block waits for its turn, and what is
            // in no block at all is looked at in the end.
            let ours: BTreeSet<Ipv4Addr> = block.near.iter().chain(&block.far).copied().collect();
            let ready = |ip: &Ipv4Addr| ours.contains(ip) || last;
            let ips: BTreeSet<Ipv4Addr> = macs
                .keys()
                .chain(&block.far)
                .chain(heard.addresses().filter(|ip| ready(ip)))
                .copied()
                .collect();
            let covered = |ip: &Ipv4Addr| {
                ifaces.iter().any(|i| i.net.contains(ip)) || nets.iter().any(|n| n.contains(ip))
            };
            let (seeds, strays): (Vec<Seed>, Vec<Seed>) = ips
                .iter()
                .map(|ip| Seed {
                    ip: Some(*ip),
                    mac: macs.get(ip).cloned(),
                    announced: heard.onvif.remove(ip),
                    hellos: heard.hellos.remove(ip).unwrap_or_default(),
                    known: zm.hosts.get(ip).cloned().unwrap_or_default(),
                    factory_off: zm.blocked.clone(),
                    deep: false,
                })
                .partition(|s| s.ip.as_ref().is_some_and(covered));
            count += seeds.len();
            for r in strays.into_iter().filter_map(|s| self.stray(s)) {
                (count, cameras) = (count + 1, cameras + 1);
                let _ = events.send(Event::Camera(Box::new(r)));
            }
            cameras += self.probe_all(seeds, events).await;
            // Answers that came after their block are repeats: its hosts have been looked at.
            heard.keep(|ip| !ours.contains(ip));
            if last {
                break;
            }
            block = following;
            swept = net::sweep(&block.near).await;
        }
        finish(events, count, cameras, started);
        Ok(())
    }

    /// Look at each host and report the cameras. Returns how many there were.
    async fn probe_all(&self, seeds: Vec<Seed>, events: &UnboundedSender<Event>) -> usize {
        let ports = default_ports();
        let mut cameras = 0;
        let mut work = futures::stream::iter(seeds)
            .map(|s| self.probe_host(s, &ports))
            .buffer_unordered(48);
        while let Some(r) = work.next().await {
            let Some(r) = r else { continue };
            cameras += usize::from(r.confidence > Confidence::None);
            if r.confidence > Confidence::None || self.cfg.all_hosts && !r.open_ports.is_empty() {
                let _ = events.send(Event::Camera(Box::new(r)));
            }
        }
        cameras
    }

    fn warn(&self, events: &UnboundedSender<Event>) {
        for message in &self.warnings {
            let _ = events.send(Event::Warning {
                message: message.clone(),
            });
        }
    }

    async fn known_cameras(&self, events: &UnboundedSender<Event>) -> Inventory {
        #[cfg(feature = "zoneminder")]
        if let Some(conf) = &self.cfg.zoneminder {
            let mut zm = crate::zoneminder::load(conf).await;
            for message in zm.warnings.drain(..) {
                let _ = events.send(Event::Warning { message });
            }
            return zm;
        }
        let _ = events;
        Inventory::default()
    }

    async fn usb_cameras(&self, zm: &Inventory) -> (Vec<Report>, Vec<String>) {
        if !self.cfg.usb || !self.cfg.subnets.is_empty() && !self.cfg.local_too {
            return (vec![], vec![]);
        }
        let monitors = zm.devices.clone();
        tokio::task::spawn_blocking(move || usb::find(&monitors))
            .await
            .unwrap_or_else(|e| (vec![], vec![format!("can't look for USB cameras: {e}")]))
    }

    fn networks(&self, ifaces: &[Interface]) -> (Vec<Ipv4Net>, Vec<String>) {
        if !self.cfg.subnets.is_empty() && !self.cfg.local_too {
            return (apart(self.cfg.subnets.clone()), vec![]);
        }
        let mut notes = Vec::new();
        let mut nets: Vec<Ipv4Net> = ifaces
            .iter()
            .filter(|i| net::may_scan(i.ip))
            .filter_map(|i| {
                if i.net.prefix_len() >= MAX_PREFIX {
                    return Some(i.net);
                }
                let near = Ipv4Net::new(i.ip, 22).ok()?.trunc();
                notes.push(format!(
                    "{} on {} is too large to scan; scanning {near}. \
                     Name subnets for more (--subnet, and --large above a /{MAX_PREFIX}).",
                    i.net, i.name
                ));
                Some(near)
            })
            .collect();
        nets.extend(&self.cfg.subnets);
        nets.sort_unstable();
        nets.dedup();
        (apart(nets), notes)
    }

    async fn announcements(
        &self,
        i: &Interface,
        multicast: bool,
        unicast: Vec<Ipv4Addr>,
    ) -> Result<Vec<Announcement>, String> {
        if !multicast && unicast.is_empty() {
            return Ok(vec![]);
        }
        let window = if multicast {
            WINDOW
        } else {
            window(unicast.len())
        };
        let found = self.onvif.discover(i.ip, multicast, &unicast, window).await;
        found.map_err(|e| format!("{}: {e}", i.name))
    }
}

/// How long to wait for answers to a multicast question.
const WINDOW: Duration = Duration::from_secs(3);

/// How long to wait for answers from this many hosts, asked one by one: long enough to have
/// asked them all twice.
fn window(hosts: usize) -> Duration {
    Duration::from_millis(2000) + Duration::from_micros(700) * u32::try_from(hosts).unwrap_or(0)
}

struct Block {
    near: Vec<Ipv4Addr>,
    far: Vec<Ipv4Addr>,
}

impl Block {
    fn is_empty(&self) -> bool {
        self.near.is_empty() && self.far.is_empty()
    }
}

/// Answers to discovery that haven't been followed up.
#[derive(Default)]
struct Heard {
    onvif: BTreeMap<Ipv4Addr, Announcement>,
    hellos: hello::Found,
}

impl Heard {
    fn announced(
        &mut self,
        answers: Vec<Result<Vec<Announcement>, String>>,
        events: &UnboundedSender<Event>,
    ) {
        for a in answers {
            match a {
                Ok(list) => {
                    for a in list {
                        if let Some(ip) = a.ip {
                            self.onvif.entry(ip).or_insert(a);
                        }
                    }
                }
                Err(message) => {
                    let _ = events.send(Event::Warning { message });
                }
            }
        }
    }

    fn keep(&mut self, wanted: impl Fn(&Ipv4Addr) -> bool) {
        self.onvif.retain(|ip, _| wanted(ip));
        self.hellos.retain(|ip, _| wanted(ip));
    }

    fn addresses(&self) -> impl Iterator<Item = &Ipv4Addr> {
        self.onvif.keys().chain(self.hellos.keys())
    }
}

/// Without the networks that lie inside another one.
fn apart(nets: Vec<Ipv4Net>) -> Vec<Ipv4Net> {
    let mut nets: Vec<Ipv4Net> = nets.iter().map(Ipv4Net::trunc).collect();
    // A larger network sorts before those inside it.
    nets.sort_unstable();
    let mut out: Vec<Ipv4Net> = Vec::new();
    for n in nets {
        if !out.last().is_some_and(|o| o.contains(&n)) {
            out.push(n);
        }
    }
    out
}

fn size(net: &Ipv4Net) -> usize {
    1usize << (32 - net.prefix_len())
}

/// Something to say before a scan of more addresses than one /20.
fn time_warning(nets: &[Ipv4Net], ifaces: &[Interface]) -> Option<String> {
    let all: usize = nets.iter().map(size).sum();
    if all <= MAX_HOSTS {
        return None;
    }
    let attached = apart(ifaces.iter().map(|i| i.net).collect());
    let near: usize = nets
        .iter()
        .flat_map(|n| attached.iter().map(move |a| (n, a)))
        .map(|(n, a)| match () {
            () if a.contains(n) => size(n),
            () if n.contains(a) => size(a),
            () => 0,
        })
        .sum();
    let time = net::estimate(near, all - near, default_ports().len());
    Some(format!(
        "{all} addresses to scan: this could take {}. Cameras are listed as they are found.",
        span(time)
    ))
}

/// "up to about 2 hours"
fn span(d: Duration) -> String {
    let minutes = d.as_secs().div_ceil(60);
    let (n, unit) = match minutes {
        0..=90 => (minutes, "minute"),
        91..=2880 => (minutes.div_ceil(60), "hour"),
        _ => (minutes.div_ceil(1440), "day"),
    };
    format!("up to about {n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn finish(events: &UnboundedSender<Event>, hosts: usize, cameras: usize, started: Instant) {
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let _ = events.send(Event::Finished {
        hosts,
        cameras,
        elapsed_ms,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(cfg: Config) -> bool {
        matches!(Scanner::new(cfg), Err(Error::Invalid(_)))
    }

    #[test]
    fn refuses_public_huge_and_broken_input() {
        let net = |n: &str| Config {
            subnets: vec![n.parse().unwrap()],
            ..Config::default()
        };
        for n in [
            "8.8.8.0/24",
            "10.0.0.0/8",
            "0.0.0.0/0",
            "127.0.0.0/24",
            "192.168.0.0/15",
        ] {
            assert!(refused(net(n)), "{n}");
        }
        assert!(!refused(net("10.1.0.0/20")));
        let large = |n: &str| Config {
            large: true,
            ..net(n)
        };
        assert!(refused(net("10.1.0.0/19")));
        assert!(!refused(large("10.1.0.0/19")));
        assert!(!refused(large("10.0.0.0/8")));
        // Large, but still never public.
        for n in ["8.8.0.0/16", "192.168.0.0/15", "0.0.0.0/0"] {
            assert!(refused(large(n)), "{n}");
        }
        for (u, p) in [("a\r\nX: y", "p"), ("a", "p\n"), ("", "p")] {
            let login = Some(Credentials {
                username: u.into(),
                password: p.into(),
            });
            assert!(
                refused(Config {
                    login,
                    ..Config::default()
                }),
                "{u:?}"
            );
        }
    }

    #[tokio::test]
    async fn inspect_refuses_public_and_own_addresses() {
        let s = Scanner::new(Config::default()).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        for ip in ["1.1.1.1", "127.0.0.1", "169.254.169.254"] {
            assert!(s.inspect(ip.parse().unwrap(), &tx).await.is_err(), "{ip}");
        }
    }

    #[test]
    fn warns_about_time_only_above_a_20() {
        let nets = |l: &[&str]| -> Vec<Ipv4Net> { l.iter().map(|n| n.parse().unwrap()).collect() };
        assert_eq!(time_warning(&nets(&["10.0.0.0/20"]), &[]), None);
        assert!(time_warning(&nets(&["10.0.0.0/20", "10.9.0.0/24"]), &[]).is_some());
        let far = time_warning(&nets(&["10.0.0.0/16"]), &[]).unwrap();
        assert!(
            far.contains("65536 addresses") && far.contains("hours"),
            "{far}"
        );
        let near = Interface {
            name: "e".into(),
            ip: "10.0.0.1".parse().unwrap(),
            net: "10.0.0.0/8".parse().unwrap(),
        };
        let near = time_warning(&nets(&["10.0.0.0/16"]), &[near]).unwrap();
        assert!(near.contains("minutes"), "{near}");
    }

    #[test]
    fn overlapping_networks_are_scanned_once() {
        let nets = ["10.0.1.0/24", "10.0.0.0/16", "10.1.0.0/24", "10.0.0.0/16"];
        let nets = apart(nets.iter().map(|n| n.parse().unwrap()).collect());
        let nets: Vec<String> = nets.iter().map(ToString::to_string).collect();
        assert_eq!(nets, ["10.0.0.0/16", "10.1.0.0/24"]);
    }

    #[test]
    fn large_interface_networks_shrink_around_us() {
        let s = Scanner::new(Config::default()).unwrap();
        let i = |ip: &str, net: &str| Interface {
            name: "e".into(),
            ip: ip.parse().unwrap(),
            net: net.parse().unwrap(),
        };
        let (nets, notes) = s.networks(&[
            i("172.18.5.9", "172.18.0.0/16"),
            i("192.168.1.5", "192.168.1.0/24"),
        ]);
        let nets: Vec<String> = nets.iter().map(ToString::to_string).collect();
        assert_eq!(nets, ["172.18.4.0/22", "192.168.1.0/24"]);
        assert_eq!(notes.len(), 1);

        let far = Config {
            subnets: vec!["10.9.0.0/24".parse().unwrap()],
            ..Config::default()
        };
        let near = [i("192.168.1.5", "192.168.1.0/24")];
        let count = |c: Config| Scanner::new(c).unwrap().networks(&near).0.len();
        assert_eq!(count(far.clone()), 1);
        assert_eq!(
            count(Config {
                local_too: true,
                ..far
            }),
            2
        );
    }
}
