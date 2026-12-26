//! Interfaces, the neighbour table and TCP port checks. No privileges needed.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::time::Duration;

use futures::StreamExt;
use ipnet::Ipv4Net;
use nix::ifaddrs::getifaddrs;
use nix::net::if_::InterfaceFlags;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio::time::{sleep, timeout};

/// The largest network scanned without being asked twice, and how much of a larger one is
/// scanned at a time: more would overflow the neighbour table.
pub const MAX_PREFIX: u8 = 20;
pub const MAX_HOSTS: usize = 1 << (32 - MAX_PREFIX);
/// Connections being opened at once.
pub const SLOTS: usize = 256;
const CONNECT: Duration = Duration::from_millis(1500);

/// How long a scan takes if hardly anything answers: `near` are neighbours, `far` behind a router.
pub fn estimate(near: usize, far: usize, ports: usize) -> Duration {
    // Every port of a far host is tried, and silence takes the full wait.
    let tries = far.saturating_mul(ports).div_ceil(SLOTS);
    let blocks = (near + far).div_ceil(MAX_HOSTS);
    CONNECT * u32::try_from(tries).unwrap_or(u32::MAX)
        + NEAR_BLOCK * u32::try_from(near.div_ceil(MAX_HOSTS)).unwrap_or(u32::MAX)
        + Duration::from_secs(5) * u32::try_from(blocks).unwrap_or(u32::MAX)
}
/// Measured time to sweep `MAX_HOSTS` neighbours, most of them absent: the kernel keeps no more
/// than about a thousand open questions.
const NEAR_BLOCK: Duration = Duration::from_secs(70);

#[derive(Debug, Clone, PartialEq)]
pub struct Interface {
    pub name: String,
    pub ip: Ipv4Addr,
    pub net: Ipv4Net,
}

/// Interfaces to scan: the named ones, or every one that isn't a container bridge or VPN.
pub fn interfaces(only: &[String]) -> std::io::Result<Vec<Interface>> {
    const VIRTUAL: [&str; 8] = [
        "docker", "br-", "veth", "virbr", "vnet", "cni", "podman", "tap",
    ];
    let skip = InterfaceFlags::IFF_LOOPBACK | InterfaceFlags::IFF_POINTOPOINT;
    let mut out = Vec::new();
    for a in getifaddrs()? {
        let wanted = if only.is_empty() {
            !a.flags.intersects(skip) && !VIRTUAL.iter().any(|v| a.interface_name.starts_with(v))
        } else {
            only.contains(&a.interface_name)
        };
        let v4 = |s: Option<nix::sys::socket::SockaddrStorage>| {
            s.and_then(|s| s.as_sockaddr_in().map(nix::sys::socket::SockaddrIn::ip))
        };
        if !wanted || !a.flags.contains(InterfaceFlags::IFF_UP) {
            continue;
        }
        if let (Some(ip), Some(mask)) = (v4(a.address), v4(a.netmask))
            && let Ok(net) = Ipv4Net::with_netmask(ip, mask)
        {
            out.push(Interface {
                name: a.interface_name,
                ip,
                net: net.trunc(),
            });
        }
    }
    Ok(out)
}

pub fn own_addresses() -> Vec<Ipv4Addr> {
    getifaddrs()
        .map(|all| {
            all.filter_map(|a| {
                a.address?
                    .as_sockaddr_in()
                    .map(nix::sys::socket::SockaddrIn::ip)
            })
            .collect()
        })
        .unwrap_or_default()
}

/// Private and link-local only, and never a cloud metadata service.
pub fn may_scan(ip: Ipv4Addr) -> bool {
    (ip.is_private() || ip.is_link_local()) && ip != Ipv4Addr::new(169, 254, 169, 254)
}

/// Resolved entries of the kernel's ARP table.
pub fn neighbours() -> BTreeMap<Ipv4Addr, String> {
    parse_arp(&std::fs::read_to_string("/proc/net/arp").unwrap_or_default())
}

