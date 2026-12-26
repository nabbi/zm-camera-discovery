//! Discovery protocols that cameras answer besides ONVIF's: the makers' own, mDNS and SSDP.
//!
//! They find cameras with ONVIF switched off, rebranded ones, and ones whose address belongs to
//! another network. Every question is harmless: it carries no login, starts no session and
//! changes nothing.

mod makers;
mod mdns;
mod pro;
mod ssdp;

use std::collections::BTreeMap;
use std::io::Result;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use futures::future::join_all;
use socket2::{Domain, Protocol as Transport, Socket, Type};
use tokio::net::UdpSocket;
use tokio::time::{Instant, sleep, timeout_at};
use url::Url;

pub use ssdp::description;

const MAX_ANSWERS: usize = 4096;
const MAX_TEXT: usize = 120;

/// What a host said about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hello {
    pub protocol: &'static str,
    /// The answer says that this is a camera or a recorder. If not, it is only a hint.
    pub camera: bool,
    /// Id in vendors.toml of whoever made the protocol. The label may say otherwise.
    pub vendor: Option<&'static str>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    /// The owner can set this, so it never identifies the maker.
    pub name: Option<String>,
    pub mac: Option<String>,
    /// Worth trying on this host.
    pub ports: Vec<u16>,
    /// False: it has not been set up yet, and does nothing until it is.
    pub activated: Option<bool>,
    /// Where it describes itself. Always on the host that answered.
    pub location: Option<Url>,
}

impl Hello {
    /// Some answer twice, with more in one than in the other. What is there already stays.
    fn complete(&mut self, more: Self) {
        self.camera |= more.camera;
        self.vendor = self.vendor.or(more.vendor);
        for (to, from) in [
            (&mut self.model, more.model),
            (&mut self.serial, more.serial),
            (&mut self.firmware, more.firmware),
            (&mut self.name, more.name),
            (&mut self.mac, more.mac),
        ] {
            if to.is_none() {
                *to = from;
            }
        }
        for p in more.ports {
            if self.ports.len() < 8 && !self.ports.contains(&p) {
                self.ports.push(p);
            }
        }
        self.activated = self.activated.or(more.activated);
        self.location = self.location.take().or(more.location);
    }
}

/// One discovery protocol. Adding a maker is adding one of these.
struct Protocol {
    name: &'static str,
    ports: &'static [u16],
    group: Option<Ipv4Addr>,
    broadcast: bool,
    /// Hosts answer when asked one by one, so it works across a router.
    direct: bool,
    /// The port answers go to, if it isn't the one that asked.
    listen: Option<u16>,
    questions: fn() -> Vec<Vec<u8>>,
    /// Must recognise the answer by its content: other programs use these ports too.
    parse: fn(&[u8], Ipv4Addr) -> Option<Hello>,
}

fn protocols() -> impl Iterator<Item = &'static Protocol> {
    makers::ALL
        .iter()
        .chain(pro::ALL)
        .chain([&mdns::MDNS, &ssdp::SSDP])
}

fn tidy(s: &str) -> Option<String> {
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let s: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// In the form the kernel's ARP table uses.
fn mac(s: &str) -> Option<String> {
    let hex: String = s.chars().filter(char::is_ascii_hexdigit).collect();
    let other = s
        .trim_matches(['\0', ' '])
        .chars()
        .any(|c| !c.is_ascii_hexdigit() && !matches!(c, ':' | '-'));
    if hex.len() != 12 || other || hex.bytes().all(|b| b == b'0') {
        return None;
    }
    let pairs: Vec<&str> = (0..6).filter_map(|i| hex.get(i * 2..i * 2 + 2)).collect();
    Some(pairs.join(":").to_ascii_lowercase())
}

pub type Found = BTreeMap<Ipv4Addr, Vec<Hello>>;

pub fn merge(into: &mut Found, more: Found) {
    for (ip, hellos) in more {
        let known = into.entry(ip).or_default();
        for h in hellos {
            match known.iter_mut().find(|k| k.protocol == h.protocol) {
                Some(k) => k.complete(h),
                None => known.push(h),
            }
        }
    }
}

/// Ask everyone on the networks of `local`, our own addresses, or else each of `hosts`.
/// Also returns what could not be asked.
pub async fn everyone(local: &[Ipv4Addr], window: Duration) -> (Found, Vec<String>) {
    search(local, &[], window).await
}

pub async fn each(hosts: &[Ipv4Addr], window: Duration) -> Found {
    if hosts.is_empty() {
        return Found::new();
    }
    // Trouble with a port was reported when everyone was asked.
    search(&[], hosts, window).await.0
}

async fn search(local: &[Ipv4Addr], hosts: &[Ipv4Addr], window: Duration) -> (Found, Vec<String>) {
    let asked = protocols().filter(|p| p.direct || hosts.is_empty());
    let answers = join_all(asked.map(|p| async move { (p, ask(p, local, hosts, window).await) }));
    let (mut found, mut trouble) = (Found::new(), Vec::new());
    for (p, answer) in answers.await {
        match answer {
            Ok(f) => merge(&mut found, f),
            Err(e) => trouble.push(format!(
                "some cameras may be missed: {} discovery needs UDP port {}: {e}",
                p.name,
                p.listen.unwrap_or(0)
            )),
        }
    }
    (found, trouble)
}

fn socket(ip: Ipv4Addr, port: u16) -> Result<Socket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Transport::UDP))?;
    sock.set_nonblocking(true)?;
    sock.set_broadcast(true)?;
    sock.set_multicast_ttl_v4(1)?;
    sock.set_multicast_loop_v4(false)?;
    let _ = sock.set_recv_buffer_size(1 << 20);
    sock.bind(&SocketAddr::from((ip, port)).into())?;
    Ok(sock)
}

