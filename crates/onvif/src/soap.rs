//! SOAP envelopes, WS-Security, and lookups that ignore namespace prefixes.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use roxmltree::{Document, Node};
use sha1::{Digest, Sha1};

use crate::{Credentials, Error};

pub const SOAP12: &str = "http://www.w3.org/2003/05/soap-envelope";
pub const SOAP11: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const WSSE: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd";
const WSU: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd";
const PROFILE: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0";
const BASE64: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0";

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn security(creds: &Credentials, created: &str, nonce: &[u8]) -> String {
    let mut sha = Sha1::new();
    sha.update(nonce);
    sha.update(created.as_bytes());
    sha.update(creds.password.as_bytes());
    format!(
        "<w:Security s:mustUnderstand=\"1\" xmlns:w=\"{WSSE}\" xmlns:u=\"{WSU}\"><w:UsernameToken>\
         <w:Username>{}</w:Username>\
         <w:Password Type=\"{PROFILE}#PasswordDigest\">{}</w:Password>\
         <w:Nonce EncodingType=\"{BASE64}#Base64Binary\">{}</w:Nonce>\
         <u:Created>{created}</u:Created></w:UsernameToken></w:Security>",
        escape(&creds.username),
        B64.encode(sha.finalize()),
        B64.encode(nonce),
    )
}

pub fn envelope(header: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><s:Envelope xmlns:s=\"{SOAP12}\">\
         <s:Header>{header}</s:Header><s:Body>{body}</s:Body></s:Envelope>"
    )
}

pub fn find<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

pub fn text(node: Node, name: &str) -> Option<String> {
    find(node, name)?
        .text()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

/// The SOAP document if it holds a `<want>` element; the fault as an error if not.
pub fn check<'a>(status: u16, xml: &'a str, want: &str) -> Result<Document<'a>, Error> {
    if status == 401 || status == 403 {
        return Err(Error::Auth);
    }
    // roxmltree refuses DTDs, so there is no entity expansion to worry about.
    let doc =
        Document::parse(xml.trim_start_matches('\u{feff}').trim()).map_err(|_| Error::NotOnvif)?;
    if doc.root_element().tag_name().name() != "Envelope" {
        return Err(Error::NotOnvif);
    }
    if find(doc.root(), want).is_some() {
        return Ok(doc);
    }
    let Some(fault) = find(doc.root(), "Fault") else {
        return Err(Error::NotOnvif);
    };
    let words: Vec<&str> = fault
        .descendants()
        .filter_map(|n| n.text())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    let words = words.join(" ");
    let lower = words.to_lowercase();
    if [
        "notauthorized",
        "not authorized",
        "unauthorized",
        "failedauthentication",
        "authority failure",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return Err(Error::Auth);
    }
    Err(Error::Fault(words.chars().take(200).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_digest_matches_the_onvif_guide() {
        // ONVIF Application Programmer's Guide, 6.1.1.3
        let creds = Credentials {
            username: "user".into(),
            password: "userpassword".into(),
        };
        let nonce = B64.decode("LKqI6G/AikKCQrN0zqZFlg==").unwrap();
        assert!(
            security(&creds, "2010-09-16T07:50:45Z", &nonce)
                .contains("tuOSpGlFlIXsozq4HFNeeGeFLEI=")
        );
    }

    #[test]
    fn auth_fault_dtd_and_html() {
        let f = envelope(
            "",
            "<s:Fault><s:Value>ter:NotAuthorized</s:Value></s:Fault>",
        );
        assert!(matches!(check(400, &f, "X"), Err(Error::Auth)));
        assert!(matches!(
            check(200, "<html></html>", "X"),
            Err(Error::NotOnvif)
        ));
        let bomb = "<!DOCTYPE a [<!ENTITY b \"c\">]><Envelope><X>&b;</X></Envelope>";
        assert!(matches!(check(200, bomb, "X"), Err(Error::NotOnvif)));
    }
}
