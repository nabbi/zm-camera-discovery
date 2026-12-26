//! Which cameras ZoneMinder already uses, and the logins it has for them.
//!
//! Reads zm.conf and the Monitors table, and changes nothing. A camera found
//! here never gets a factory login. If ZoneMinder is installed but can't be
//! read we can't tell which cameras are its own, so no camera gets one.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::future::join_all;
use mysql_async::prelude::Queryable;
use mysql_async::{ClientIdentity, Conn, OptsBuilder, SslOpts, Value};
use percent_encoding::percent_decode_str;
use tokio::time::timeout;
use url::Url;

use crate::known::{Inventory, Known};
use crate::model::{Credentials, Monitor};
use crate::net;

/// Not /tmp: any local user could put a server there and be sent the login.
const SOCKETS: [&str; 3] = [
    "/run/mysqld/mysqld.sock",
    "/var/lib/mysql/mysql.sock",
    "/run/mysql/mysql.sock",
];

/// A row of the Monitors table. Columns differ between versions, so by name.
pub type Row = HashMap<String, String>;

/// zm.conf's format, as ZoneMinder's own zm_config.cpp reads it.
pub fn parse_conf(text: &str, into: &mut HashMap<String, String>) {
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut line = line.to_owned();
        while let Some(start) = line.trim_end_matches([' ', '\t']).strip_suffix('\\') {
            line = start.to_owned();
            let Some(next) = lines.next() else { break };
            line.push_str(next.trim_start_matches([' ', '\t']));
        }
        let line = line.trim_start_matches([' ', '\t']);
        if line.starts_with('#') {
            continue;
        }
        let line = line.trim_end_matches([' ', '\t', '\'', '"']);
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim_start_matches([' ', '\t']);
            let v = v.trim_start_matches(['\'', '"']);
            into.insert(k.trim_end().to_ascii_uppercase(), v.to_owned());
        }
    }
}

/// Part of a monitor that points at a camera.
struct Place {
    host: String,
    port: Option<u16>,
    /// Set for RTSP only.
    path: Option<String>,
    login: Option<Credentials>,
}

fn login(user: &str, pass: &str) -> Option<Credentials> {
    let bad = user.is_empty() || user.chars().chain(pass.chars()).any(char::is_control);
    (!bad).then(|| Credentials {
        username: user.to_owned(),
        password: pass.to_owned(),
    })
}

fn place(text: &str) -> Option<Place> {
    let text = text.trim();
    let u = if text.contains("://") {
        Url::parse(text)
    } else {
        Url::parse(&format!("http://{text}"))
    };
    let u = u.ok()?;
    let plain = |s: &str| percent_decode_str(s).decode_utf8().ok().map(String::from);
    let path = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_owned(),
    };
    Some(Place {
        host: u.host_str().filter(|h| !h.is_empty())?.to_owned(),
        port: u.port_or_known_default(),
        path: (u.scheme() == "rtsp").then_some(path),
        login: login(&plain(u.username())?, &plain(u.password().unwrap_or(""))?),
    })
}

fn ipv4s(text: &str) -> impl Iterator<Item = Ipv4Addr> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|w| w.trim_matches('.').parse().ok())
}

fn holds_a_secret(path: &str, logins: [&Option<Credentials>; 2]) -> bool {
    let low = path.to_ascii_lowercase();
    ["pass", "pwd", "user", "auth", "token", "key="]
        .iter()
        .any(|w| low.contains(w))
        || logins
            .into_iter()
            .flatten()
            .any(|c| c.password.len() > 2 && path.contains(&c.password))
}

struct Entry {
    monitor: Monitor,
    stream: Option<Place>,
    onvif: Option<Place>,
    stream_login: Option<Credentials>,
    onvif_login: Option<Credentials>,
    /// Addresses written anywhere in the monitor, such as in a URL we can't parse.
    mentioned: Vec<Ipv4Addr>,
}

