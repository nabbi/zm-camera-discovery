#![forbid(unsafe_code)]

use std::io::{BufRead, Write};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use ipnet::Ipv4Net;
use zmcd_core::model::{Confidence, LoginState};
use zmcd_core::{Config, Credentials, Event, Scanner};

/// Find cameras on your network and USB. Prints one JSON object per line.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Search the local networks, and this machine's USB cameras.
    Scan {
        /// Scan from this interface only (repeatable).
        #[arg(short, long)]
        interface: Vec<String>,
        /// Scan this private network, such as 192.168.50.0/24, instead of the ones this machine
        /// is attached to. Up to a /20 without --large; it may be behind a router (repeatable).
        #[arg(short, long)]
        subnet: Vec<Ipv4Net>,
        /// With --subnet: scan the attached networks and list USB cameras too.
        #[arg(long, requires = "subnet")]
        local: bool,
        /// Allow a --subnet larger than a /20. The scan says how long that may take: a /16 behind
        /// a router takes hours.
        #[arg(long, requires = "subnet")]
        large: bool,
        /// Don't look for USB cameras.
        #[arg(long)]
        no_usb: bool,
        /// Also list hosts that don't look like cameras.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        common: Common,
    },
    /// Look at one address.
    Inspect {
        ip: Ipv4Addr,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Args)]
struct Common {
    /// Log in as this user; the password is read from the first line of standard input.
    /// Replaces the factory logins, and is sent once to every camera found that wants one.
    #[arg(short, long)]
    username: Option<String>,
    /// Don't try factory logins. Otherwise a camera that has confirmed its maker gets that
    /// maker's, and never more than two refused attempts, counted across scans.
    #[arg(long)]
    no_factory_logins: bool,
    /// Never log in at this address, such as a camera already in use (repeatable).
    #[arg(long, value_name = "IP")]
    no_login: Vec<Ipv4Addr>,
    /// Include the password of an accepted login in the output.
    #[arg(long)]
    show_passwords: bool,
    /// ZoneMinder's configuration. Cameras in its database are marked, and get the login stored
    /// there instead of a factory one.
    #[arg(long, value_name = "FILE", default_value = "/etc/zm/zm.conf")]
    zm_config: PathBuf,
    /// Ignore ZoneMinder. Its cameras may then get factory logins.
    #[arg(long)]
    no_zoneminder: bool,
    /// MAC address list to use instead of the system's.
    #[arg(long, value_name = "FILE")]
    mac_list: Option<PathBuf>,
    /// Where refused factory logins are remembered.
    #[arg(long, value_name = "FILE")]
    attempts_file: Option<PathBuf>,
    /// Print a short summary for people instead of JSON.
    #[arg(short = 'H', long)]
    human: bool,
}

fn attempts_file() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_STATE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from);
    let dir =
        dir.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(dir.join("zm-discover/attempts.json"))
}

fn config(c: &Common) -> anyhow::Result<Config> {
    let login = match &c.username {
        None => None,
        Some(u) => {
            let mut line = String::new();
            let n = std::io::stdin()
                .lock()
                .read_line(&mut line)
                .context("reading the password")?;
            if n == 0 {
                bail!("--username needs the password on standard input");
            }
            let password = line.trim_end_matches(['\r', '\n']).to_owned();
            Some(Credentials {
                username: u.clone(),
                password,
            })
        }
    };
    Ok(Config {
        login,
        factory_logins: !c.no_factory_logins,
        no_login: c.no_login.clone(),
        show_passwords: c.show_passwords,
        zoneminder: (!c.no_zoneminder).then(|| c.zm_config.clone()),
        mac_list: c.mac_list.clone(),
        ledger: c.attempts_file.clone().or_else(attempts_file),
        ..Config::default()
    })
}

