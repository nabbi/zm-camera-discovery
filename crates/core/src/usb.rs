//! Cameras plugged into this machine by USB.
//!
//! sysfs says which video devices are on USB and what they are called. The device itself says
//! whether it sends video, because most cameras come with a second one that doesn't.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::model::{Confidence, Login, LoginState, Monitor, Report, Usb, UsbFormat, UsbSize};

type Query = fn(&Path) -> io::Result<Option<zmcd_v4l2::Camera>>;

/// The cameras, and what went wrong. Blocks.
pub fn find(monitors: &[(String, Monitor)]) -> (Vec<Report>, Vec<String>) {
    find_in(
        Path::new("/sys/class/video4linux"),
        Path::new("/dev"),
        monitors,
        zmcd_v4l2::query,
    )
}

/// What the camera's maker wrote into it.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone)]
struct Label {
    id: String,
    manufacturer: Option<String>,
    product: Option<String>,
    serial: Option<String>,
}

struct Node {
    number: u32,
    /// Position among the video devices of the same part of the camera.
    index: u32,
    name: Option<String>,
    port: String,
    label: Label,
}

fn attribute(dir: &Path, name: &str) -> Option<String> {
    let raw = fs::read(dir.join(name)).ok()?;
    let text = String::from_utf8_lossy(&raw).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn node(link: &Path) -> Option<Node> {
    let number = link.file_name()?.to_str()?.strip_prefix("video")?;
    let dir = fs::canonicalize(link).ok()?;
    // The nearest one is the camera; hubs come after it.
    let usb = dir.ancestors().find(|d| d.join("idVendor").exists())?;
    let get = |name| attribute(usb, name);
    Some(Node {
        number: number.parse().ok()?,
        index: attribute(&dir, "index")
            .and_then(|i| i.parse().ok())
            .unwrap_or(0),
        name: attribute(&dir, "name"),
        port: usb.file_name()?.to_str()?.to_owned(),
        label: Label {
            id: format!("{}:{}", get("idVendor")?, get("idProduct")?),
            manufacturer: get("manufacturer"),
            product: get("product"),
            serial: get("serial"),
        },
    })
}

/// The only device paths ZoneMinder takes. It rules out /dev/v4l/by-path, which has colons.
fn zoneminder_takes(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_/.-".contains(c))
}

/// Names made from the camera's label, by the device they lead to.
fn stable_paths(dev: &Path) -> BTreeMap<PathBuf, String> {
    let links = fs::read_dir(dev.join("v4l/by-id")).into_iter().flatten();
    links
        .filter_map(|l| {
            let link = l.ok()?.path();
            let name = link.to_str().filter(|p| zoneminder_takes(p))?.to_owned();
            Some((fs::canonicalize(link).ok()?, name))
        })
        .collect()
}

fn find_in(
    sys: &Path,
    dev: &Path,
    monitors: &[(String, Monitor)],
    query: Query,
) -> (Vec<Report>, Vec<String>) {
    let entries = match fs::read_dir(sys) {
        Ok(e) => e,
        // No video driver is loaded, so there is no camera.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (vec![], vec![]),
        Err(e) => return (vec![], vec![format!("can't look for USB cameras: {e}")]),
    };
    let mut nodes: Vec<Node> = entries.filter_map(|e| node(&e.ok()?.path())).collect();
    nodes.sort_unstable_by_key(|n| n.number);
    let stable = stable_paths(dev);
    let (mut reports, mut warnings) = (Vec::new(), Vec::new());
    for n in &nodes {
        let path = dev.join(format!("video{}", n.number));
        let camera = match query(&path) {
            Ok(Some(c)) => Some(c),
            Ok(None) => continue,
            // Can't tell what it is, but the first one is nearly always the video.
            Err(_) if n.index > 0 => continue,
            Err(e) => {
                let hint = if e.kind() == io::ErrorKind::PermissionDenied {
                    ". Its user must be in the group that owns it, usually \"video\""
                } else {
                    ""
                };
                warnings.push(format!("can't open {}: {e}{hint}", path.display()));
                None
            }
        };
        let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        // Two cameras with the same label fight over one name, so it may lead to either.
        let twin = nodes.iter().any(|o| o.port != n.port && o.label == n.label);
        reports.push(report(
            n,
            &path,
            stable.get(&real).filter(|_| !twin).cloned(),
            camera,
            monitors
                .iter()
                .filter(|(d, _)| fs::canonicalize(d).is_ok_and(|d| d == real))
                .map(|(_, m)| m.clone())
                .collect(),
        ));
    }
    (reports, warnings)
}

fn report(
    n: &Node,
    path: &Path,
    stable_path: Option<String>,
    camera: Option<zmcd_v4l2::Camera>,
    monitors: Vec<Monitor>,
) -> Report {
    let mut r = Report {
        manufacturer: n.label.manufacturer.clone(),
        model: n.label.product.clone().or_else(|| n.name.clone()),
        serial: n.label.serial.clone(),
        name: n.name.clone(),
        confidence: Confidence::Likely,
        monitors,
        evidence: vec![format!("USB video device {}", n.label.id)],
        ..Report::default()
    };
    let mut formats = Vec::new();
    if let Some(c) = camera {
        r.confidence = Confidence::Confirmed;
        r.protocols.insert("v4l2");
        r.evidence
            .push(format!("sends video, by its driver {}", c.driver));
        r.login = Login {
            state: LoginState::NotNeeded,
            ..Login::default()
        };
        if !c.name.is_empty() {
            r.name = Some(c.name);
        }
        formats = c
            .formats
            .into_iter()
            .map(|f| UsbFormat {
                fourcc: f.fourcc,
                sizes: f
                    .sizes
                    .into_iter()
                    .map(|s| UsbSize {
                        width: s.width,
                        height: s.height,
                        fps: s.fps,
                    })
                    .collect(),
            })
            .collect();
    }
    r.usb = Some(Usb {
        device: path.display().to_string(),
        stable_path,
        id: n.label.id.clone(),
        port: n.port.clone(),
        formats,
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A sysfs and a /dev of our own.
    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("zmcd-usb-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("class")).unwrap();
            fs::create_dir_all(dir.join("dev/v4l/by-id")).unwrap();
            // canonicalize() is used on what we compare with.
            Self(fs::canonicalize(dir).unwrap())
        }

        fn video(&self, parent: &str, number: u32, index: u32) {
            let dir = self
                .0
                .join(format!("devices/{parent}/x:1.0/video4linux/video{number}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("index"), format!("{index}\n")).unwrap();
            fs::write(dir.join("name"), "Cam: Cam\n").unwrap();
            symlink(&dir, self.0.join(format!("class/video{number}"))).unwrap();
            fs::write(self.0.join(format!("dev/video{number}")), "").unwrap();
        }

        fn label(&self, usb: &str, fields: &[(&str, &str)]) {
            let dir = self.0.join("devices").join(usb);
            fs::create_dir_all(&dir).unwrap();
            for (k, v) in fields {
                fs::write(dir.join(k), format!("{v}\n")).unwrap();
            }
        }

        fn by_id(&self, name: &str, number: u32) {
            let link = self.0.join("dev/v4l/by-id").join(name);
            symlink(format!("../../video{number}"), link).unwrap();
        }

        fn find(&self, m: &[(String, Monitor)], query: Query) -> (Vec<Report>, Vec<String>) {
            find_in(&self.0.join("class"), &self.0.join("dev"), m, query)
        }

        fn dev(&self, name: &str) -> String {
            self.0.join("dev").join(name).display().to_string()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const CAM: [(&str, &str); 4] = [
        ("idVendor", "0458"),
        ("idProduct", "6006"),
        ("manufacturer", "Maker"),
        ("product", "Cam"),
    ];
    const HUB: [(&str, &str); 2] = [("idVendor", "1d6b"), ("idProduct", "0002")];

    /// Even numbers send video, as with most webcams.
    fn even(p: &Path) -> io::Result<Option<zmcd_v4l2::Camera>> {
        let n = p.to_str().unwrap().bytes().last().unwrap();
        Ok(n.is_multiple_of(2).then(|| zmcd_v4l2::Camera {
            name: "Cam: Cam".into(),
            driver: "uvcvideo".into(),
            formats: vec![],
        }))
    }

    fn denied(_: &Path) -> io::Result<Option<zmcd_v4l2::Camera>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    #[test]
    fn one_camera_with_a_metadata_device_is_listed_once() {
        let f = Fake::new("one");
        f.label("pci/usb3", &HUB);
        f.label("pci/usb3/3-4", &CAM);
        f.video("pci/usb3/3-4", 0, 0);
        f.video("pci/usb3/3-4", 1, 1);
        f.by_id("usb-Maker_Cam-video-index0", 0);
        // A capture card, which isn't on USB.
        f.video("pci/card", 2, 0);
        let monitor = |id| Monitor {
            id,
            name: "Desk".into(),
        };
        let known = [
            (f.dev("v4l/by-id/usb-Maker_Cam-video-index0"), monitor(1)),
            (f.dev("video0"), monitor(2)),
            (f.dev("video1"), monitor(3)),
            (f.dev("video9"), monitor(4)),
        ];
        let (found, warnings) = f.find(&known, even);
        assert_eq!((found.len(), warnings.len()), (1, 0));
        let r = &found[0];
        assert_eq!(r.confidence, Confidence::Confirmed);
        assert_eq!(r.manufacturer.as_deref(), Some("Maker"));
        let ids: Vec<u32> = r.monitors.iter().map(|m| m.id).collect();
        assert_eq!(ids, [1, 2]);
        let u = r.usb.as_ref().unwrap();
        assert_eq!((u.id.as_str(), u.port.as_str()), ("0458:6006", "3-4"));
        assert_eq!(u.device, f.dev("video0"));
        assert_eq!(
            u.stable_path,
            Some(f.dev("v4l/by-id/usb-Maker_Cam-video-index0"))
        );
    }

    #[test]
    fn identical_cameras_get_no_stable_path() {
        let f = Fake::new("twins");
        for (port, n) in [("usb3/3-1", 0), ("usb3/3-2", 2)] {
            f.label(port, &CAM);
            f.video(port, n, 0);
        }
        f.by_id("usb-Maker_Cam-video-index0", 2);
        let (found, _) = f.find(&[], even);
        assert_eq!(found.len(), 2);
        assert!(
            found
                .iter()
                .all(|r| r.usb.as_ref().unwrap().stable_path.is_none())
        );
    }

    #[test]
    fn paths_zoneminder_refuses_are_not_offered() {
        let f = Fake::new("odd");
        f.label("usb3/3-1", &CAM);
        f.video("usb3/3-1", 0, 0);
        f.by_id("usb-Maker:Cam-video-index0", 0);
        assert!(
            f.find(&[], even).0[0]
                .usb
                .as_ref()
                .unwrap()
                .stable_path
                .is_none()
        );
    }

    #[test]
    fn a_camera_we_may_not_open_is_likely_with_one_warning() {
        let f = Fake::new("denied");
        f.label("usb3/3-1", &CAM);
        f.video("usb3/3-1", 0, 0);
        f.video("usb3/3-1", 1, 1);
        let (found, warnings) = f.find(&[], denied);
        assert_eq!((found.len(), warnings.len()), (1, 1));
        assert_eq!(found[0].confidence, Confidence::Likely);
        assert!(warnings[0].contains("video0") && warnings[0].contains("group"));
    }

    #[test]
    fn no_video_driver_is_no_problem() {
        let (found, warnings) = find_in(Path::new("/nowhere"), Path::new("/dev"), &[], even);
        assert!(found.is_empty() && warnings.is_empty());
    }
}
