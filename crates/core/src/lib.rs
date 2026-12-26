//! Find cameras on local networks and USB, and work out how to use them.
//!
//! [`Scanner::scan`] sends [`Event`]s as it goes. No privileges are needed.

#![forbid(unsafe_code)]

mod baichuan;
mod digest;
mod hello;
mod host;
mod http;
mod known;
mod ledger;
pub mod model;
mod net;
pub mod onvif;
mod rtsp;
mod scan;
mod usb;
mod vendor;
#[cfg(feature = "zoneminder")]
mod zoneminder;

pub use ledger::{Ledger, MAX_FAILED};
pub use model::{Credentials, Event, Report};
pub use scan::{Config, Error, Scanner};

/// Parsers of untrusted input, for the fuzz targets in /fuzz.
#[cfg(fuzzing)]
pub mod fuzzing {
    pub use crate::digest::Challenge;
    pub use crate::hello::{description, parse_any};
    pub use crate::http::Page;
    pub use crate::net::parse_arp;
    pub use crate::rtsp::parse as parse_rtsp;
    pub use crate::vendor::{MacRegistry, Vendor, by_mac, by_words, table};
    #[cfg(feature = "zoneminder")]
    pub use crate::zoneminder::{Row, build, names, parse_conf};
}