/// Cameras choose this text; keep it from driving the terminal.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn human(e: &Event) -> String {
    match e {
        Event::Started { networks } if networks.is_empty() => "Scanning USB only".into(),
        Event::Started { networks } => format!("Scanning {}", networks.join(", ")),
        Event::Warning { message } => format!("Warning: {}", clean(message)),
        Event::Finished {
            hosts,
            cameras,
            elapsed_ms,
        } => {
            format!(
                "{cameras} camera(s) found, {hosts} host(s) checked in {:.1} s",
                *elapsed_ms as f64 / 1000.0
            )
        }
        Event::Camera(r) => {
            let at = match (&r.usb, r.ip) {
                (Some(u), _) => clean(&u.device),
                (None, ip) => ip.map(|i| i.to_string()).unwrap_or_default(),
            };
            let what: Vec<String> = [&r.manufacturer, &r.model]
                .into_iter()
                .flatten()
                .map(|s| clean(s))
                .collect();
            let sure = match r.confidence {
                Confidence::None => "not a camera",
                Confidence::Possible => "possible",
                Confidence::Likely => "likely",
                Confidence::Confirmed => "confirmed",
            };
            let login = match r.login.state {
                _ if r.wrong_subnet => "ON ANOTHER NETWORK, change its address",
                _ if r.activated == Some(false) => "NOT SET UP YET",
                LoginState::Unknown => "",
                LoginState::NotNeeded => "no login needed",
                LoginState::NotTried => "login needed",
                LoginState::Rejected => "login refused",
                LoginState::Accepted if r.login.factory_default => "FACTORY LOGIN WORKS, change it",
                LoginState::Accepted => "login accepted",
            };
            let protocols: Vec<&str> = r.protocols.iter().copied().collect();
            let mut out = format!(
                "{at:<15} {sure:<12} {} [{}] {login}",
                what.join(" "),
                protocols.join(" ")
            );
            if !r.monitors.is_empty() {
                let list = r
                    .monitors
                    .iter()
                    .map(|m| format!("{} {}", m.id, clean(&m.name)));
                let list: Vec<String> = list.collect();
                out += &format!(
                    "\n                already in ZoneMinder: {}",
                    list.join(", ")
                );
            }
            if let Some(u) = &r.usb {
                if let Some(p) = &u.stable_path {
                    out += &format!("\n                {}", clean(p));
                }
                for f in &u.formats {
                    let Some(s) = f.sizes.iter().max_by_key(|s| (s.width, s.height)) else {
                        continue;
                    };
                    let fps = s.fps.map(|f| format!(", {f:.0} fps")).unwrap_or_default();
                    let (w, h) = (s.width, s.height);
                    out += &format!("\n                {} up to {w}x{h}{fps}", clean(&f.fourcc));
                }
            }
            for s in &r.streams {
                let ok = if s.verified { "" } else { " (unverified)" };
                out += &format!("\n                {}{ok}", clean(&s.url));
            }
            out
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    let (cfg, target, common) = match cli.command {
        Command::Scan {
            interface,
            subnet,
            local,
            large,
            no_usb,
            all,
            common,
        } => {
            let cfg = Config {
                interfaces: interface,
                subnets: subnet,
                local_too: local,
                large,
                usb: !no_usb,
                all_hosts: all,
                ..config(&common)?
            };
            (cfg, None, common)
        }
        Command::Inspect { ip, common } => (config(&common)?, Some(ip), common),
    };
    let scanner = Scanner::new(cfg)?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let print = tokio::spawn(async move {
        while let Some(e) = rx.recv().await {
            let line = if common.human {
                human(&e)
            } else {
                serde_json::to_string(&e)?
            };
            // Whoever was reading has gone: stop.
            if writeln!(std::io::stdout(), "{line}").is_err() {
                break;
            }
        }
        anyhow::Ok(())
    });
    let result = async {
        tokio::select! {
            r = async { match target {
                Some(ip) => scanner.inspect(ip, &tx).await,
                None => scanner.scan(&tx).await,
            }} => r,
            () = tx.closed() => Ok(()),
        }
    }
    .await;
    drop(tx);
    print.await??;
    Ok(result?)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("zm-discover: {e:#}");
            ExitCode::FAILURE
        }
    }
}