fn entry(row: &Row) -> Option<Entry> {
    let get = |k: &str| row.get(k).map_or("", |v| v.trim());
    if get("Deleted") == "1" {
        return None;
    }
    let (path, host) = (get("Path"), get("Host"));
    let stream = if path.contains("://") {
        place(path)
    } else if host.is_empty() {
        None
    } else {
        let scheme = if get("Protocol") == "rtsp" {
            "rtsp"
        } else {
            "http"
        };
        let port = match get("Port") {
            "" => String::new(),
            p => format!(":{p}"),
        };
        place(&format!(
            "{scheme}://{host}{port}/{}",
            path.trim_start_matches('/')
        ))
    };
    let onvif = Some(get("ONVIF_URL"))
        .filter(|u| !u.is_empty())
        .and_then(place);
    let of = |p: &Option<Place>| p.as_ref().and_then(|p| p.login.clone());
    let stream_login = login(get("User"), get("Pass")).or_else(|| of(&stream));
    let onvif_login = login(get("ONVIF_Username"), get("ONVIF_Password")).or_else(|| of(&onvif));
    let mentioned = [
        "Path",
        "SecondPath",
        "Host",
        "ONVIF_URL",
        "ControlAddress",
        "ControlDevice",
    ]
    .iter()
    .flat_map(|k| ipv4s(get(k)))
    .collect();
    Some(Entry {
        monitor: Monitor {
            id: get("Id").parse().ok()?,
            name: get("Name").to_owned(),
        },
        stream,
        onvif,
        stream_login,
        onvif_login,
        mentioned,
    })
}

/// Host names in these rows that need looking up.
pub fn names(rows: &[Row]) -> Vec<String> {
    let mut out: Vec<String> = rows
        .iter()
        .filter_map(entry)
        .flat_map(|e| [e.stream, e.onvif])
        .flatten()
        .map(|p| p.host)
        .filter(|h| h.parse::<Ipv4Addr>().is_err())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The first monitor with a login for an address decides which one it gets: one
/// attempt, however many monitors use the camera.
pub fn build(rows: &[Row], names: &HashMap<String, Vec<Ipv4Addr>>) -> BTreeMap<Ipv4Addr, Known> {
    let mut hosts: BTreeMap<Ipv4Addr, Known> = BTreeMap::new();
    let resolve = |p: &Option<Place>| -> Vec<Ipv4Addr> {
        let Some(p) = p else { return vec![] };
        match p.host.parse() {
            Ok(ip) => vec![ip],
            Err(_) => names.get(&p.host).cloned().unwrap_or_default(),
        }
    };
    for e in rows.iter().filter_map(entry) {
        let (stream, onvif) = (resolve(&e.stream), resolve(&e.onvif));
        let mut all = [&stream[..], &onvif, &e.mentioned].concat();
        all.sort_unstable();
        all.dedup();
        for ip in all {
            let k = hosts.entry(ip).or_default();
            k.monitors.push(e.monitor.clone());
            // A login only goes to the address it was entered for.
            let (s, o) = (stream.contains(&ip), onvif.contains(&ip));
            if s && k.stream_login.is_none() {
                k.stream_login.clone_from(&e.stream_login);
            }
            if (o || s && e.onvif.is_none()) && k.onvif_login.is_none() {
                k.onvif_login.clone_from(&e.onvif_login);
            }
            for p in [(s, &e.stream), (o, &e.onvif)] {
                k.ports
                    .extend(p.1.iter().filter(|_| p.0).filter_map(|p| p.port));
            }
            if let Some(p) = e.stream.as_ref().filter(|_| s)
                && let Some(path) = &p.path
                && !holds_a_secret(path, [&e.stream_login, &e.onvif_login])
            {
                let at = (p.port.unwrap_or(554), path.clone());
                if !k.streams.contains(&at) {
                    k.streams.push(at);
                }
            }
        }
    }
    hosts
}

/// Local devices in use: those of Local monitors, and any that ffmpeg reads.
fn devices(rows: &[Row]) -> Vec<(String, Monitor)> {
    let device = |row: &Row| {
        let get = |k: &str| row.get(k).map_or("", |v| v.trim());
        // Other types can have one left over from before.
        let column = if get("Type") == "Local" {
            "Device"
        } else {
            "Path"
        };
        Some(get(column).to_owned()).filter(|d| d.starts_with("/dev/"))
    };
    rows.iter()
        .filter_map(|r| Some((device(r)?, entry(r)?.monitor)))
        .collect()
}

fn read_conf(conf: &Path) -> Result<Option<HashMap<String, String>>, String> {
    let read = |p: &Path| {
        fs::read(p)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| (e.kind(), format!("{}: {e}", p.display())))
    };
    let mut map = HashMap::new();
    match read(conf) {
        Ok(t) => parse_conf(&t, &mut map),
        Err((ErrorKind::NotFound, _)) => return Ok(None),
        Err((_, e)) => return Err(e),
    }
    let dir = conf.with_file_name("conf.d");
    let mut more: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(d) => d.filter_map(|f| Some(f.ok()?.path())).collect(),
        Err(e) if e.kind() == ErrorKind::NotFound => vec![],
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    more.retain(|p| p.extension().is_some_and(|x| x == "conf"));
    more.sort_unstable();
    for p in more {
        parse_conf(&read(&p).map_err(|e| e.1)?, &mut map);
    }
    Ok(Some(map))
}

