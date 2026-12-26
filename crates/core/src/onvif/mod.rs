//! The seam between discovery and whichever ONVIF client is in use.
//!
//! The rest of this crate knows only this trait. To change clients, write
//! another implementation beside `builtin.rs` and return it from `default`.

mod builtin;

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use url::Url;

use crate::model::Credentials;

/// A camera that answered WS-Discovery.
#[derive(Debug, Clone, Default)]
pub struct Announcement {
    pub ip: Option<Ipv4Addr>,
    /// Port and path of the device service.
    pub services: Vec<(u16, String)>,
    pub name: Option<String>,
    pub hardware: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub name: Option<String>,
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Details {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub ptz: bool,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, thiserror::Error)]
pub enum OnvifError {
    #[error("login needed or refused")]
    Auth,
    #[error("{0}")]
    Other(String),
}

#[async_trait]
pub trait Onvif: Send + Sync {
    /// WS-Discovery from the interface holding `local`: by multicast if asked,
    /// and to each address in `unicast`.
    async fn discover(
        &self,
        local: Ipv4Addr,
        multicast: bool,
        unicast: &[Ipv4Addr],
        window: Duration,
    ) -> Result<Vec<Announcement>, OnvifError>;

    /// Does an ONVIF device service answer here? Must not send a login.
    async fn is_device(&self, service: &Url) -> bool;

    /// Identity and streams. With a login, an implementation must stop at the
    /// first refusal: cameras lock accounts after a few.
    async fn inspect(
        &self,
        service: &Url,
        login: Option<&Credentials>,
    ) -> Result<Details, OnvifError>;
}

pub fn default(http: reqwest::Client) -> Arc<dyn Onvif> {
    Arc::new(builtin::Builtin::new(http))
}
