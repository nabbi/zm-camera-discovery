# Development

## Code

| Crate | What it does |
|---|---|
| `crates/core` | Finds hosts, identifies them, tries logins, checks streams |
| `crates/onvif` | ONVIF client. `core` uses it only through the `Onvif` trait, so it can be swapped |
| `crates/v4l2` | Asks a video device for its formats. The only unsafe code is here |
| `crates/cli` | The `zm-discover` command |

`cargo build --release -p zm-discover --no-default-features` leaves out ZoneMinder support and its database client. **That
build doesn't recognise ZoneMinder's cameras, so they may get factory logins.**

A scan, in `crates/core/src/scan.rs`:

1. Read ZoneMinder's monitors, and list USB cameras.
2. Ask everyone at once by multicast and broadcast, while finding neighbours by ARP.
3. Ask each live host directly, since switches and Wi-Fi often drop multicast.
4. Look at each host: ports, RTSP, web pages, ONVIF, maker, streams, login. This is `host.rs`.

Steps 3 and 4 go through large networks a /20 at a time, because the kernel's neighbour table is small.

## Discovery protocols

Defined in `crates/core/src/hello`, except ONVIF's WS-Discovery, which is in `crates/onvif`. All use UDP.

| Name | Finds | Asks port | Answers to | Also asked directly |
|---|---|---|---|---|
| `sadp` | Hikvision | 37020 | 37020 | Yes, but cameras may ignore it |
| `dhip` | Dahua | 37810 | 37810 | Yes |
| `dahua` | Older Dahua | 5050 | 5050 | |
| `reolink` | Reolink | 2000 | 3000 | |
| `xmeye` | XMeye / Xiongmai | 34569 | 34569 | |
| `tplink` | TP-Link Tapo, newer Kasa | 20002, 20004 | asker | Yes |
| `kasa` | Older TP-Link Kasa | 9999 | asker | Yes |
| `hanwha` | Hanwha / Wisenet | 7701 | 7711 | |
| `pppp` | Cheap peer-to-peer Wi-Fi cameras | 32108 | asker | |
| `bosch` | Bosch | 1757, 1800 | 1758 | |
| `ubiquiti` | Ubiquiti | 10001 | asker | Yes |
| `vivotek` | Vivotek | 10000 | asker | |
| `foscam` | Foscam | 10000 | 10000 | |
| `panasonic` | Panasonic / i-PRO | 10670 | 10669 | |
| `sony` | Older Sony SNC | 2380 | asker | |
| `vstarcam` | VStarcam | 8600 | 8600 | |
| `mdns` | Axis, Arecont, HomeKit, RTSP ports | 5353 | asker | Yes |
| `ssdp` | UPnP descriptions that name a maker | 1900 | asker | |

"Asker" is the port the question came from. A firewall must let the numbered answer ports in. Only the protocols that
are also asked directly can work across a router.

The packets and their sources are in [discovery-research.md](discovery-research.md).

## Adding a maker

- **Name, web page, streams, factory logins:** an entry in `crates/core/data/vendors.toml`. Its header explains the
  fields. At most two logins, each with a source.
- **Discovery protocol:** a `Protocol` in `crates/core/src/hello`, added to `ALL`. Follow the
  [rules for new probes](discovery-research.md#rules-for-every-new-probe), and add a fuzz seed and a simulated camera
  in `tests/makers.py`.

ZoneMinder is GPL-2.0-or-later. Combining its code into this project is allowed, but would rule out ever offering this
one under another licence. So write from the protocols, not from its source.

## Tests

| Command | Tests | Needs |
|---|---|---|
| `cargo test` | Units | |
| `tests/makers.sh` | Discovery protocols, motion JPEG, large networks; about 4 minutes | `jq`, `python3`, unprivileged user namespaces |
| `fuzz/run.sh [SECONDS]` | Parsers of outside input; 60 seconds by default | `cargo-fuzz` |
| `tests/lab.sh SIMULATOR` | Whole scans of simulated cameras | Docker, `jq`, `openssl` |
| `tests/zoneminder.sh SIMULATOR ZONEMINDER [REF]` | Cameras already in ZoneMinder, with MariaDB and MySQL | The same |
| `tests/compare.sh SIMULATOR ZONEMINDER [REF]` | The same cameras with ZoneMinder's own probes | The same |

`SIMULATOR` is a directory whose `camsim/` builds the simulated cameras; it isn't in this repository. `ZONEMINDER` is a
git checkout of ZoneMinder, and `REF` a commit in it, `HEAD` by default.

The scripts use private Docker networks or network namespaces and never scan yours.
