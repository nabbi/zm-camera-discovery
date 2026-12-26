//! mDNS: only service types that mean a camera, or that name an RTSP port.

use std::net::Ipv4Addr;

use super::{Hello, Protocol, tidy};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// These say camera. Not whose: DoorBird uses Axis's too.
const CAMERAS: [&str; 3] = [
    "_axis-video._tcp.local",
    "_axis-nvr._tcp.local",
    "_arec._tcp.local",
];
/// HomeKit. The TXT record says what kind of device.
const HOMEKIT: &str = "_hap._tcp.local";
const HOMEKIT_CAMERAS: [&str; 2] = ["ci=17", "ci=18"];
const RTSP: &str = "_rtsp._tcp.local";

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

pub static MDNS: Protocol = Protocol {
    name: "mdns",
    ports: &[5353],
    group: Some(GROUP),
    broadcast: false,
    direct: true,
    // Asked from another port than 5353, hosts answer to that port.
    listen: None,
    questions: || vec![question()],
    parse,
};

fn question() -> Vec<u8> {
    let names: Vec<&str> = CAMERAS.into_iter().chain([HOMEKIT, RTSP]).collect();
    let mut q = vec![0, 0, 0, 0, 0, u8::try_from(names.len()).unwrap_or(0)];
    q.extend([0; 6]);
    for name in names {
        for label in name.split('.') {
            q.push(u8::try_from(label.len()).unwrap_or(0));
            q.extend(label.bytes());
        }
        // The top bit of the class asks for an answer to us alone.
        q.extend([0, 0, 12, 0x80, 1]);
    }
    q
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let part = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(part)
    }

    fn short(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    /// In lower case, with dots between the labels.
    fn name(&mut self) -> Option<String> {
        let (mut out, mut at, mut end) = (String::new(), self.at, None);
        // Pointers can form a loop. No honest name takes this many steps.
        for _ in 0..64 {
            let len = usize::from(*self.data.get(at)?);
            match len >> 6 {
                0 if len == 0 => {
                    self.at = end.unwrap_or(at + 1);
                    return Some(out.to_lowercase());
                }
                0 => {
                    let label = self.data.get(at + 1..at + 1 + len)?;
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(&String::from_utf8_lossy(label));
                    at += 1 + len;
                }
                3 => {
                    end.get_or_insert(at + 2);
                    at = (len & 0x3f) << 8 | usize::from(*self.data.get(at + 1)?);
                }
                _ => return None,
            }
        }
        None
    }
}

/// `kitchen._rtsp._tcp.local` is an instance of `_rtsp._tcp.local`.
fn is_instance(name: &str, service: &str) -> bool {
    name.strip_suffix(service).is_some_and(|n| n.ends_with('.'))
}

fn parse(data: &[u8], from: Ipv4Addr) -> Option<Hello> {
    let mut r = Reader { data, at: 0 };
    let head = r.take(12)?;
    let count = |i: usize| usize::from(u16::from_be_bytes([head[i], head[i + 1]]));
    if head[2] & 0x80 == 0 {
        return None;
    }
    for _ in 0..count(4) {
        r.name()?;
        r.take(4)?;
    }
    let mut h = Hello {
        protocol: "mdns",
        ..Hello::default()
    };
    let (mut useful, mut homekit) = (false, false);
    let mut addresses = Vec::new();
    for _ in 0..count(6) + count(8) + count(10) {
        // A record cut short ends the packet. What came before it still counts.
        let Some((name, kind, body)) = record(&mut r) else {
            break;
        };
        let bytes = r.data.get(body.clone()).unwrap_or_default();
        match kind {
            A => {
                addresses.extend(<[u8; 4]>::try_from(bytes).map(Ipv4Addr::from));
            }
            PTR if CAMERAS.contains(&name.as_str()) => (h.camera, useful) = (true, true),
            SRV if is_instance(&name, RTSP) => {
                useful = true;
                // Priority and weight come first.
                if let Some(p) = bytes.get(4..6) {
                    h.ports.push(u16::from_be_bytes([p[0], p[1]]));
                }
            }
            TXT if is_instance(&name, HOMEKIT) => {
                let entries = texts(bytes);
                if entries
                    .iter()
                    .any(|t| HOMEKIT_CAMERAS.contains(&t.as_str()))
                {
                    (h.camera, homekit, useful) = (true, true, true);
                    h.model = entries
                        .iter()
                        .find_map(|t| t.strip_prefix("md="))
                        .and_then(tidy);
                }
            }
            _ => {}
        }
    }
    if homekit {
        h.protocol = "homekit";
    }
    h.ports.truncate(8);
    // Some routers repeat the answers of other networks. Those aren't about the sender.
    let repeated = !addresses.is_empty() && !addresses.contains(&from);
    (useful && !repeated).then_some(h)
}

fn record(r: &mut Reader) -> Option<(String, u16, std::ops::Range<usize>)> {
    let name = r.name()?;
    let kind = r.short()?;
    r.take(6)?; // class and lifetime
    let len = usize::from(r.short()?);
    let start = r.at;
    r.take(len)?;
    Some((name, kind, start..r.at))
}

fn texts(mut b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    while let Some((&len, rest)) = b.split_first() {
        let Some(t) = rest.get(..usize::from(len)) else {
            break;
        };
        out.push(String::from_utf8_lossy(t).into_owned());
        b = &rest[t.len()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 7);

    fn labels(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for l in name.split('.') {
            out.push(l.len() as u8);
            out.extend(l.bytes());
        }
        out.push(0);
        out
    }

    fn packet(records: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (name, kind, body) in records {
            out.extend(labels(name));
            out.extend(kind.to_be_bytes());
            out.extend([0, 1, 0, 0, 0, 120]);
            out.extend((body.len() as u16).to_be_bytes());
            out.extend(body);
        }
        out
    }

    fn txt(entries: &[&str]) -> Vec<u8> {
        let one = |e: &&str| [vec![e.len() as u8], e.bytes().collect()].concat();
        entries.iter().flat_map(one).collect()
    }

    #[test]
    fn homekit_cameras_but_not_lamps() {
        let hap = |ci: &str| {
            let t = txt(&["md=Cam X", ci, "sf=0"]);
            parse(&packet(&[("Hall._hap._tcp.local", TXT, t)]), FROM)
        };
        let h = hap("ci=17").unwrap();
        assert_eq!((h.protocol, h.camera), ("homekit", true));
        assert_eq!(h.model.as_deref(), Some("Cam X"));
        assert_eq!(hap("ci=5"), None);
    }

    #[test]
    fn an_rtsp_service_is_only_a_port_to_try() {
        let mut srv = vec![0, 0, 0, 0, 0x21, 0x6a];
        srv.extend(labels("x.local"));
        let h = parse(&packet(&[("x._RTSP._tcp.local", SRV, srv)]), FROM).unwrap();
        assert_eq!((h.camera, h.ports), (false, vec![8554]));
    }

    #[test]
    fn answers_repeated_by_a_router_are_not_about_the_router() {
        let ptr = || {
            (
                "_axis-video._tcp.local",
                PTR,
                labels("a._axis-video._tcp.local"),
            )
        };
        let with = |ip: Ipv4Addr| {
            parse(
                &packet(&[ptr(), ("a.local", A, ip.octets().to_vec())]),
                FROM,
            )
        };
        assert!(with(FROM).unwrap().camera);
        assert_eq!(with(Ipv4Addr::new(10, 9, 9, 9)), None);
    }

    #[test]
    fn pointer_loops_end() {
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        p.extend([0xc0, 12, 0, 12]);
        assert_eq!(parse(&p, FROM), None);
    }
}
