//! Protocols of makers of professional cameras, and two small ones like them, written from
//! descriptions of what goes over the wire. docs/discovery-research.md says where each comes from.

use std::net::Ipv4Addr;

use roxmltree::Document;

use super::{Hello, Protocol, mac, tidy};

const BOSCH: Protocol = Protocol {
    name: "bosch",
    // The first can't be changed, the second is what the group listens on.
    ports: &[1757, 1800],
    group: Some(Ipv4Addr::new(225, 86, 67, 83)),
    broadcast: true,
    direct: false,
    listen: Some(BOSCH_ANSWERS),
    questions: || {
        let mut q = BOSCH_MAGIC.to_vec();
        let mut id = [0; 4];
        let _ = getrandom::fill(&mut id);
        q.extend(id);
        q.extend([0, 0]);
        q.extend(BOSCH_ANSWERS.to_be_bytes());
        vec![q]
    },
    parse: bosch,
};

const UBIQUITI: Protocol = Protocol {
    name: "ubiquiti",
    ports: &[10001],
    group: Some(Ipv4Addr::new(233, 89, 188, 1)),
    broadcast: true,
    direct: true,
    listen: None,
    questions: || vec![vec![1, 0, 0, 0], vec![2, 8, 0, 0]],
    parse: ubiquiti,
};

const VIVOTEK: Protocol = Protocol {
    name: "vivotek",
    ports: &[10000],
    group: None,
    broadcast: true,
    direct: false,
    listen: None,
    questions: || {
        let mut q = vec![1];
        q.extend(VIVOTEK_MAGIC);
        vec![q]
    },
    parse: vivotek,
};

const FOSCAM: Protocol = Protocol {
    name: "foscam",
    ports: &[10000],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(10000),
    questions: || {
        let mut q = vec![0; FOSCAM_HEADER + 4];
        q[..4].copy_from_slice(FOSCAM_MAGIC);
        // The length of what follows the header, twice, and then that.
        (q[15], q[19], q[26]) = (4, 4, 1);
        vec![q]
    },
    parse: foscam,
};

const PANASONIC: Protocol = Protocol {
    name: "panasonic",
    ports: &[10670],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(10669),
    questions: || {
        let mut q = vec![0, 1, 0, 0, 0, PANASONIC_QUESTION, 0, 0, 0, 0, 0, 0];
        // The asker's MAC and IP addresses. Everyone's will do.
        q.extend([0xff; 10]);
        q.extend([0, 1, 0x20, 0x11, 0x1e, 0x11, 0x23, 0x1f, 0x1e, 0x19, 0x13]);
        q.extend([0, 0, 2]);
        q.resize(48, 0);
        q.extend([0xff, 0xff, 0, 0]);
        vec![q]
    },
    parse: panasonic,
};

/// Sony's older SNC cameras.
const SONY: Protocol = Protocol {
    name: "sony",
    ports: &[2380],
    group: None,
    broadcast: true,
    direct: false,
    listen: None,
    questions: || vec![b"\x02ENQ:allinfo\xff\x03".to_vec()],
    parse: sony,
};

const VSTARCAM: Protocol = Protocol {
    name: "vstarcam",
    ports: &[8600],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(8600),
    questions: || vec![vec![0x44, 0x48, 1, 1]],
    parse: vstarcam,
};

pub static ALL: &[Protocol] = &[BOSCH, UBIQUITI, VIVOTEK, FOSCAM, PANASONIC, SONY, VSTARCAM];

#[cfg(test)]
pub const VENDORS: &[&str] = &[
    "bosch",
    "ubiquiti",
    "vivotek",
    "foscam",
    "panasonic",
    "sony",
    "vstarcam",
];

/// Up to the first zero, if there is one.
fn text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    tidy(&String::from_utf8_lossy(&bytes[..end]))
}

fn field(data: &[u8], at: usize, len: usize) -> Option<String> {
    text(data.get(at..at + len)?)
}

fn mac_bytes(bytes: &[u8]) -> Option<String> {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    mac(&hex)
}

fn port(p: u16) -> Vec<u16> {
    (p != 0).then_some(p).into_iter().collect()
}

fn camera(protocol: &'static str, vendor: &'static str) -> Hello {
    Hello {
        protocol,
        camera: true,
        vendor: Some(vendor),
        ..Hello::default()
    }
}

const BOSCH_ANSWERS: u16 = 1758;
const BOSCH_MAGIC: [u8; 4] = [0x99, 0x39, 0xa4, 0x27];

