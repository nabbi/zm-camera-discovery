//! The makers' own protocols, written from descriptions of what goes over the wire.
//! docs/discovery-research.md says where each comes from.

use std::net::Ipv4Addr;

use roxmltree::Document;
use serde_json::{Value, json};

use super::{Hello, Protocol, mac, tidy};

const SADP: Protocol = Protocol {
    name: "sadp",
    ports: &[37020],
    group: Some(Ipv4Addr::new(239, 255, 255, 250)),
    broadcast: true,
    // Some cameras are said to ignore this. It costs little.
    direct: true,
    listen: Some(37020),
    questions: || vec![sadp_question()],
    parse: sadp,
};

const DHIP: Protocol = Protocol {
    name: "dhip",
    ports: &[37810],
    group: Some(Ipv4Addr::new(239, 255, 255, 251)),
    broadcast: true,
    direct: true,
    listen: Some(37810),
    questions: || vec![dhip_question()],
    parse: dhip,
};

/// Dahua before DHIP.
const DAHUA: Protocol = Protocol {
    name: "dahua",
    ports: &[5050],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(5050),
    questions: || {
        let mut q = vec![0; 32];
        (q[0], q[1], q[3], q[16]) = (0xa3, 1, 1, 2);
        vec![q]
    },
    parse: dahua,
};

const REOLINK: Protocol = Protocol {
    name: "reolink",
    ports: &[2000],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(3000),
    questions: || vec![REOLINK_ECHO.to_vec()],
    parse: reolink,
};

const XMEYE: Protocol = Protocol {
    name: "xmeye",
    ports: &[34569],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(34569),
    questions: || {
        let mut q = vec![0; 20];
        (q[0], q[14], q[15]) = (0xff, 0xfa, 0x05);
        vec![q]
    },
    parse: xmeye,
};

const TPLINK: Protocol = Protocol {
    name: "tplink",
    ports: &[20002, 20004],
    group: None,
    broadcast: true,
    direct: true,
    listen: None,
    questions: || vec![tplink_question()],
    parse: tplink,
};

