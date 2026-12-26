//! A whole scan: find hosts, then look at each one.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::future::join_all;
use ipnet::Ipv4Net;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::UnboundedSender;

use crate::host::{Seed, default_ports};
use crate::http;
use crate::known::Inventory;
use crate::ledger::Ledger;
use crate::model::{Confidence, Credentials, Event};
use crate::net::{self, Interface, MAX_HOSTS};
use crate::onvif::{self, Announcement, Onvif};
use crate::vendor::{self, MacRegistry, Vendor};

#[derive(Debug, Clone)]
pub struct Config {
    /// Empty: every interface that isn't a container bridge or VPN.
    pub interfaces: Vec<String>,
    /// Scan these private networks instead of the interfaces' own networks. May be behind a router.
    pub subnets: Vec<Ipv4Net>,
    /// Scan the interfaces' own networks as well as `subnets`.
    pub local_too: bool,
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
            if net.hosts().count() > MAX_HOSTS {
                return Err(Error::Invalid(format!("{net} is larger than a /20")));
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
            slots: Semaphore::new(256),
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
        let seed = Seed {
            ip: Some(ip),
            mac,
            announced: None,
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
        if nets.is_empty() {
            return Err(Error::Invalid(
                "no network to scan: name an interface or a subnet".into(),
            ));
        }
        let _ = events.send(Event::Started {
            networks: nets.iter().map(ToString::to_string).collect(),
        });

        let own = net::own_addresses();
        let mut hosts: Vec<Ipv4Addr> = nets.iter().flat_map(Ipv4Net::hosts).collect();
        hosts.retain(|ip| net::may_scan(*ip) && !own.contains(ip));
        hosts.sort_unstable();
        hosts.dedup();
        let in_scope = |ip: &Ipv4Addr| {
            net::may_scan(*ip)
                && !own.contains(ip)
                && (self.cfg.subnets.is_empty() || nets.iter().any(|n| n.contains(ip)))
        };
        // Neighbours can be found by ARP. Hosts behind a router have to be asked directly.
        let (near, far): (Vec<Ipv4Addr>, Vec<Ipv4Addr>) = hosts
            .into_iter()
            .partition(|ip| ifaces.iter().any(|i| i.net.contains(ip)));

        let (swept, announced) = tokio::join!(
            net::sweep(&near),
            join_all(ifaces.iter().map(|i| self.announcements(i, true, vec![]))),
        );
        let macs = swept.map_err(|e| Error::Io("neighbour sweep".into(), e))?;
        let mut found: BTreeMap<Ipv4Addr, Announcement> = BTreeMap::new();
        let mut take = |answers: Vec<Result<Vec<Announcement>, String>>| {
            for a in answers {
                match a {
                    Ok(list) => {
                        for a in list {
                            if let Some(ip) = a.ip.filter(|ip| in_scope(ip)) {
                                found.entry(ip).or_insert(a);
                            }
                        }
                    }
                    Err(message) => {
                        let _ = events.send(Event::Warning { message });
                    }
                }
            }
        };
        take(announced);
        // Switches and Wi-Fi often drop multicast, so ask every live host as well.
        take(
            join_all(ifaces.iter().enumerate().map(|(n, i)| {
                let mut ask: Vec<Ipv4Addr> = macs
                    .keys()
                    .copied()
                    .filter(|ip| i.net.contains(ip))
                    .collect();
                if n == 0 {
                    ask.extend(&far);
                }
                self.announcements(i, false, ask)
            }))
            .await,
        );

        let mut seeds: BTreeMap<Ipv4Addr, Seed> = BTreeMap::new();
        for ip in macs.keys().chain(found.keys()).chain(&far) {
            seeds.entry(*ip).or_insert_with(|| Seed {
                ip: Some(*ip),
                mac: macs.get(ip).cloned(),
                announced: found.get(ip).cloned(),
                known: zm.hosts.get(ip).cloned().unwrap_or_default(),
                factory_off: zm.blocked.clone(),
                deep: false,
            });
        }
        let ports = default_ports();
        let (hosts, mut cameras) = (seeds.len(), 0);
        let mut work = futures::stream::iter(seeds.into_values())
            .map(|s| self.probe_host(s, &ports))
            .buffer_unordered(48);
        while let Some(r) = work.next().await {
            let Some(r) = r else { continue };
            cameras += usize::from(r.confidence > Confidence::None);
            if r.confidence > Confidence::None || self.cfg.all_hosts && !r.open_ports.is_empty() {
                let _ = events.send(Event::Camera(Box::new(r)));
            }
        }
        finish(events, hosts, cameras, started);
        Ok(())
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

    fn networks(&self, ifaces: &[Interface]) -> (Vec<Ipv4Net>, Vec<String>) {
        if !self.cfg.subnets.is_empty() && !self.cfg.local_too {
            return (self.cfg.subnets.clone(), vec![]);
        }
        let mut notes = Vec::new();
        let mut nets: Vec<Ipv4Net> = ifaces
            .iter()
            .filter(|i| net::may_scan(i.ip))
            .filter_map(|i| {
                if i.net.prefix_len() >= 20 {
                    return Some(i.net);
                }
                let near = Ipv4Net::new(i.ip, 22).ok()?.trunc();
                notes.push(format!(
                    "{} on {} is too large to scan; scanning {near}. Name subnets for more.",
                    i.net, i.name
                ));
                Some(near)
            })
            .collect();
        nets.extend(&self.cfg.subnets);
        nets.sort_unstable();
        nets.dedup();
        (nets, notes)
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
        let window = Duration::from_millis(if multicast { 3000 } else { 2000 });
        let found = self.onvif.discover(i.ip, multicast, &unicast, window).await;
        found.map_err(|e| format!("{}: {e}", i.name))
    }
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
