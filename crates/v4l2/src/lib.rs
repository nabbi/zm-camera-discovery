//! Asks a video device what it is and what it can send. Never starts the camera or changes a
//! setting, so it is safe while something else is using it.
//!
//! The only unsafe code of the project is here. The structs are those of linux/videodev2.h.

use std::fs::OpenOptions;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use nix::errno::Errno;

#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    pub name: String,
    pub driver: String,
    pub formats: Vec<Format>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    /// Such as MJPG, YUYV or H264.
    pub fourcc: String,
    pub sizes: Vec<Size>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    /// The fastest it offers at this size.
    pub fps: Option<f64>,
}

const CAPTURE: u32 = 0x1;
const CAPTURE_MPLANE: u32 = 0x1000;
const DEVICE_CAPS: u32 = 0x8000_0000;
const BUF_CAPTURE: u32 = 1;
const BUF_CAPTURE_MPLANE: u32 = 9;
/// Type of a frame size or interval: one value. Otherwise it is a range.
const DISCRETE: u32 = 1;
/// More than any real camera has, in case a driver never says it is done.
const MAX_ENTRIES: u32 = 256;

#[repr(C)]
#[derive(Default)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Default)]
struct FmtDesc {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Default)]
struct FrameSize {
    index: u32,
    pixel_format: u32,
    kind: u32,
    /// Discrete: width, height. Range: min, max and step of the width, then of the height.
    size: [u32; 6],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Default)]
struct FrameInterval {
    index: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    kind: u32,
    /// Seconds per frame as numerator, denominator. Range: min, max and step.
    interval: [u32; 6],
    reserved: [u32; 2],
}

// The size is part of the request number, so a wrong one is refused rather than overrun.
const _: () = assert!(size_of::<Capability>() == 104);
const _: () = assert!(size_of::<FmtDesc>() == 64);
const _: () = assert!(size_of::<FrameSize>() == 44);
const _: () = assert!(size_of::<FrameInterval>() == 52);

mod request {
    use super::{Capability, FmtDesc, FrameInterval, FrameSize};
    nix::ioctl_read!(capability, b'V', 0, Capability);
    nix::ioctl_readwrite!(format, b'V', 2, FmtDesc);
    nix::ioctl_readwrite!(size, b'V', 74, FrameSize);
    nix::ioctl_readwrite!(interval, b'V', 75, FrameInterval);
}

type Request<T> = unsafe fn(RawFd, *mut T) -> nix::Result<i32>;

fn ask<T>(fd: RawFd, request: Request<T>, about: &mut T) -> nix::Result<()> {
    loop {
        // SAFETY: private to this file and only called with the requests above, whose struct is
        // T, laid out as the kernel's. `about` outlives the call.
        match unsafe { request(fd, about) } {
            Err(Errno::EINTR) => {}
            r => return r.map(drop),
        }
    }
}

/// Everything a numbered list has. Drivers end it with an error.
fn list<T>(fd: RawFd, request: Request<T>, entry: impl Fn(u32) -> T) -> Vec<T> {
    (0..MAX_ENTRIES)
        .map_while(|n| {
            let mut e = entry(n);
            ask(fd, request, &mut e).ok().map(|()| e)
        })
        .collect()
}

fn text(raw: &[u8]) -> String {
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim().to_owned()
}

fn fourcc(code: u32) -> String {
    // The top bit marks big-endian variants.
    text(&(code & 0x7fff_ffff).to_le_bytes())
}

fn fps(fd: RawFd, pixel_format: u32, width: u32, height: u32) -> Option<f64> {
    let all = list(fd, request::interval, |index| FrameInterval {
        index,
        pixel_format,
        width,
        height,
        ..Default::default()
    });
    // In a range the shortest interval comes first, so these two are right for both kinds.
    all.iter()
        .filter(|i| i.interval[0] > 0 && i.interval[1] > 0)
        .map(|i| f64::from(i.interval[1]) / f64::from(i.interval[0]))
        .reduce(f64::max)
}

fn sizes(fd: RawFd, pixel_format: u32) -> Vec<Size> {
    let mut out: Vec<Size> = Vec::new();
    for index in 0..MAX_ENTRIES {
        let mut s = FrameSize {
            index,
            pixel_format,
            ..Default::default()
        };
        if ask(fd, request::size, &mut s).is_err() {
            break;
        }
        let one = s.kind == DISCRETE;
        // Of a range, only the largest.
        let (width, height) = if one {
            (s.size[0], s.size[1])
        } else {
            (s.size[1], s.size[4])
        };
        // Some cameras list a size twice.
        if !out.iter().any(|o| (o.width, o.height) == (width, height)) {
            let fps = fps(fd, pixel_format, width, height);
            out.push(Size { width, height, fps });
        }
        if !one {
            break;
        }
    }
    out
}

/// None: it doesn't send video. Cameras often have a second device that only sends metadata.
pub fn query(device: &Path) -> io::Result<Option<Camera>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(device)?;
    let fd = file.as_raw_fd();
    let mut c = Capability::default();
    ask(fd, request::capability, &mut c)?;
    let caps = if c.capabilities & DEVICE_CAPS == 0 {
        c.capabilities
    } else {
        c.device_caps
    };
    let kind = match () {
        () if caps & CAPTURE != 0 => BUF_CAPTURE,
        () if caps & CAPTURE_MPLANE != 0 => BUF_CAPTURE_MPLANE,
        () => return Ok(None),
    };
    let formats = list(fd, request::format, |index| FmtDesc {
        index,
        kind,
        ..Default::default()
    });
    Ok(Some(Camera {
        name: text(&c.card),
        driver: text(&c.driver),
        formats: formats
            .iter()
            .map(|f| Format {
                fourcc: fourcc(f.pixelformat),
                sizes: sizes(fd, f.pixelformat),
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_kernels_text() {
        assert_eq!(text(b"PC-LM1E Camera\0junk"), "PC-LM1E Camera");
        assert_eq!(text(b"full"), "full");
        assert_eq!(fourcc(u32::from_le_bytes(*b"YUYV")), "YUYV");
        assert_eq!(fourcc(u32::from_le_bytes(*b"Y16 ") | 1 << 31), "Y16");
    }

    #[test]
    fn refuses_what_is_not_a_video_device() {
        assert!(query(Path::new("/dev/null")).is_err());
        assert!(query(Path::new("/nowhere/video0")).is_err());
    }
}
