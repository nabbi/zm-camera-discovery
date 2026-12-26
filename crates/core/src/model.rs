//! What a scan reports.

use std::collections::BTreeSet;
use std::fmt;
use std::net::Ipv4Addr;

use serde::Serialize;

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Credentials({:?}, ***)", self.username)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Started {
        networks: Vec<String>,
    },
    Warning {
        message: String,
    },
    Camera(Box<Report>),
    Finished {
        hosts: usize,
        cameras: usize,
        elapsed_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Nothing about the host suggests a camera.
    #[default]
    None,
    /// Only the MAC address says so.
    Possible,
    /// An RTSP server of unknown make, or a camera's web page or web API.
    Likely,
    /// It spoke a camera protocol.
    Confirmed,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub ip: Option<Ipv4Addr>,
    pub mac: Option<String>,
    pub mac_vendor: Option<String>,
    pub confidence: Confidence,
    /// Id in vendors.toml, set only when the camera itself confirmed it.
    pub vendor: Option<String>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub name: Option<String>,
    pub ptz: bool,
    /// It answered discovery, but its address is on a network this machine isn't on. One of the
    /// two has to change before the camera can be used.
    pub wrong_subnet: bool,
    /// False: it has not been set up yet and does nothing until it is.
    pub activated: Option<bool>,
    pub onvif_url: Option<String>,
    pub protocols: BTreeSet<&'static str>,
    pub open_ports: Vec<u16>,
    pub streams: Vec<Stream>,
    pub login: Login,
    /// ZoneMinder monitors that already use this address.
    pub monitors: Vec<Monitor>,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Monitor {
    pub id: u32,
    pub name: String,
}

/// URLs never contain a login.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Stream {
    pub url: String,
    pub name: Option<String>,
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    /// The camera described this stream to us.
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    /// No stream or ONVIF page got far enough to tell.
    #[default]
    Unknown,
    /// Video or details came without one.
    NotNeeded,
    /// One is needed; see the note for why none was sent.
    NotTried,
    Accepted,
    Rejected,
}

/// Where a login came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginSource {
    /// The maker's published one.
    Factory,
    /// Given for this scan.
    Supplied,
    /// Stored in ZoneMinder for a monitor on this address.
    Zoneminder,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Login {
    pub state: LoginState,
    /// The last login sent. None: none was.
    pub source: Option<LoginSource>,
    /// The accepted login is the maker's factory one and should be changed.
    pub factory_default: bool,
    pub username: Option<String>,
    /// Filled in only when the scan was asked to show passwords, and never with one from ZoneMinder.
    pub password: Option<String>,
    /// Logins sent and refused during this scan.
    pub failed_attempts: u8,
    pub note: Option<String>,
}
