//! WS-Discovery: a multicast Probe on one interface, plus unicast Probes.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use roxmltree::Document;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::time::{Instant, sleep, timeout_at};
use url::Url;

use crate::Error;
use crate::soap::{SOAP11, SOAP12, text};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PORT: u16 = 3702;
const MAX_ANSWERS: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Match {
    /// Where the answer came from. A camera can advertise a stale address.
    pub ip: Option<IpAddr>,
    pub endpoint: String,
    pub types: Vec<String>,
    pub scopes: Vec<String>,
    /// Port and path of the device service.
    pub services: Vec<(u16, String)>,
}

impl Match {
    pub fn is_onvif(&self) -> bool {
        self.types.iter().any(|t| t == "NetworkVideoTransmitter")
            || self.scopes.iter().any(|s| s.starts_with("onvif://"))
    }

    pub fn scope(&self, key: &str) -> Option<String> {
        let prefix = format!("onvif://www.onvif.org/{key}/");
        let raw = self.scopes.iter().find_map(|s| s.strip_prefix(&prefix))?;
        Some(percent_decode(raw)).filter(|s| !s.is_empty())
    }
}

fn percent_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn probe(soap: &str, types: &str) -> String {
    let mut r = [0u8; 16];
    let _ = getrandom::fill(&mut r);
    r[6] = r[6] & 0x0f | 0x40;
    r[8] = r[8] & 0x3f | 0x80;
    let h: String = r.iter().map(|b| format!("{b:02x}")).collect();
    let id = format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><s:Envelope xmlns:s=\"{soap}\" \
         xmlns:a=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\" \
         xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\" \
         xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\"><s:Header>\
         <a:MessageID>urn:uuid:{id}</a:MessageID>\
         <a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To>\
         <a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action>\
         </s:Header><s:Body><d:Probe>{types}</d:Probe></s:Body></s:Envelope>"
    )
}

/// Both SOAP versions, and one Probe without a type for cameras that match types badly.
fn probes() -> [String; 3] {
    let nvt = "<d:Types>dn:NetworkVideoTransmitter</d:Types>";
    [probe(SOAP12, nvt), probe(SOAP11, nvt), probe(SOAP12, "")]
}

pub fn parse(xml: &str, from: IpAddr) -> Vec<Match> {
    let Ok(doc) = Document::parse(xml.trim_start_matches('\u{feff}').trim()) else {
        return vec![];
    };
    let words = |t: Option<String>| -> Vec<String> {
        t.map(|t| t.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    doc.descendants()
        .filter(|n| n.tag_name().name() == "ProbeMatch")
        .map(|n| Match {
            ip: Some(from),
            endpoint: text(n, "Address").unwrap_or_default(),
            types: words(text(n, "Types"))
                .iter()
                .map(|t| t.rsplit(':').next().unwrap_or(t).to_owned())
                .collect(),
            scopes: words(text(n, "Scopes")),
            services: words(text(n, "XAddrs"))
                .iter()
                .filter_map(|x| Url::parse(x).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https"))
                .filter_map(|u| Some((u.port_or_known_default()?, u.path().to_owned())))
                .collect(),
        })
        .collect()
}

/// Probe from the interface that holds `local`, and each of `unicast` directly.
pub async fn discover(
    local: Ipv4Addr,
    multicast: bool,
    unicast: &[Ipv4Addr],
    window: Duration,
) -> Result<Vec<Match>, Error> {
    let io = |e: std::io::Error| Error::Io(format!("WS-Discovery on {local}: {e}"));
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(io)?;
    sock.set_multicast_if_v4(&local).map_err(io)?;
    sock.set_multicast_ttl_v4(1).map_err(io)?;
    // Hundreds of cameras can answer within half a second.
    let _ = sock.set_recv_buffer_size(4 << 20);
    sock.bind(&SocketAddr::from((local, 0)).into())
        .map_err(io)?;
    sock.set_nonblocking(true).map_err(io)?;
    let sock = UdpSocket::from_std(sock.into()).map_err(io)?;

    let deadline = Instant::now() + window;
    let send = async {
        // UDP gets lost: say everything twice.
        for _ in 0..2 {
            for p in probes() {
                if multicast {
                    let _ = sock.send_to(p.as_bytes(), (GROUP, PORT)).await;
                }
                for chunk in unicast.chunks(64) {
                    for ip in chunk {
                        let _ = sock.send_to(p.as_bytes(), (*ip, PORT)).await;
                    }
                    sleep(Duration::from_millis(5)).await;
                }
                sleep(Duration::from_millis(60)).await;
            }
            sleep(Duration::from_millis(200)).await;
        }
        std::future::pending::<()>().await
    };
    let receive = async {
        let mut found: BTreeMap<(IpAddr, String), Match> = BTreeMap::new();
        let mut buf = vec![0u8; 65535];
        while found.len() < MAX_ANSWERS {
            match timeout_at(deadline, sock.recv_from(&mut buf)).await {
                Err(_) => break,
                // An ICMP error from one host is no reason to stop, but don't spin on it.
                Ok(Err(_)) => sleep(Duration::from_millis(1)).await,
                Ok(Ok((n, from))) => {
                    for m in parse(&String::from_utf8_lossy(&buf[..n]), from.ip()) {
                        found.entry((from.ip(), m.endpoint.clone())).or_insert(m);
                    }
                }
            }
        }
        found
            .into_values()
            .filter(Match::is_onvif)
            .collect::<Vec<_>>()
    };
    tokio::select! {
        found = receive => Ok(found),
        () = send => unreachable!("send never finishes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_answer_and_ignores_the_advertised_host() {
        let xml = r#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:x="a" xmlns:q="d"><e:Body>
          <q:ProbeMatches><q:ProbeMatch><x:EndpointReference><x:Address>urn:uuid:1</x:Address></x:EndpointReference>
          <q:Types>dn:NetworkVideoTransmitter tds:Device</q:Types>
          <q:Scopes>onvif://www.onvif.org/name/Front%20Door onvif://www.onvif.org/hardware/DS-2CD</q:Scopes>
          <q:XAddrs>http://192.168.0.64:8000/onvif/device_service http://[fe80::1]/onvif/device_service file:///etc</q:XAddrs>
          </q:ProbeMatch></q:ProbeMatches></e:Body></e:Envelope>"#;
        let from: IpAddr = "10.0.0.7".parse().unwrap();
        let m = &parse(xml, from)[0];
        assert_eq!(m.ip, Some(from));
        assert!(m.is_onvif());
        assert_eq!(m.scope("name").as_deref(), Some("Front Door"));
        assert_eq!(m.services[0], (8000, "/onvif/device_service".into()));
        assert_eq!(m.services.len(), 2);
        assert!(parse("junk", from).is_empty());
    }

    #[test]
    fn percent_decoding_survives_bad_input() {
        assert_eq!(percent_decode("a%20b%zz%4"), "a b%zz%4");
        assert_eq!(percent_decode("%é"), "%é");
    }
}
