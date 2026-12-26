//! The `Onvif` trait on top of the `zmcd-onvif` crate. Nothing else uses that crate.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use async_trait::async_trait;
use url::Url;
use zmcd_onvif::{Client, Error, wsd};

use super::{Announcement, Details, Onvif, OnvifError, Profile};
use crate::model::Credentials;

pub struct Builtin(Client);

impl Builtin {
    pub fn new(http: reqwest::Client) -> Self {
        Self(Client::new(http))
    }
}

impl From<Error> for OnvifError {
    fn from(e: Error) -> Self {
        match e {
            Error::Auth => Self::Auth,
            e => Self::Other(e.to_string()),
        }
    }
}

#[async_trait]
impl Onvif for Builtin {
    async fn discover(
        &self,
        local: Ipv4Addr,
        multicast: bool,
        unicast: &[Ipv4Addr],
        window: Duration,
    ) -> Result<Vec<Announcement>, OnvifError> {
        let found = wsd::discover(local, multicast, unicast, window).await?;
        Ok(found
            .into_iter()
            .map(|m| Announcement {
                ip: match m.ip {
                    Some(IpAddr::V4(ip)) => Some(ip),
                    _ => None,
                },
                name: m.scope("name"),
                hardware: m.scope("hardware"),
                services: m.services,
            })
            .collect())
    }

    async fn is_device(&self, service: &Url) -> bool {
        self.0.clock_offset(service).await.is_ok()
    }

    async fn inspect(
        &self,
        service: &Url,
        login: Option<&Credentials>,
    ) -> Result<Details, OnvifError> {
        // Digest logins carry a timestamp the camera checks against its own clock,
        // so a camera with the wrong time would refuse a correct password.
        let offset = match login {
            Some(_) => self.0.clock_offset(service).await.unwrap_or(0),
            None => 0,
        };
        let creds = login.map(|c| zmcd_onvif::Credentials {
            username: c.username.clone(),
            password: c.password.clone(),
        });
        let d = self.0.inspect(service, creds.as_ref(), offset).await?;
        Ok(Details {
            manufacturer: d.info.manufacturer,
            model: d.info.model,
            firmware: d.info.firmware,
            serial: d.info.serial,
            ptz: d.ptz,
            profiles: d
                .profiles
                .into_iter()
                .map(|p| Profile {
                    name: p.name,
                    codec: p.encoding,
                    width: p.width,
                    height: p.height,
                    fps: p.fps,
                    uri: p.uri,
                })
                .collect(),
        })
    }
}