const KASA: Protocol = Protocol {
    name: "kasa",
    ports: &[9999],
    group: None,
    broadcast: true,
    direct: true,
    listen: None,
    questions: || vec![kasa_encode(br#"{"system":{"get_sysinfo":{}}}"#)],
    parse: kasa,
};

const HANWHA: Protocol = Protocol {
    name: "hanwha",
    ports: &[7701],
    group: None,
    broadcast: true,
    direct: false,
    listen: Some(7711),
    questions: || {
        // Older cameras know the first question, newer ones the second.
        let question = |kind: u8, len: usize| {
            let mut q = vec![0; len];
            q[0] = kind;
            if kind == 6 {
                // An id for this question, which the answer repeats.
                let _ = getrandom::fill(&mut q[1..18]);
            }
            q
        };
        vec![question(1, HANWHA_SHORT), question(6, HANWHA_LONG)]
    },
    parse: hanwha,
};

/// Cheap Wi-Fi cameras that talk peer to peer. Answering their answer would open a session,
/// so we don't.
const PPPP: Protocol = Protocol {
    name: "pppp",
    ports: &[32108],
    group: None,
    broadcast: true,
    direct: false,
    listen: None,
    questions: || vec![vec![0xf1, 0x30, 0, 0]],
    parse: pppp,
};

pub static ALL: &[Protocol] = &[
    SADP, DHIP, DAHUA, REOLINK, XMEYE, TPLINK, KASA, HANWHA, PPPP,
];

#[cfg(test)]
pub const VENDORS: &[&str] = &[
    "hikvision",
    "dahua",
    "reolink",
    "xiongmai",
    "tplink",
    "hanwha",
];

/// Text in a field of fixed size, filled up with zeros.
fn field(data: &[u8], at: usize, len: usize) -> Option<String> {
    let f = data.get(at..at + len)?;
    let end = f.iter().position(|b| *b == 0).unwrap_or(len);
    tidy(&String::from_utf8_lossy(&f[..end]))
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn port(v: Option<&Value>) -> Option<u16> {
    v?.as_u64()?.try_into().ok().filter(|p| *p != 0)
}

fn text(v: &Value, name: &str) -> Option<String> {
    tidy(v.get(name)?.as_str()?)
}

/// JSON, with whatever filler some makers put after it.
fn json(data: &[u8]) -> Option<Value> {
    let end = data.iter().rposition(|b| *b == b'}')? + 1;
    serde_json::from_slice(&data[..end]).ok()
}

fn camera(protocol: &'static str, vendor: &'static str) -> Hello {
    Hello {
        protocol,
        camera: true,
        vendor: Some(vendor),
        ..Hello::default()
    }
}

fn sadp_question() -> Vec<u8> {
    let mut r = [0u8; 16];
    let _ = getrandom::fill(&mut r);
    let h: String = r.iter().map(|b| format!("{b:02X}")).collect();
    let id = [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-");
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><Probe><Uuid>{id}</Uuid>\
         <Types>inquiry</Types></Probe>"
    )
    .into_bytes()
}

fn sadp(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    let text = String::from_utf8_lossy(data);
    let text = text.trim_matches(|c: char| c == '\0' || c == '\u{feff}' || c.is_whitespace());
    let doc = Document::parse(text).ok()?;
    let root = doc.root_element();
    // Our own question, or another scanner's, comes by here too.
    if root.tag_name().name() != "ProbeMatch" {
        return None;
    }
    let get = |name: &str| {
        let n = root.children().find(|n| n.tag_name().name() == name)?;
        tidy(n.text()?)
    };
    Some(Hello {
        model: get("DeviceDescription"),
        serial: get("DeviceSN"),
        firmware: get("SoftwareVersion"),
        mac: get("MAC").and_then(|m| mac(&m)),
        ports: get("HttpPort")
            .and_then(|p| p.parse().ok())
            .into_iter()
            .collect(),
        activated: get("Activated").and_then(|a| a.to_ascii_lowercase().parse().ok()),
        ..camera("sadp", "hikvision")
    })
}

const DHIP_HEADER: usize = 32;

fn dhip_question() -> Vec<u8> {
    let body = br#"{"method":"DHDiscover.search","params":{"mac":"","uni":1}}"#;
    let len = u32::try_from(body.len()).unwrap_or(0).to_le_bytes();
    let mut out = vec![0x20, 0, 0, 0];
    out.extend_from_slice(b"DHIP");
    out.extend_from_slice(&[0; 8]);
    for part in [&len, &[0; 4], &len, &[0; 4]] {
        out.extend_from_slice(part);
    }
    out.extend_from_slice(body);
    out
}

fn dhip(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    if data.get(4..8)? != b"DHIP" {
        return None;
    }
    let v = json(data.get(DHIP_HEADER..)?)?;
    let info = v.get("params")?.get("deviceInfo")?;
    info.as_object()?;
    Some(Hello {
        model: text(info, "DeviceType"),
        serial: text(info, "SerialNo"),
        firmware: text(info, "Version"),
        mac: text(&v, "mac").and_then(|m| mac(&m)),
        ports: port(info.get("HttpPort")).into_iter().collect(),
        ..camera("dhip", "dahua")
    })
}

/// A fixed part, then the MAC address and model, then lines like "SerialNo:...".
fn dahua(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    const FIXED: usize = 0x78;
    const MAC: usize = 17;
    if *data.first()? != 0xb3 || data.len() < FIXED {
        return None;
    }
    let second = usize::from(data[2]);
    let third = usize::from(word(data, 0x14)?);
    if FIXED + second + third != data.len() {
        return None;
    }
    let lines = String::from_utf8_lossy(&data[FIXED + second..]).into_owned();
    let model = second
        .checked_sub(MAC)
        .and_then(|len| field(data, FIXED + MAC, len));
    Some(Hello {
        model: model.or(field(data, 0x28, 16)),
        serial: lines
            .lines()
            .find_map(|l| tidy(l.strip_prefix("SerialNo:")?)),
        mac: field(data, FIXED, MAC.min(second)).and_then(|m| mac(&m)),
        ..camera("dahua", "dahua")
    })
}

const REOLINK_ECHO: [u8; 4] = [0xaa, 0xaa, 0, 0];

fn reolink(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    // The answer repeats the question at 104.
    if data.len() != 388 || data[104..108] != REOLINK_ECHO {
        return None;
    }
    Some(Hello {
        name: field(data, 132, 32),
        serial: field(data, 228, 32),
        mac: field(data, 164, 18).and_then(|m| mac(&m)),
        ..camera("reolink", "reolink")
    })
}

fn xmeye(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    const ANSWER: u16 = 1531;
    if *data.first()? != 0xff || word(data, 14)? != ANSWER {
        return None;
    }
    let v = json(data.get(20..)?)?;
    let info = v.get("NetWork.NetCommon")?;
    info.as_object()?;
    Some(Hello {
        name: text(info, "HostName"),
        serial: text(info, "SN"),
        firmware: text(info, "Version"),
        mac: text(info, "MAC").and_then(|m| mac(&m)),
        ports: port(info.get("HttpPort")).into_iter().collect(),
        ..camera("xmeye", "xiongmai")
    })
}

/// Devices encrypt part of their answer with the asker's key. We don't read that part, so
/// nobody has the private half of this one.
const TPLINK_KEY: &str = "\
-----BEGIN PUBLIC KEY-----\n\
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAtGOXsfDBvjcYOap3gIE7\n\
Iy3LJGMKjcdfIkETYVjGaNX0/uAbf20/vmHVSfOOpPMLlN8XD7tW3i2liE9GQmpR\n\
/5teCG6p5QcXItuItfDbiMT5lox6wZu6gdFBk5v5LXZRJgd9YD6kCNUJiFhyKtDA\n\
Q00oBGOMuXUvi00P6z12OVlrO5/G+Xhywie51d5FbwgPPyZ9WwwpF3J6S7pme/RF\n\
xwFSgevfErCCKTnl7PTnFzvCTF5ZPkYsv1BUzwZ427SMY4CB5XVmRlkTYgmzqvaB\n\
FhouKeASRhCHboPE694436+iQ7fkq/TXdVwnY6/RAS2XLKHDYgv1Yip9HCBj35a8\n\
ZQIDAQAB\n\
-----END PUBLIC KEY-----\n\
";

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    })
}