async fn ask(
    p: &Protocol,
    local: &[Ipv4Addr],
    hosts: &[Ipv4Addr],
    window: Duration,
) -> Result<Found> {
    // One socket for answers and for asking hosts directly.
    let common = socket(Ipv4Addr::UNSPECIFIED, p.listen.unwrap_or(0))?;
    for ip in local {
        if let Some(group) = &p.group {
            let _ = common.join_multicast_v4(group, ip);
        }
    }
    let common = UdpSocket::from_std(common.into())?;
    // Linux sends broadcasts out of the interface that holds the socket's own address.
    let mut senders = Vec::new();
    for ip in local {
        if let Ok(s) = socket(*ip, 0) {
            let _ = s.set_multicast_if_v4(ip);
            senders.push(UdpSocket::from_std(s.into())?);
        }
    }
    let deadline = Instant::now() + window;
    let send = async {
        // UDP gets lost: say everything twice.
        for _ in 0..2 {
            for q in (p.questions)() {
                for &port in p.ports {
                    for s in &senders {
                        if let Some(group) = p.group {
                            let _ = s.send_to(&q, (group, port)).await;
                        }
                        if p.broadcast {
                            let _ = s.send_to(&q, (Ipv4Addr::BROADCAST, port)).await;
                        }
                    }
                    for chunk in hosts.chunks(64) {
                        for ip in chunk {
                            let _ = common.send_to(&q, (*ip, port)).await;
                        }
                        sleep(Duration::from_millis(5)).await;
                    }
                }
            }
            sleep(Duration::from_millis(400)).await;
        }
        std::future::pending::<()>().await;
    };
    let receive = join_all(
        senders
            .iter()
            .chain([&common])
            .map(|s| listen(s, p, deadline)),
    );
    let mut found = Found::new();
    tokio::select! {
        all = receive => all.into_iter().for_each(|f| merge(&mut found, f)),
        () = send => unreachable!("send never finishes"),
    }
    Ok(found)
}

async fn listen(sock: &UdpSocket, p: &Protocol, deadline: Instant) -> Found {
    let mut found = Found::new();
    let mut buf = vec![0u8; 65535];
    while found.len() < MAX_ANSWERS {
        match timeout_at(deadline, sock.recv_from(&mut buf)).await {
            Err(_) => break,
            // An ICMP error from one host is no reason to stop, but don't spin on it.
            Ok(Err(_)) => sleep(Duration::from_millis(1)).await,
            Ok(Ok((n, from))) => {
                if let IpAddr::V4(ip) = from.ip()
                    && let Some(h) = (p.parse)(&buf[..n], ip)
                {
                    merge(&mut found, Found::from([(ip, vec![h])]));
                }
            }
        }
    }
    found
}

/// Everything any protocol makes of a datagram, for fuzzing.
#[cfg(fuzzing)]
pub fn parse_any(data: &[u8], from: Ipv4Addr) -> Vec<Hello> {
    protocols().filter_map(|p| (p.parse)(data, from)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 7);

    #[test]
    fn no_protocol_takes_a_question_or_junk_for_an_answer() {
        for p in protocols() {
            for asker in protocols() {
                for q in (asker.questions)() {
                    assert_eq!((p.parse)(&q, FROM), None, "{} read {}", p.name, asker.name);
                }
            }
            for junk in [&b""[..], b"\0", b"{}", &[0xff; 400], &[0; 400]] {
                assert_eq!((p.parse)(junk, FROM), None, "{}", p.name);
            }
        }
    }

    #[test]
    fn makers_are_in_the_table() {
        let t = crate::vendor::table();
        for v in makers::VENDORS.iter().chain(pro::VENDORS) {
            assert!(t.iter().any(|t| t.id == *v), "{v}");
        }
    }

    #[test]
    fn mac_addresses() {
        assert_eq!(
            mac("F0-A7-31-00-00-01").as_deref(),
            Some("f0:a7:31:00:00:01")
        );
        assert_eq!(
            mac("f0a731000001\0\0").as_deref(),
            Some("f0:a7:31:00:00:01")
        );
        for bad in [
            "",
            "00:00:00:00:00:00",
            "f0:a7:31:00:00",
            "face value 0000000",
            "é0a731000001",
        ] {
            assert_eq!(mac(bad), None, "{bad}");
        }
    }
}