pub fn parse_arp(table: &str) -> BTreeMap<Ipv4Addr, String> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (ip, flags, mac) = (f.first()?, f.get(2)?, f.get(3)?);
            (*flags != "0x0" && *mac != "00:00:00:00:00:00")
                .then(|| Some((ip.parse().ok()?, (*mac).to_owned())))?
        })
        .collect()
}

/// Make the kernel ARP for every address by sending each one a datagram, then
/// read what it learned. Finds hosts that answer nothing else.
pub async fn sweep(hosts: &[Ipv4Addr]) -> std::io::Result<BTreeMap<Ipv4Addr, String>> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let mut found = BTreeMap::new();
    let read = |found: &mut BTreeMap<_, _>| found.extend(neighbours());
    for chunk in hosts.chunks(256) {
        for ip in chunk {
            // send_to waits for buffer space; ENOBUFS means the table is full for now. It
            // empties within seconds.
            for _ in 0..100 {
                match sock.send_to(&[0], (*ip, 9)).await {
                    Err(e) if e.kind() != ErrorKind::HostUnreachable => {
                        sleep(Duration::from_millis(50)).await;
                    }
                    _ => break,
                }
            }
        }
        sleep(Duration::from_millis(400)).await;
        read(&mut found);
    }
    // The kernel repeats an unanswered request after one and two seconds.
    sleep(Duration::from_millis(1800)).await;
    read(&mut found);
    found.retain(|ip, _| hosts.binary_search(ip).is_ok());
    Ok(found)
}

pub async fn open_ports(ip: Ipv4Addr, ports: &[u16], slots: &Semaphore) -> Vec<u16> {
    let tries = ports.iter().map(|&p| async move {
        let _slot = slots.acquire().await.ok()?;
        // Long enough for one lost SYN to be repeated.
        let c = timeout(CONNECT, TcpStream::connect((ip, p))).await;
        matches!(c, Ok(Ok(_))).then_some(p)
    });
    futures::future::join_all(tries)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Every open port, or those found within a minute: a firewall that drops
/// packets makes each closed port wait. Empty for hosts with too many, which
/// are servers or decoys.
pub async fn all_open_ports(ip: Ipv4Addr, sweeps: &Semaphore) -> Vec<u16> {
    const AT_ONCE: usize = 200;
    const TOO_MANY: usize = 32;
    let Ok(_slot) = sweeps.acquire().await else {
        return vec![];
    };
    // Printers put whatever arrives on 9100 to 9107 on paper.
    let ports = (1..=9099).chain(9108..=65535);
    let slots = Semaphore::new(AT_ONCE);
    let mut open: Vec<u16> = futures::stream::iter(ports)
        .map(|p| {
            let slots = &slots;
            async move { open_ports(ip, &[p], slots).await }
        })
        .buffer_unordered(AT_ONCE)
        .take_until(sleep(Duration::from_secs(60)))
        .flat_map(futures::stream::iter)
        .take(TOO_MANY + 1)
        .collect()
        .await;
    open.sort_unstable();
    if open.len() > TOO_MANY { vec![] } else { open }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arp_table_skips_unresolved() {
        let t = parse_arp(
            "IP address HW type Flags HW address Mask Device\n\
             10.0.0.5 0x1 0x2 aa:bb:cc:dd:ee:ff * eth0\n\
             10.0.0.6 0x1 0x0 00:00:00:00:00:00 * eth0\njunk\n",
        );
        assert_eq!(t.len(), 1);
        assert_eq!(t[&Ipv4Addr::new(10, 0, 0, 5)], "aa:bb:cc:dd:ee:ff");
    }

    #[test]
    fn only_private_addresses() {
        for (ip, ok) in [
            ("192.168.1.2", true),
            ("169.254.3.4", true),
            ("8.8.8.8", false),
            ("127.0.0.1", false),
            ("169.254.169.254", false),
            ("0.0.0.0", false),
        ] {
            assert_eq!(may_scan(ip.parse().unwrap()), ok, "{ip}");
        }
    }
}