fn options(conf: &HashMap<String, String>) -> Result<OptsBuilder, String> {
    let get = |k: &str| conf.get(k).map(String::as_str).filter(|v| !v.is_empty());
    if let Some(t) = get("ZM_DB_TYPE").filter(|t| !matches!(*t, "mysql" | "mariadb")) {
        return Err(format!("its database type, {t}, is not supported"));
    }
    let mut o = OptsBuilder::default()
        .prefer_socket(false)
        .user(get("ZM_DB_USER"))
        .pass(get("ZM_DB_PASS"))
        .db_name(Some(get("ZM_DB_NAME").unwrap_or("zm")));
    let at = get("ZM_DB_HOST").unwrap_or("localhost");
    // host, host:port, host:/socket, [v6]:port or a bare v6 address.
    let (host, rest) = match at.strip_prefix('[').and_then(|a| a.split_once(']')) {
        Some((h, r)) => (h, r.strip_prefix(':').unwrap_or("")),
        None => match at.split_once(':') {
            Some((h, r)) if r.starts_with('/') || !r.contains(':') => (h, r),
            _ => (at, ""),
        },
    };
    let socket = if rest.starts_with('/') {
        Some(rest)
    } else if host == "localhost" && rest.is_empty() {
        SOCKETS.into_iter().find(|s| Path::new(s).exists())
    } else {
        None
    };
    if let Some(s) = socket {
        return Ok(o.socket(Some(s)));
    }
    o = o.ip_or_hostname(host);
    if !rest.is_empty() {
        o = o.tcp_port(
            rest.parse()
                .map_err(|_| format!("bad ZM_DB_HOST port {rest}"))?,
        );
    }
    if let Some(ca) = get("ZM_DB_SSL_CA_CERT") {
        let mut ssl = SslOpts::default().with_root_certs(vec![PathBuf::from(ca).into()]);
        if let (Some(cert), Some(key)) = (get("ZM_DB_SSL_CLIENT_CERT"), get("ZM_DB_SSL_CLIENT_KEY"))
        {
            let id = ClientIdentity::new(PathBuf::from(cert).into(), PathBuf::from(key).into());
            ssl = ssl.with_client_identity(Some(id));
        }
        let verify = get("ZM_DB_SSL_VERIFY_SERVER_CERT")
            .unwrap_or("1")
            .to_ascii_lowercase();
        if matches!(verify.as_str(), "0" | "false" | "no" | "off") {
            ssl = ssl.with_danger_accept_invalid_certs(true);
        }
        o = o.ssl_opts(Some(ssl));
    }
    Ok(o)
}

async fn rows(o: OptsBuilder) -> Result<Vec<Row>, mysql_async::Error> {
    let mut db = Conn::new(o).await?;
    db.query_drop("SET SESSION TRANSACTION READ ONLY").await?;
    let found: Vec<mysql_async::Row> = db.query("SELECT * FROM Monitors ORDER BY Id").await?;
    let text = |v: &Value| match v {
        Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Value::Int(i) => Some(i.to_string()),
        Value::UInt(i) => Some(i.to_string()),
        _ => None,
    };
    let out = found.iter().map(|r| {
        let columns = r.columns_ref().iter().enumerate();
        columns
            .filter_map(|(i, c)| Some((c.name_str().into_owned(), text(r.as_ref(i)?)?)))
            .collect()
    });
    let out = out.collect();
    db.disconnect().await?;
    Ok(out)
}

async fn try_load(conf: &Path) -> Result<Inventory, String> {
    let Some(conf) = read_conf(conf)? else {
        return Ok(Inventory::default());
    };
    let rows = timeout(Duration::from_secs(10), rows(options(&conf)?))
        .await
        .map_err(|_| "its database did not answer".to_owned())?
        .map_err(|e| format!("its database: {e}"))?;
    let looked_up = join_all(names(&rows).into_iter().map(|n| async move {
        let found = timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((n.clone(), 0)),
        )
        .await;
        let ips: Vec<Ipv4Addr> = match found {
            Ok(Ok(all)) => all
                .filter_map(|a| match a.ip() {
                    std::net::IpAddr::V4(ip) => Some(ip),
                    std::net::IpAddr::V6(_) => None,
                })
                .collect(),
            _ => vec![],
        };
        (n, ips)
    }))
    .await;
    let warnings = looked_up
        .iter()
        .filter(|(_, ips)| ips.is_empty())
        .map(|(n, _)| {
            format!("can't look up {n} from ZoneMinder, so that camera won't be recognised")
        })
        .collect();
    let mut hosts = build(&rows, &looked_up.into_iter().collect());
    hosts.retain(|ip, _| net::may_scan(*ip));
    Ok(Inventory {
        hosts,
        devices: devices(&rows),
        blocked: None,
        warnings,
    })
}

