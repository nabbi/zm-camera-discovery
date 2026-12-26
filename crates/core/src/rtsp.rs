//! Just enough RTSP to ask a camera what it streams.

use std::net::Ipv4Addr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::digest::Challenge;
use crate::model::Credentials;

const MAX_ANSWER: usize = 64 * 1024;
const WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct Answer {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.all(name).next()
    }

    fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        self.headers
            .iter()
            .filter(move |(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn challenge(&self) -> Option<Challenge> {
        Challenge::choose(self.all("www-authenticate"))
    }

    /// Codec of the first video track, if there is one.
    pub fn video(&self) -> Option<Option<String>> {
        let section = self.body.split("m=video").nth(1)?;
        let section = section.split("\nm=").next().unwrap_or(section);
        Some(section.lines().find_map(|l| {
            let map = l.trim().strip_prefix("a=rtpmap:")?.split_once(' ')?.1;
            Some(map.split('/').next()?.to_ascii_uppercase())
        }))
    }
}

struct Conn {
    tcp: TcpStream,
    seq: u32,
}

impl Conn {
    async fn open(ip: Ipv4Addr, port: u16) -> Option<Self> {
        let tcp = timeout(WAIT, TcpStream::connect((ip, port)))
            .await
            .ok()?
            .ok()?;
        Some(Self { tcp, seq: 0 })
    }

    async fn ask(&mut self, method: &str, url: &str, auth: Option<String>) -> Option<Answer> {
        self.seq += 1;
        let auth = auth
            .map(|a| format!("Authorization: {a}\r\n"))
            .unwrap_or_default();
        let msg = format!(
            "{method} {url} RTSP/1.0\r\nCSeq: {}\r\nUser-Agent: zm-discover\r\n\
             Accept: application/sdp\r\n{auth}\r\n",
            self.seq
        );
        timeout(WAIT, async {
            self.tcp.write_all(msg.as_bytes()).await.ok()?;
            let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
            loop {
                if let Some(a) = parse(&buf)? {
                    return Some(a);
                }
                let n = self.tcp.read(&mut chunk).await.ok()?;
                if n == 0 || buf.len() + n > MAX_ANSWER {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .ok()?
    }
}

/// None: not RTSP. Some(None): incomplete.
#[allow(clippy::option_option)]
pub fn parse(buf: &[u8]) -> Option<Option<Answer>> {
    let magic = b"RTSP/1.";
    let n = buf.len().min(magic.len());
    if buf[..n] != magic[..n] {
        return None;
    }
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Some(None);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.lines();
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len = headers.iter().find(|(k, _)| k == "content-length");
    let len: usize = len.and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    if len > MAX_ANSWER {
        return None;
    }
    let Some(body) = buf.get(end + 4..end + 4 + len) else {
        return Some(None);
    };
    Some(Some(Answer {
        status,
        headers,
        body: String::from_utf8_lossy(body).into_owned(),
    }))
}

/// Does an RTSP server answer here?
pub async fn options(ip: Ipv4Addr, port: u16) -> Option<Answer> {
    let url = format!("rtsp://{ip}:{port}/");
    Conn::open(ip, port).await?.ask("OPTIONS", &url, None).await
}

/// DESCRIBE without a login.
pub async fn describe(ip: Ipv4Addr, port: u16, path: &str) -> Option<Answer> {
    let url = format!("rtsp://{ip}:{port}{path}");
    Conn::open(ip, port)
        .await?
        .ask("DESCRIBE", &url, None)
        .await
}

pub enum Attempt {
    /// The server didn't ask for a login, so none was sent.
    NotSent(Option<Answer>),
    /// A login was sent, once. None: no usable answer came back.
    Sent(Option<Answer>),
}

/// DESCRIBE with a login. It is sent at most once, whatever happens.
pub async fn describe_as(ip: Ipv4Addr, port: u16, path: &str, creds: &Credentials) -> Attempt {
    let url = format!("rtsp://{ip}:{port}{path}");
    let Some(mut conn) = Conn::open(ip, port).await else {
        return Attempt::NotSent(None);
    };
    let first = conn.ask("DESCRIBE", &url, None).await;
    let Some(ch) = first
        .as_ref()
        .filter(|a| a.status == 401)
        .and_then(Answer::challenge)
    else {
        return Attempt::NotSent(first);
    };
    let auth = ch.answer(creds, "DESCRIBE", &url);
    Attempt::Sent(conn.ask("DESCRIBE", &url, Some(auth)).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whole_partial_and_foreign_answers() {
        let sdp = "v=0\r\nm=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H265/90000\r\n";
        let msg = format!(
            "RTSP/1.0 200 OK\r\nServer: x\r\nContent-Length: {}\r\n\r\n{sdp}",
            sdp.len()
        );
        let a = parse(msg.as_bytes()).unwrap().unwrap();
        assert_eq!((a.status, a.header("server")), (200, Some("x")));
        assert_eq!(a.video(), Some(Some("H265".into())));
        assert!(parse(&msg.as_bytes()[..60]).unwrap().is_none());
        assert!(parse(b"HTTP/1.1 400 Bad").is_none());
        assert!(parse(b"RTSP/1.0 200 OK\r\nContent-Length: 99999999\r\n\r\n").is_none());
    }
}
