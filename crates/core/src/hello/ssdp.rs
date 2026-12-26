//! SSDP, the discovery of UPnP. Most hosts that answer are not cameras: their description says.

use std::net::Ipv4Addr;

use roxmltree::Document;
use url::{Host, Url};

use super::{Hello, Protocol, tidy};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

pub static SSDP: Protocol = Protocol {
    name: "ssdp",
    ports: &[1900],
    group: Some(GROUP),
    broadcast: false,
    direct: false,
    listen: None,
    questions: || {
        vec![
            b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
              MX: 1\r\nST: upnp:rootdevice\r\n\r\n"
                .to_vec(),
        ]
    },
    parse,
};

fn parse(data: &[u8], from: Ipv4Addr) -> Option<Hello> {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.lines();
    if !lines.next()?.starts_with("HTTP/1.1 200") {
        return None;
    }
    let location = lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("location").then(|| v.trim())
    })?;
    // Whoever answers chooses this address. Don't let it send us to anyone else.
    let url = Url::parse(location).ok()?;
    if url.host() != Some(Host::Ipv4(from)) || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(Hello {
        protocol: "ssdp",
        location: Some(url),
        ..Hello::default()
    })
}

/// Maker, model and serial number from a UPnP device description.
pub fn description(xml: &str) -> Option<[Option<String>; 3]> {
    let doc = Document::parse(xml.trim_start_matches('\u{feff}').trim()).ok()?;
    let device = doc.descendants().find(|n| n.has_tag_name_any("device"))?;
    let get = |name: &str| {
        tidy(
            device
                .children()
                .find(|n| n.has_tag_name_any(name))?
                .text()?,
        )
    };
    Some([get("manufacturer"), get("modelName"), get("serialNumber")])
}

trait AnyNamespace {
    fn has_tag_name_any(&self, name: &str) -> bool;
}

impl AnyNamespace for roxmltree::Node<'_, '_> {
    fn has_tag_name_any(&self, name: &str) -> bool {
        self.tag_name().name() == name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_only_the_host_that_answered() {
        let from = Ipv4Addr::new(10, 0, 0, 7);
        let answer = |l: &str| format!("HTTP/1.1 200 OK\r\nST: x\r\nLocation: {l}\r\n\r\n");
        let h = parse(answer("http://10.0.0.7:49152/d.xml").as_bytes(), from).unwrap();
        assert_eq!(h.location.unwrap().as_str(), "http://10.0.0.7:49152/d.xml");
        assert!(!h.camera);
        for bad in [
            "http://10.0.0.8/d.xml",
            "http://camera/d.xml",
            "file:///etc/passwd",
            "x",
        ] {
            assert_eq!(parse(answer(bad).as_bytes(), from), None, "{bad}");
        }
    }

    #[test]
    fn reads_a_description() {
        let xml = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device>
            <friendlyName>Hall</friendlyName><manufacturer>AXIS</manufacturer><modelName>P3245</modelName>
            <deviceList><device><manufacturer>x</manufacturer></device></deviceList></device></root>"#;
        let d = description(xml).unwrap();
        assert_eq!(d, [Some("AXIS".into()), Some("P3245".into()), None]);
        assert_eq!(description("junk"), None);
    }
}
