# zm-camera-discovery

Finds IP cameras on your network, and USB cameras plugged into this machine, and works out how to use them in
ZoneMinder: maker, model, stream addresses, and whether a login works. It needs no root, `arp-scan` or `pkexec`.

It has been tested with one real USB camera, but only with simulated IP cameras so far. Linux and IPv4 only.

```sh
cargo build --release
cd target/release
./zm-discover scan --human                      # USB, and every network this machine is attached to
./zm-discover scan -s 192.168.50.0/24           # only this one, which may be behind a router
./zm-discover scan -s 192.168.50.0/24 --local   # both
./zm-discover scan -s 10.20.0.0/16 --large      # more than a /20: slow, see below
./zm-discover inspect 192.168.1.20              # one address
echo "$PASSWORD" | ./zm-discover scan -u admin  # with a login of yours
```

A host that seems to be a camera, or that you `inspect`, gets all its ports checked if the usual ones show no
camera protocol. Subnets must be private. Scan only networks you are allowed to.

A subnet larger than a /20 needs `--large`, and the scan then warns how long it may take. A /20 takes about a
minute if this machine is attached to it, and about seven behind a router. So a /16 takes about 20 minutes or
two hours. Cameras are listed as they are found.

## What it finds

- Cameras that speak ONVIF, RTSP or Reolink's Baichuan.
- Cameras that answer their maker's own discovery protocol, even with ONVIF off.
- What mDNS and SSDP announce: Axis and HomeKit cameras, RTSP ports, and makers' names.
- USB cameras of this machine: see below.
- Motion JPEG over HTTP, such as ESP32 cameras, mjpg-streamer, Motion and older network cameras.

The makers' protocols are listed in `crates/core/src/hello`. Most of them, like mDNS and SSDP, don't cross routers.

A camera whose address belongs to another network is listed with that address, but nothing more is asked of it,
because this machine can't reach it. With `-s` it is listed only if you add `--local`. A camera that says it has
not been set up yet is marked so and gets no login.

A firewall on this machine must let the answers in. Most come back to the port that asked, but some makers use
fixed UDP ports: the `listen` lines in `crates/core/src/hello`. If another program holds one, you get a warning.

## USB cameras

A USB camera has no `ip`. Its `usb` has the device, such as `/dev/video0`, and the formats, sizes and frame rates
it offers. A camera's extra devices that don't send video are left out. Asking doesn't start the camera, so it is
safe while ZoneMinder records from it.

The number in `/dev/video0` can change at boot or when cameras are plugged in. `stable_path` doesn't, so prefer it
as the monitor's device path. It is missing if two cameras are identical down to their serial number.

The user running the tool must be allowed to open the device, which usually takes the `video` group. If it can't,
you get a warning and the camera is only `likely`, without formats.

`--no-usb` leaves USB cameras out. So does `-s`, unless you add `--local`.

## Output

One JSON object per line, sent as things are found, so a web page can show cameras as they appear. The
events are `started`, `warning`, `camera` and `finished`. `--human` prints a summary for people instead.

A camera is `confirmed` (it spoke a camera protocol), `likely` or `possible` (only its MAC address says so),
and `evidence` lists why. Other hosts are left out unless you add `--all`.

## Logins

Each camera gets the first of these that applies:

1. The login stored in ZoneMinder, if it already uses the camera.
2. The one given with `-u`.
3. The maker's published factory login, only if the camera itself confirmed its maker, and never on a camera
   ZoneMinder uses. The list is `crates/core/data/vendors.toml`.

Many cameras lock the account after a few wrong logins. So a camera gets at most two refused factory logins,
ever, and never the same one twice. They are remembered in `~/.local/state/zm-discover/attempts.json`.

`--no-factory-logins` tries none, and `--no-login IP` never logs in at that address. Passwords are printed only
with `--show-passwords`, and the ones stored in ZoneMinder never.

## ZoneMinder

If `/etc/zm/zm.conf` exists, the tool reads ZoneMinder's monitors from its database and changes nothing there.
Cameras already in use, USB ones included, are listed with their monitors.

`zm.conf` is usually readable only by the web server's user, so run the tool as that user. If ZoneMinder is
installed but can't be read, you get a warning and no camera gets a factory login. `--zm-config FILE` reads
another configuration, and `--no-zoneminder` ignores it.

Reolink cameras that only speak Baichuan, on port 9000, are reported as `neolink://ADDRESS`, the source path
ZoneMinder uses for them.

## Code

| Crate | What it does |
|---|---|
| `crates/core` | Finds hosts, identifies them, tries logins, checks streams |
| `crates/onvif` | ONVIF client. `core` uses it only through the `Onvif` trait, so it can be swapped |
| `crates/v4l2` | Asks a video device for its formats. The only unsafe code is here |
| `crates/cli` | The `zm-discover` command |

What isn't built yet is in [docs/design.md](docs/design.md).

## Tests

```sh
cargo test
tests/makers.sh  # makers' discovery, motion JPEG and large networks; needs jq, python3 and user namespaces
fuzz/run.sh 60  # every parser of outside input; needs cargo-fuzz
tests/lab.sh SIMULATOR                    # whole scans of simulated cameras
tests/zoneminder.sh SIMULATOR ZONEMINDER  # cameras already in ZoneMinder, with MariaDB and MySQL
tests/compare.sh SIMULATOR ZONEMINDER     # the same cameras with ZoneMinder's own probes
```

The three with `SIMULATOR` need Docker, `jq` and `openssl`. `SIMULATOR` is a directory whose `camsim/` builds the simulated
cameras, and `ZONEMINDER` a git checkout of ZoneMinder. They use private Docker networks and never scan yours.

## Licence

AGPL-3.0-or-later, see [LICENSE](LICENSE).
