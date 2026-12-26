//! Remembers refused factory logins, so repeated scans can't add up to a
//! locked account. Each login is refused at most once per camera, and a camera
//! gets `MAX_FAILED` refusals in total, not per scan.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

pub const MAX_FAILED: u8 = 2;

#[derive(Clone)]
pub struct Ledger {
    path: PathBuf,
}

impl Ledger {
    pub fn new(path: PathBuf) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let l = Self { path };
        l.update(|_| ())?;
        Ok(l)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.path)
    }

    /// Locked across processes, so two scans can't both take the last attempt.
    fn update<T>(&self, f: impl FnOnce(&mut BTreeMap<String, Vec<String>>) -> T) -> io::Result<T> {
        let mut file = self.open()?;
        file.lock()?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let mut map = if text.trim().is_empty() {
            BTreeMap::new()
        } else {
            serde_json::from_str(&text).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: {e}", self.path.display()),
                )
            })?
        };
        let before = map.clone();
        let out = f(&mut map);
        if map != before {
            file.rewind()?;
            file.set_len(0)?;
            file.write_all(serde_json::to_string_pretty(&map)?.as_bytes())?;
            file.sync_data()?;
        }
        Ok(out)
    }

    /// Record a login as refused before it is sent. False: it was refused before,
    /// or the camera has had its share.
    pub fn reserve(&self, camera: &str, login: &str) -> io::Result<bool> {
        self.update(|m| {
            let refused = m.entry(camera.to_owned()).or_default();
            let ok = refused.len() < usize::from(MAX_FAILED) && !refused.iter().any(|l| l == login);
            if ok {
                refused.push(login.to_owned());
            }
            ok
        })
    }

    /// The login was accepted, or never sent.
    pub fn refund(&self, camera: &str, login: &str) -> io::Result<()> {
        self.update(|m| {
            if let Some(refused) = m.get_mut(camera) {
                refused.retain(|l| l != login);
            }
            m.retain(|_, refused| !refused.is_empty());
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_failures_are_the_limit_across_instances() {
        let path = std::env::temp_dir().join(format!("zmcd-ledger-{}", std::process::id()));
        let l = Ledger::new(path.clone()).unwrap();
        let again = || Ledger::new(path.clone()).unwrap();
        assert!(l.reserve("a", "1").unwrap());
        l.refund("a", "1").unwrap();
        assert!(l.reserve("a", "1").unwrap());
        assert!(!again().reserve("a", "1").unwrap(), "same login twice");
        assert!(again().reserve("a", "2").unwrap());
        assert!(!again().reserve("a", "3").unwrap(), "third login");
        assert!(l.reserve("b", "1").unwrap());
        fs::write(&path, "broken").unwrap();
        assert!(l.reserve("c", "1").is_err());
        fs::remove_file(path).unwrap();
    }
}