fn tplink_question() -> Vec<u8> {
    let body = json!({"params": {"rsa_key": TPLINK_KEY}}).to_string();
    let mut q = vec![2, 0, 0, 1]; // version, type, probe
    q.extend(u16::try_from(body.len()).unwrap_or(0).to_be_bytes());
    q.extend([17, 0]); // flags, filler
    let mut id = [0; 4];
    let _ = getrandom::fill(&mut id);
    q.extend(id);
    // The checksum is taken with this in its place.
    q.extend(0x5a6b_7c8d_u32.to_be_bytes());
    q.extend(body.bytes());
    let crc = crc32(&q).to_be_bytes();
    q[12..16].copy_from_slice(&crc);
    q
}

/// Plugs and lamps answer the same question. Doorbells count as cameras.
fn tplink_camera(kind: &str) -> bool {
    kind.contains("IPCAMERA") || kind.contains("DOORBELL")
}

fn tplink(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    if *data.first()? != 2 {
        return None;
    }
    let v = json(data.get(16..)?)?;
    let info = v.get("result")?;
    if !tplink_camera(info.get("device_type")?.as_str()?) {
        return None;
    }
    Some(Hello {
        model: text(info, "device_model"),
        firmware: text(info, "firmware_version"),
        name: text(info, "device_name"),
        mac: text(info, "mac").and_then(|m| mac(&m)),
        activated: info
            .get("factory_default")
            .and_then(Value::as_bool)
            .map(|new| !new),
        ..camera("tplink", "tplink")
    })
}

fn kasa_encode(plain: &[u8]) -> Vec<u8> {
    let mut key = 171;
    let step = |b: &u8| {
        key ^= b;
        key
    };
    plain.iter().map(step).collect()
}

fn kasa(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    let mut key = 171;
    let plain: Vec<u8> = data
        .iter()
        .map(|b| {
            let out = key ^ b;
            key = *b;
            out
        })
        .collect();
    let v = json(&plain)?;
    let info = v.get("system")?.get("get_sysinfo")?;
    // Cameras nest it once more.
    let info = info.get("system").unwrap_or(info);
    let kind = info.get("mic_type").filter(|k| k.is_string());
    if !tplink_camera(kind.or(info.get("type"))?.as_str()?) {
        return None;
    }
    Some(Hello {
        model: text(info, "model"),
        firmware: text(info, "sw_ver"),
        name: text(info, "alias"),
        mac: text(info, "mac").and_then(|m| mac(&m)),
        ..camera("kasa", "tplink")
    })
}

const HANWHA_SHORT: usize = 262;
const HANWHA_LONG: usize = 334;