/// Devices send a short answer and an XML one.
fn bosch(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    if data.len() == 32 && data[..4] == BOSCH_MAGIC && data[14] == 3 {
        return Some(Hello {
            mac: Some(mac_bytes(&data[8..14])?),
            ..camera("bosch", "bosch")
        });
    }
    let xml = String::from_utf8_lossy(data);
    let doc = Document::parse(xml.trim_matches(|c: char| c == '\0' || c.is_whitespace())).ok()?;
    let device = doc
        .root_element()
        .children()
        .find(|n| n.tag_name().name() == "device")?;
    let get = |name: &str| {
        let n = device.children().find(|n| n.tag_name().name() == name)?;
        tidy(n.text()?)
    };
    // The number says for whom Bosch made it, and is 00 for Bosch itself.
    let kind = get("deviceType")?;
    let brand = kind.strip_prefix("OEMExt")?.split(':').next()?;
    Some(Hello {
        vendor: (brand == "00").then_some("bosch"),
        model: get("friendlyName"),
        name: get("unitName"),
        mac: Some(mac(&get("physAddress")?)?),
        ports: get("HTTPPort")
            .and_then(|p| p.parse().ok())
            .map(port)
            .unwrap_or_default(),
        ..camera("bosch", "bosch")
    })
}

/// Access points, switches and consoles answer the same question.
fn ubiquiti_camera(model: &str) -> bool {
    let m = model.to_lowercase();
    let generation = m
        .strip_prefix('g')
        .and_then(|m| m.split(' ').next())
        .is_some_and(|n| matches!(n, "3" | "4" | "5" | "6"));
    generation
        || ["uvc", "aircam", "camera", "doorbell"]
            .iter()
            .any(|w| m.contains(w))
}

fn ubiquiti(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    let size = usize::from(u16::from_be_bytes([*data.get(2)?, *data.get(3)?]));
    if !matches!(data[..2], [1, 0] | [2, 6 | 9 | 11]) || size + 4 != data.len() {
        return None;
    }
    let mut h = camera("ubiquiti", "ubiquiti");
    let (mut models, mut version) = (Vec::new(), None);
    let mut rest = &data[4..];
    while let [kind, a, b, tail @ ..] = rest {
        let len = usize::from(u16::from_be_bytes([*a, *b]));
        let value = tail.get(..len)?;
        rest = &tail[len..];
        match kind {
            // The second kind has an IP address after it.
            1 | 2 if h.mac.is_none() => h.mac = value.get(..6).and_then(mac_bytes),
            3 => h.firmware = text(value),
            0x0b => h.name = text(value),
            0x0c | 0x14 | 0x15 => models.extend(text(value)),
            0x16 => version = text(value),
            _ => {}
        }
    }
    if !models.iter().any(|m| ubiquiti_camera(m)) {
        return None;
    }
    // One is often a short code. The longest says most.
    h.model = models.into_iter().max_by_key(String::len);
    h.firmware = version.or(h.firmware);
    Some(h)
}

const VIVOTEK_MAGIC: [u8; 4] = [0x4a, 0x5d, 0x8f, 0x1c];

fn vivotek(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    if data.get(1..5)? != VIVOTEK_MAGIC {
        return None;
    }
    let mut h = camera("vivotek", "vivotek");
    let mut rest = &data[5..];
    while let [kind, len, tail @ ..] = rest {
        // This one is a single byte, without a length.
        if *kind == 4 {
            rest = tail;
            continue;
        }
        let Some(value) = tail.get(..usize::from(*len)) else {
            break;
        };
        rest = &tail[value.len()..];
        match kind {
            2 => h.mac = mac_bytes(value),
            9 => h.model = text(value),
            _ => {}
        }
    }
    (h.mac.is_some() && h.model.is_some()).then_some(h)
}

const FOSCAM_MAGIC: &[u8; 4] = b"MO_I";
const FOSCAM_HEADER: usize = 23;

fn foscam(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    const ANSWER: u8 = 1;
    if data.len() < 87 || data[..4] != *FOSCAM_MAGIC || data[4] != ANSWER {
        return None;
    }
    let mut plain = data.to_vec();
    // The key comes with the answer.
    if data[6] != 0 {
        for (b, key) in plain[FOSCAM_HEADER..]
            .iter_mut()
            .zip(data[7..15].iter().cycle())
        {
            *b ^= key;
        }
    }
    let version: Vec<String> = plain[77..81].iter().map(ToString::to_string).collect();
    let serial = field(&plain, 23, 13)?;
    Some(Hello {
        // The serial number is the MAC address.
        mac: mac(&serial),
        serial: Some(serial),
        name: field(&plain, 36, 21),
        firmware: Some(version.join(".")),
        ports: port(u16::from_be_bytes([plain[85], plain[86]])),
        ..camera("foscam", "foscam")
    })
}

const PANASONIC_QUESTION: u8 = 13;