/// Never fails: a problem becomes a warning, and turns factory logins off.
pub async fn load(conf: &Path) -> Inventory {
    try_load(conf).await.unwrap_or_else(|e| Inventory {
        warnings: vec![format!(
            "can't read ZoneMinder's cameras, so no factory login will be tried: {e}"
        )],
        blocked: Some("ZoneMinder is installed but its cameras couldn't be read".into()),
        ..Inventory::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(fields: &[(&str, &str)]) -> Row {
        fields
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn known(fields: &[&[(&str, &str)]], ip: &str) -> Known {
        let rows: Vec<Row> = fields.iter().map(|f| row(f)).collect();
        let names = HashMap::from([("cam.lan".to_owned(), vec!["10.0.0.9".parse().unwrap()])]);
        build(&rows, &names)
            .remove(&ip.parse().unwrap())
            .unwrap_or_default()
    }

    fn pair(c: &Option<Credentials>) -> Option<(&str, &str)> {
        c.as_ref()
            .map(|c| (c.username.as_str(), c.password.as_str()))
    }

    #[test]
    fn conf_follows_zoneminders_rules() {
        let mut m = HashMap::new();
        parse_conf(
            "# ZM_DB_USER=no\r\n zm_db_user = 'zm' \r\nZM_DB_PASS=\"a=b#c\"\nZM_DB_HOST=one\\\n  two\nbroken\nEMPTY=\nX=1\\",
            &mut m,
        );
        parse_conf("ZM_DB_NAME=later", &mut m);
        let get = |k: &str| m.get(k).map(String::as_str);
        assert_eq!(get("ZM_DB_USER"), Some("zm"));
        assert_eq!(get("ZM_DB_PASS"), Some("a=b#c"));
        assert_eq!(get("ZM_DB_HOST"), Some("onetwo"));
        assert_eq!(
            (get("EMPTY"), get("X"), get("ZM_DB_NAME")),
            (Some(""), Some("1"), Some("later"))
        );
        assert_eq!(m.len(), 6);
    }

    #[test]
    fn logins_come_from_columns_then_urls() {
        let url = "rtsp://u:p%40ss@10.0.0.1:8554/live?ch=1";
        let k = known(
            &[&[("Id", "1"), ("Name", "Front"), ("Path", url)]],
            "10.0.0.1",
        );
        assert_eq!(pair(&k.stream_login), Some(("u", "p@ss")));
        assert_eq!(k.streams, [(8554, "/live?ch=1".to_owned())]);
        assert_eq!(
            (k.monitors[0].id, k.monitors[0].name.as_str()),
            (1, "Front")
        );
        let k = known(
            &[&[("Id", "1"), ("Path", url), ("User", "a"), ("Pass", "b")]],
            "10.0.0.1",
        );
        assert_eq!(pair(&k.stream_login), Some(("a", "b")));
        // An old-style remote camera.
        let old = [
            ("Id", "2"),
            ("Protocol", "http"),
            ("Host", "me:x@10.0.0.2"),
            ("Port", "81"),
            ("Path", "/mjpg"),
        ];
        let k = known(&[&old], "10.0.0.2");
        assert_eq!(
            (pair(&k.stream_login), &k.ports[..], k.streams.len()),
            (Some(("me", "x")), &[81][..], 0)
        );
    }

    #[test]
    fn a_login_only_goes_to_its_own_address() {
        // Video through a restreamer, events straight from the camera.
        let m = [
            ("Id", "3"),
            ("Path", "rtsp://10.0.0.5/a"),
            ("User", "re"),
            ("Pass", "stream"),
            ("ONVIF_URL", "http://10.0.0.6/onvif/device_service"),
            ("ONVIF_Username", "on"),
            ("ONVIF_Password", "vif"),
        ];
        let (five, six) = (known(&[&m], "10.0.0.5"), known(&[&m], "10.0.0.6"));
        assert_eq!(
            (pair(&five.stream_login), pair(&five.onvif_login)),
            (Some(("re", "stream")), None)
        );
        assert_eq!(
            (pair(&six.stream_login), pair(&six.onvif_login)),
            (None, Some(("on", "vif")))
        );
    }

    #[test]
    fn every_way_of_naming_a_camera_marks_it() {
        let named = known(
            &[&[("Id", "4"), ("Path", "rtsp://a:b@cam.lan/x")]],
            "10.0.0.9",
        );
        assert_eq!(pair(&named.stream_login), Some(("a", "b")));
        // An unescaped password makes this URL unreadable, but the camera is still ZoneMinder's.
        let odd = known(
            &[&[("Id", "5"), ("Path", "rtsp://admin:p#s@10.0.0.7/x")]],
            "10.0.0.7",
        );
        assert_eq!((odd.monitors.len(), odd.stream_login), (1, None));
        let control = known(
            &[&[("Id", "6"), ("ControlAddress", "u:p@10.0.0.8:80")]],
            "10.0.0.8",
        );
        assert_eq!((control.monitors.len(), control.stream_login), (1, None));
        let deleted = known(
            &[&[("Id", "7"), ("Deleted", "1"), ("Path", "rtsp://10.0.0.3/")]],
            "10.0.0.3",
        );
        assert!(deleted.monitors.is_empty());
        let local = [row(&[("Id", "8"), ("Path", "/dev/video0")])];
        assert!(build(&local, &HashMap::new()).is_empty());
    }

    #[test]
    fn local_devices_are_known_by_monitor_type() {
        let m = |id, kind, device, path, deleted| {
            row(&[
                ("Id", id),
                ("Type", kind),
                ("Device", device),
                ("Path", path),
                ("Deleted", deleted),
            ])
        };
        let found = devices(&[
            m("1", "Local", "/dev/video0", "", "0"),
            m("2", "Ffmpeg", "/dev/video0", "rtsp://10.0.0.1/", "0"),
            m("3", "Ffmpeg", "", "/dev/video2", "0"),
            m("4", "Local", "/dev/video4", "", "1"),
        ]);
        let found: Vec<(&str, u32)> = found.iter().map(|(d, m)| (d.as_str(), m.id)).collect();
        assert_eq!(found, [("/dev/video0", 1), ("/dev/video2", 3)]);
    }

    #[test]
    fn neolink_monitors_are_recognised() {
        let k = known(
            &[&[
                ("Id", "1"),
                ("Path", "neolink://a:b%2Fc@10.0.0.4:9001/sub?channel=2"),
            ]],
            "10.0.0.4",
        );
        assert_eq!(pair(&k.stream_login), Some(("a", "b/c")));
        assert_eq!((&k.ports[..], k.streams.len()), (&[9001][..], 0));
    }

    #[test]
    fn one_login_per_camera_and_no_secret_paths() {
        let a = [
            ("Id", "1"),
            ("Path", "rtsp://10.0.0.1/1"),
            ("User", "a"),
            ("Pass", "one"),
        ];
        let b = [
            ("Id", "2"),
            ("Path", "rtsp://10.0.0.1/user=b_password=two_"),
            ("User", "b"),
            ("Pass", "two"),
        ];
        let k = known(&[&a, &b], "10.0.0.1");
        assert_eq!(
            (k.monitors.len(), pair(&k.stream_login)),
            (2, Some(("a", "one")))
        );
        assert_eq!(k.streams, [(554, "/1".to_owned())]);
    }

    #[tokio::test]
    async fn absent_is_fine_but_unreadable_blocks_factory_logins() {
        let dir = std::env::temp_dir().join(format!("zmcd-zm-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let conf = dir.join("zm.conf");
        assert!(load(&conf).await.blocked.is_none());
        fs::write(&conf, "ZM_DB_HOST=127.0.0.1:1\nZM_DB_PASS=topsecret\n").unwrap();
        let i = load(&conf).await;
        assert!(i.blocked.is_some());
        assert!(!format!("{i:?}").contains("topsecret"));
        fs::write(&conf, "ZM_DB_TYPE=pgsql\n").unwrap();
        assert!(load(&conf).await.warnings[0].contains("pgsql"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_every_form_of_database_host() {
        let opts = |h: &str| {
            let o = options(&HashMap::from([("ZM_DB_HOST".to_owned(), h.to_owned())]));
            let o = mysql_async::Opts::from(o.unwrap());
            (
                o.ip_or_hostname().to_owned(),
                o.tcp_port(),
                o.socket().map(str::to_owned),
            )
        };
        assert_eq!(opts("db"), ("db".into(), 3306, None));
        assert_eq!(opts("db:3307"), ("db".into(), 3307, None));
        assert_eq!(opts("[fd00::1]:3307"), ("fd00::1".into(), 3307, None));
        assert_eq!(opts("fd00::1"), ("fd00::1".into(), 3306, None));
        assert_eq!(opts("localhost:/x/y.sock").2.as_deref(), Some("/x/y.sock"));
    }
}