fn hanwha(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    let long = match data.first()? {
        11 if data.len() >= HANWHA_SHORT => false,
        12 if data.len() >= HANWHA_LONG => true,
        _ => return None,
    };
    // Speakers, door controllers and the like are 4 and up.
    if long && data[325] > 3 {
        return None;
    }
    // Both must be there, or this isn't Hanwha's.
    let address = mac(&field(data, 19, 18)?)?;
    field(data, 37, 16)?.parse::<Ipv4Addr>().ok()?;
    let new_name = long.then(|| field(data, 293, 32)).flatten();
    Some(Hello {
        model: new_name.or(field(data, 109, 10)),
        mac: Some(address),
        ports: word(data, 120).filter(|p| *p != 0).into_iter().collect(),
        activated: long.then(|| data[333] != 1),
        ..camera("hanwha", "hanwha")
    })
}

fn pppp(data: &[u8], _: Ipv4Addr) -> Option<Hello> {
    // f1 41, length, then the id: letters, a number, letters.
    if data.get(..4)? != [0xf1, 0x41, 0, 20] || data.len() != 24 {
        return None;
    }
    let letters = |at: usize| {
        let len = data[at..at + 8].iter().take_while(|b| **b != 0).count();
        let id = &data[at..at + len];
        let ok = !id.is_empty() && id.iter().all(u8::is_ascii_alphanumeric);
        ok.then(|| String::from_utf8_lossy(id).into_owned())
    };
    let number = u32::from_be_bytes(data[12..16].try_into().ok()?);
    Some(Hello {
        protocol: "pppp",
        camera: true,
        serial: Some(format!("{}-{number:06}-{}", letters(4)?, letters(16)?)),
        ..Hello::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 7);

    fn put(data: &mut [u8], at: usize, text: &str) {
        data[at..at + text.len()].copy_from_slice(text.as_bytes());
    }

    #[test]
    fn hikvision() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<ProbeMatch><Uuid>1</Uuid><Types>inquiry</Types>\
            <DeviceDescription>DS-2CD2042WD-I</DeviceDescription><DeviceSN>DS-2CD2042WD-I2016</DeviceSN>\
            <HttpPort>8088</HttpPort><MAC>28-57-be-00-00-01</MAC><IPv4Address>192.168.1.64</IPv4Address>\
            <SoftwareVersion>V5.4.5build 170123</SoftwareVersion><Activated>false</Activated></ProbeMatch>\r\n";
        let h = sadp(xml.as_bytes(), FROM).unwrap();
        assert_eq!(h.model.as_deref(), Some("DS-2CD2042WD-I"));
        assert_eq!((h.ports, h.activated), (vec![8088], Some(false)));
        assert_eq!(h.mac.as_deref(), Some("28:57:be:00:00:01"));
    }

    #[test]
    fn dahua_new_and_old() {
        let mut m = dhip_question()[..DHIP_HEADER].to_vec();
        m.extend_from_slice(
            b"{\"mac\":\"9c:14:63:00:00:01\",\"params\":{\"deviceInfo\":{\"DeviceType\":\"IPC-HFW1230S\",\
              \"HttpPort\":80,\"SerialNo\":\"4M\",\"Version\":\"2.800\"}}}\n\0",
        );
        let h = dhip(&m, FROM).unwrap();
        assert_eq!(
            (h.vendor, h.model.as_deref(), h.ports),
            (Some("dahua"), Some("IPC-HFW1230S"), vec![80])
        );

        let mut m = vec![0; 0x78];
        m[0] = 0xb3;
        put(&mut m, 0x28, "IPC");
        let (second, third) = (
            "9c:14:63:00:00:01IPC-HF3100N",
            "SerialNo:1A2B\r\nIPv6Addr:x\r\n",
        );
        (m[2], m[0x14]) = (second.len() as u8, third.len() as u8);
        m.extend(second.bytes().chain(third.bytes()));
        let h = dahua(&m, FROM).unwrap();
        assert_eq!(
            (h.model.as_deref(), h.serial.as_deref()),
            (Some("IPC-HF3100N"), Some("1A2B"))
        );
        assert_eq!(h.mac.as_deref(), Some("9c:14:63:00:00:01"));
        m.pop();
        assert_eq!(dahua(&m, FROM), None, "wrong length");
    }

    #[test]
    fn reolink_answer() {
        let mut m = vec![0; 388];
        m[104..108].copy_from_slice(&REOLINK_ECHO);
        put(&mut m, 132, "Garage");
        put(&mut m, 164, "ec:71:db:00:00:01");
        put(&mut m, 228, "95270000YGAKNWKJ");
        let h = reolink(&m, FROM).unwrap();
        assert_eq!(
            (h.name.as_deref(), h.serial.as_deref()),
            (Some("Garage"), Some("95270000YGAKNWKJ"))
        );
        assert_eq!(h.mac.as_deref(), Some("ec:71:db:00:00:01"));
        assert_eq!(h.model, None, "a name isn't a model");
    }

    #[test]
    fn xmeye_answer() {
        let mut m = vec![0; 20];
        (m[0], m[14], m[15]) = (0xff, 0xfb, 0x05);
        m.extend_from_slice(
            b"{\"NetWork.NetCommon\":{\"HostIP\":\"0x0A01A8C0\",\"HostName\":\"LocalHost\",\"HttpPort\":80,\
              \"MAC\":\"00:12:16:00:00:01\",\"SN\":\"abc\",\"TCPPort\":34567},\"Ret\":100}\n\0",
        );
        let h = xmeye(&m, FROM).unwrap();
        assert_eq!(
            (h.vendor, h.serial.as_deref(), h.ports),
            (Some("xiongmai"), Some("abc"), vec![80])
        );
    }

    #[test]
    fn tplink_cameras_but_not_plugs() {
        let answer = |kind: &str| {
            let mut m = vec![2; 16];
            let body = json!({"error_code": 0, "result": {"device_model": "C100", "device_type": kind,
                "factory_default": false, "mac": "F0-A7-31-00-00-01"}});
            m.extend(body.to_string().bytes());
            tplink(&m, FROM)
        };
        let h = answer("SMART.IPCAMERA").unwrap();
        assert_eq!(
            (h.model.as_deref(), h.activated),
            (Some("C100"), Some(true))
        );
        assert_eq!(answer("SMART.TAPOPLUG"), None);

        let old = |sysinfo: Value| {
            let v = json!({"system": {"get_sysinfo": sysinfo}}).to_string();
            kasa(&kasa_encode(v.as_bytes()), FROM)
        };
        let cam = json!({"system": {"type": "IOT.IPCAMERA", "model": "EC60(US)"}});
        assert_eq!(old(cam).unwrap().model.as_deref(), Some("EC60(US)"));
        assert_eq!(
            old(json!({"mic_type": "IOT.SMARTPLUGSWITCH", "model": "HS100"})),
            None
        );
    }

    #[test]
    fn tplink_checksum() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let mut q = tplink_question();
        let sent = u32::from_be_bytes(q[12..16].try_into().unwrap());
        q[12..16].copy_from_slice(&0x5a6b_7c8d_u32.to_be_bytes());
        assert_eq!(crc32(&q), sent);
        assert_eq!(usize::from(u16::from_be_bytes([q[4], q[5]])), q.len() - 16);
        assert!(TPLINK_KEY.starts_with("-----BEGIN PUBLIC KEY-----\n"));
        assert!(TPLINK_KEY.ends_with("-----END PUBLIC KEY-----\n"));
    }

    #[test]
    fn hanwha_cameras_but_not_speakers() {
        let mut m = vec![0; HANWHA_LONG];
        m[0] = 12;
        put(&mut m, 19, "00:09:18:00:00:01");
        put(&mut m, 37, "192.168.1.100");
        put(&mut m, 109, "XNV-6080R");
        (m[120], m[333]) = (80, 1);
        let h = hanwha(&m, FROM).unwrap();
        assert_eq!(
            (h.model.as_deref(), h.ports, h.activated),
            (Some("XNV-6080R"), vec![80], Some(false))
        );
        m[0] = 11;
        assert_eq!(hanwha(&m[..HANWHA_SHORT], FROM).unwrap().activated, None);
        (m[0], m[325]) = (12, 5);
        assert_eq!(hanwha(&m, FROM), None);
    }

    #[test]
    fn pppp_answer() {
        let mut m = vec![0xf1, 0x41, 0, 20];
        m.extend(b"VSTC\0\0\0\0\0\x01\xe2\x40ABCDE\0\0\0");
        assert_eq!(
            pppp(&m, FROM).unwrap().serial.as_deref(),
            Some("VSTC-123456-ABCDE")
        );
        m[4] = 1;
        assert_eq!(pppp(&m, FROM), None);
    }
}