fn panasonic(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    const ANSWER: u8 = 14;
    const VALUES: usize = 53;
    if data.len() <= VALUES || data[..2] != [0, 1] || data[4..6] != [0, ANSWER] {
        return None;
    }
    let (mut model, mut short, mut address) = (None, None, false);
    let mut h = Hello {
        mac: Some(mac_bytes(&data[6..12])?),
        ..camera("panasonic", "panasonic")
    };
    let mut rest = &data[VALUES..];
    while let [k0, k1, l0, l1, tail @ ..] = rest {
        let Some(value) = tail.get(..usize::from(u16::from_be_bytes([*l0, *l1]))) else {
            break;
        };
        rest = &tail[value.len()..];
        match u16::from_be_bytes([*k0, *k1]) {
            0x20 => address = value.len() == 4,
            0x25 => {
                h.ports = <[u8; 2]>::try_from(value)
                    .map(|p| port(u16::from_be_bytes(p)))
                    .unwrap_or_default();
            }
            0xa7 => model = text(value),
            0xa8 => short = text(value),
            0xa9 => h.firmware = text(value),
            _ => {}
        }
    }
    h.model = model.or(short);
    (address && h.model.is_some()).then_some(h)
}

fn sony(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    let lines = data.strip_prefix(&[2])?.strip_suffix(&[3])?;
    let get = |name: &str| {
        lines.split(|b| *b == 0xff).find_map(|l| {
            let l = String::from_utf8_lossy(l);
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| tidy(v))?
        })
    };
    Some(Hello {
        model: Some(get("model")?),
        mac: Some(mac(&get("mac")?)?),
        serial: get("serial"),
        firmware: get("softversion"),
        ports: get("webport")
            .and_then(|p| p.parse().ok())
            .map(port)
            .unwrap_or_default(),
        ..camera("sony", "sony")
    })
}

