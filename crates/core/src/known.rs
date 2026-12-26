//! Cameras that are already in use.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use crate::model::{Credentials, Monitor};

/// What ZoneMinder knows about one address.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub monitors: Vec<Monitor>,
    pub stream_login: Option<Credentials>,
    pub onvif_login: Option<Credentials>,
    pub ports: Vec<u16>,
    /// RTSP port and path. Paths that seem to hold a password are left out.
    pub streams: Vec<(u16, String)>,
}

#[derive(Debug, Default)]
pub struct Inventory {
    pub hosts: BTreeMap<Ipv4Addr, Known>,
    /// Video devices of this machine that monitors use, as ZoneMinder has them.
    pub devices: Vec<(String, Monitor)>,
    /// Why factory logins must stay off everywhere.
    pub blocked: Option<String>,
    #[cfg_attr(not(feature = "zoneminder"), allow(dead_code))]
    pub warnings: Vec<String>,
}
