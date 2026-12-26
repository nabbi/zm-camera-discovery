//! A small ONVIF client: enough to find a camera and learn its streams.
//!
//! It depends on nothing else in this workspace, and only
//! `zmcd-core/src/onvif/builtin.rs` uses it, so it can be replaced.

#![forbid(unsafe_code)]

mod client;
mod soap;
mod time;
pub mod wsd;

pub use client::{Client, Device, Info, Profile};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The camera wants a login, or refused the one it was given.
    #[error("not authorized")]
    Auth,
    #[error("not an ONVIF service")]
    NotOnvif,
    #[error("ONVIF fault: {0}")]
    Fault(String),
    #[error("{0}")]
    Io(String),
}

#[derive(Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

/// Parsers of untrusted input, for the fuzz targets in /fuzz.
#[cfg(fuzzing)]
pub mod fuzzing {
    pub use crate::client::{clock_offset, parse_profiles};
    pub use crate::soap::check;
}