fn vstarcam(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    if data.len() < 256 || data[..4] != [0x44, 0x48, 1, 8] {
        return None;
    }
    field(data, 4, 16)?.parse::<Ipv4Addr>().ok()?;
    Some(Hello {
        mac: mac_bytes(&data[84..90]),
        ports: port(u16::from_le_bytes([data[90], data[91]])),
        serial: field(data, 92, 32),
        name: field(data, 124, 32),
        firmware: field(data, 204, 32),
        ..camera("vstarcam", "vstarcam")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 7);
    const MAC: [u8; 6] = [0, 0x11, 0x22, 0x33, 0x44, 0x55];
    const MAC_TEXT: Option<&str> = Some("00:11:22:33:44:55");

    fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
        data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    #[test]
    fn bosch_short_and_xml() {
        let mut m = vec![0; 32];
        put(&mut m, 0, &BOSCH_MAGIC);
        put(&mut m, 8, &MAC);
        (m[14], m[15]) = (3, 0xff);
        assert_eq!(bosch(&m, FROM).unwrap().mac.as_deref(), MAC_TEXT);
        let xml = |brand: &str| {
            let x = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><root xmlns=\"OEMExt{brand}:device-1-0\"><device>\
                 <deviceType>OEMExt{brand}:device:deviceID0</deviceType><friendlyName>NBC-455</friendlyName>\
                 <unitName>Gate</unitName><physAddress>00-11-22-33-44-55</physAddress>\
                 <HTTPPort>80</HTTPPort></device></root>"
            );
            bosch(x.as_bytes(), FROM).unwrap()
        };
        let h = xml("00");
        assert_eq!(
            (h.vendor, h.model.as_deref(), h.name.as_deref()),
            (Some("bosch"), Some("NBC-455"), Some("Gate"))
        );
        assert_eq!((h.mac.as_deref(), h.ports), (MAC_TEXT, vec![80]));
        assert_eq!(xml("05").vendor, None);
        // Any UPnP description has a device too.
        let upnp = b"<root><device><deviceType>urn:x</deviceType></device></root>";
        assert_eq!(bosch(upnp, FROM), None);
    }

    #[test]
    fn ubiquiti_cameras_but_not_access_points() {
        let answer = |head: [u8; 2], model: &str| {
            let mut m = vec![head[0], head[1], 0, 0];
            for (kind, value) in [
                (1, &MAC[..]),
                (0x0b, b"Yard"),
                (0x15, model.as_bytes()),
                (0x16, b"4.63"),
            ] {
                m.extend([kind, 0, value.len() as u8]);
                m.extend(value);
            }
            m[3] = (m.len() - 4) as u8;
            ubiquiti(&m, FROM)
        };
        let h = answer([2, 6], "UVC G4 Pro").unwrap();
        assert_eq!(
            (h.model.as_deref(), h.name.as_deref()),
            (Some("UVC G4 Pro"), Some("Yard"))
        );
        assert_eq!(
            (h.mac.as_deref(), h.firmware.as_deref()),
            (MAC_TEXT, Some("4.63"))
        );
        assert!(answer([1, 0], "airCam").is_some());
        assert!(answer([2, 6], "G5 Bullet").is_some());
        for other in ["U6-Pro", "USW-24-PoE", "UDM-Pro", "UA-G2-Pro", "GBE"] {
            assert_eq!(answer([2, 6], other), None, "{other}");
        }
        assert_eq!(answer([2, 8], "UVC"), None, "a question");
    }

    #[test]
    fn vivotek_answer() {
        let mut m = vec![2];
        m.extend(VIVOTEK_MAGIC);
        m.extend(b"\x02\x06");
        m.extend(MAC);
        // Kind 4 has no length.
        m.extend(b"\x03\x04\xf0\0\x0a\0\x04\x1b\x06\x02\x50\0\x09\x07FD9187H");
        let h = vivotek(&m, FROM).unwrap();
        assert_eq!(
            (h.model.as_deref(), h.mac.as_deref()),
            (Some("FD9187H"), MAC_TEXT)
        );
        assert_eq!(vivotek(&m[..20], FROM), None);
    }

    #[test]
    fn foscam_plain_and_scrambled() {
        let mut m = vec![0; 87];
        put(&mut m, 0, b"MO_I\x01");
        put(&mut m, 23, b"001122334455\0Shed");
        put(&mut m, 77, &[11, 37, 2, 65]);
        put(&mut m, 85, &[0, 88]);
        let h = foscam(&m, FROM).unwrap();
        assert_eq!(
            (h.name.as_deref(), h.mac.as_deref()),
            (Some("Shed"), MAC_TEXT)
        );
        assert_eq!(
            (h.firmware.as_deref(), &h.ports[..]),
            (Some("11.37.2.65"), &[88][..])
        );
        m[6] = 1;
        put(&mut m, 7, b"Foscam_@");
        let key = b"Foscam_@".iter().cycle();
        for (b, k) in m[FOSCAM_HEADER..].iter_mut().zip(key) {
            *b ^= k;
        }
        assert_eq!(foscam(&m, FROM), Some(h));
    }

    #[test]
    fn panasonic_answer() {
        let q = &(PANASONIC.questions)()[0];
        assert_eq!(
            (q.len(), &q[34..38], &q[48..]),
            (52, &[0, 2, 0, 0][..], &[255, 255, 0, 0][..])
        );
        let mut m = vec![0; 53];
        put(&mut m, 0, &[0, 1, 1, 0x75, 0, 14]);
        put(&mut m, 6, &MAC);
        m.extend(b"\0\x01\0\x01\0\0\x20\0\x04\xf0\0\x0f\0\0\x25\0\x02\0\x50");
        assert_eq!(panasonic(&m, FROM), None, "no model");
        m.extend(b"\0\xa7\0\x10WV-S1131\0\0\0\0\0\0\0\0\0\xa9\0\x041.46\xff\xff");
        let h = panasonic(&m, FROM).unwrap();
        assert_eq!(
            (h.model.as_deref(), h.firmware.as_deref()),
            (Some("WV-S1131"), Some("1.46"))
        );
        assert_eq!((h.mac.as_deref(), h.ports), (MAC_TEXT, vec![80]));
    }

    #[test]
    fn sony_answer() {
        let m = b"\x02MAC:00-11-22-33-44-55\xffMODEL:SNC-CH140\xffSERIAL:123\xffIPADR:240.0.11.0\xffWEBPORT:80\xff\x03";
        let h = sony(m, FROM).unwrap();
        assert_eq!(
            (h.model.as_deref(), h.serial.as_deref()),
            (Some("SNC-CH140"), Some("123"))
        );
        assert_eq!((h.mac.as_deref(), h.ports), (MAC_TEXT, vec![80]));
        assert_eq!(sony(b"\x02MODEL:x\xff\x03", FROM), None);
    }

    #[test]
    fn vstarcam_answer() {
        let mut m = vec![0; 0x210];
        put(&mut m, 0, b"\x44\x48\x01\x08192.168.1.9");
        put(&mut m, 84, &MAC);
        put(&mut m, 90, &[0x90, 0x1f]);
        put(&mut m, 92, b"VSTB123456ABCDE");
        put(&mut m, 204, b"48.53.64.67");
        let h = vstarcam(&m, FROM).unwrap();
        assert_eq!(
            (h.serial.as_deref(), h.ports),
            (Some("VSTB123456ABCDE"), vec![8080])
        );
        assert_eq!(h.mac.as_deref(), MAC_TEXT);
        m[4] = b'x';
        assert_eq!(vstarcam(&m, FROM), None);
    }
}
