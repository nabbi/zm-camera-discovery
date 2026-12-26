# Usage

`zm-discover scan` searches; `zm-discover inspect IP` looks at one address. `--help` after either lists every option.

## Which networks

| Command | Searches |
|---|---|
| `scan` | USB, and the networks of every interface except loopback, VPNs and container or VM bridges |
| `scan -i eth0` | USB, and the networks of that interface, whatever kind it is |
| `scan -s 192.168.50.0/24` | Only that network, which may be behind a router |
| `scan -s 192.168.50.0/24 --local` | That network, the attached ones and USB |

Only private and link-local addresses are scanned. `-i` and `-s` can be repeated.

An attached network larger than a /20 is cut down to the /22 around this machine, with a warning. To scan more of it,
name it with `-s`. A `-s` network larger than a /20 also needs `--large`.

Rough times when few addresses answer:

| Size | Attached | Behind a router |
|---|---|---|
| /20 | 1 minute | 7 minutes |
| /16 | 20 minutes | 2 hours |

Cameras are printed as they are found. Behind a router fewer discovery protocols work, so expect to find less there.

## What it finds

- Cameras that speak ONVIF, RTSP or Reolink's Baichuan.
- Cameras that answer their maker's own discovery protocol, even with ONVIF off:
  [the list](development.md#discovery-protocols).
- What mDNS and SSDP announce: Axis, Arecont and HomeKit cameras, RTSP ports, makers' names.
- Motion JPEG over HTTP: ESP32 cameras, mjpg-streamer, Motion, older network cameras.
- [USB cameras](#usb-cameras) of this machine.

If a host looks like a camera but shows no usable video protocol, all its TCP ports are checked, for up to a minute.
`inspect` does this for any host. Ports 9100 to 9107 are always skipped, because printers print what arrives there.

**On another network.** A new camera may have a fixed address that doesn't fit your network. It is listed with
`wrong_subnet`, but not looked at further, because this machine can't reach it. Change its address or this machine's.
With `-s` such cameras are listed only if you add `--local`.

**Not set up yet.** A camera that says so has `activated: false` and gets no login. Set it up, then scan again.

## USB cameras

The report has the device, such as `/dev/video0`, and its formats, sizes and frame rates. Asking doesn't start the
camera, so it is safe while ZoneMinder records from it. Devices that send no video are left out.

The number in `/dev/video0` can change. Prefer `stable_path` as the monitor's device path. It is missing if the system
made no such name, if ZoneMinder wouldn't accept it, or if two cameras are identical down to their serial number.

The user running the tool must be allowed to open the device, usually by being in the `video` group. Otherwise there
is a warning, and the camera is only `likely` and has no formats.

`--no-usb` leaves USB cameras out.

## Logins

A camera that needs a login gets the first of these that applies:

1. The login stored in ZoneMinder for that address.
2. The one given with `-u USER`. The password is the first line of standard input.
3. The maker's published factory login, from [vendors.toml](../crates/core/data/vendors.toml). Only if the camera itself
   confirmed its maker, and never if `-u` was given or ZoneMinder uses the camera.

Many cameras lock the account after a few wrong logins. So each camera gets at most two refused factory logins ever,
and never the same one twice. They are remembered in `$XDG_STATE_HOME/zm-discover/attempts.json`, normally under
`~/.local/state`, or in `--attempts-file`. If that file can't be written, no factory login is tried. The limit across
scans doesn't cover `-u` or ZoneMinder's logins: a wrong one is sent again by every scan.

| Option | Effect |
|---|---|
| `--no-factory-logins` | Never try factory logins |
| `--no-login IP` | Never log in at that address, with any login |
| `--show-passwords` | Print accepted passwords, except those stored in ZoneMinder |

## ZoneMinder

If `/etc/zm/zm.conf` exists, the tool reads the monitors from ZoneMinder's MySQL or MariaDB database. It changes
nothing there. Cameras already in use, USB ones included, are listed with their monitors.

`zm.conf` is usually readable only by the web server's user, so run the tool as that user. If ZoneMinder is installed
but can't be read, there is a warning and no camera gets a factory login.

`--zm-config FILE` reads another configuration. `--no-zoneminder` ignores ZoneMinder, so **its cameras may then get
factory logins**.

A Reolink camera that only speaks Baichuan, on port 9000, is reported as `neolink://ADDRESS`. That is the source path
ZoneMinder uses for it, through neolink.

## Troubleshooting

| Problem | Likely cause |
|---|---|
| Cameras are missing | A firewall on this machine. Most answers return to the port that asked, but some makers use [fixed UDP ports](development.md#discovery-protocols) |
| Warning that discovery needs a UDP port | Another program holds it, such as a maker's own tool or a second scan |
| Warning about the MAC address list | None is installed. Install `hwdata`, `ieee-data` or `arp-scan`, or use `--mac-list FILE` |
| "this camera refused its factory login before" | It won't be tried again. Give the right login with `-u` |
| Another host is missing | `--all` also lists hosts that don't look like cameras, if one of the ports tried is open |
