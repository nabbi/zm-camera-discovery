# Output

One JSON object per line on standard output, written as things are found. `event` says which kind it is. The format has
no version yet and may change.

If the scan can't run, a message goes to standard error, the exit code isn't 0, and there may be no `finished`.

| Event | Fields | When |
|---|---|---|
| `started` | `networks` | Once in a `scan`, after any early warnings. Never in an `inspect` |
| `warning` | `message` | Any time |
| `camera` | See below | Once per camera or, with `--all`, other host. `inspect` always sends one |
| `finished` | `hosts`, `cameras`, `elapsed_ms` | Last. `hosts` doesn't count USB cameras |

```json
{"event":"started","networks":["192.168.1.0/24"]}
{"event":"finished","hosts":21,"cameras":18,"elapsed_ms":40773}
```

## `camera`

Every field is always there. Unknown ones are `null`, or empty for lists.

| Field | Meaning |
|---|---|
| `ip` | `null` for a USB camera |
| `usb` | `null` for a network camera. [See below](#usb) |
| `mac`, `mac_vendor` | MAC address, and the company it is registered to |
| `confidence` | [See below](#confidence) |
| `vendor` | Id in [vendors.toml](../crates/core/data/vendors.toml), only if the camera itself confirmed it |
| `manufacturer`, `model`, `firmware`, `serial`, `name` | As the camera gives them; `manufacturer` can also be the name in vendors.toml |
| `ptz` | Whether ONVIF says it can pan, tilt or zoom |
| `wrong_subnet` | It answered, but its address is on a network this machine isn't on |
| `activated` | `false`: not set up yet. `null`: it didn't say |
| `onvif_url` | Address of its ONVIF service |
| `protocols` | What it spoke: `onvif`, `rtsp`, `mjpeg`, `baichuan`, `v4l2`, `homekit`, `mdns`, or a [discovery protocol](development.md#discovery-protocols) (never `ssdp`) |
| `open_ports` | Open TCP ports, of those tried |
| `streams` | [See below](#streams) |
| `login` | [See below](#login) |
| `monitors` | ZoneMinder monitors that use it: `id` and `name` |
| `evidence` | Sentences for people, saying why it was taken for a camera |

Text from cameras is untrusted. Escape it before showing it in a web page.

### `confidence`

| Value | Meaning |
|---|---|
| `confirmed` | It spoke a camera protocol, or its video opened |
| `likely` | RTSP of unknown make, a camera's web page or API, an address ZoneMinder uses, or a USB camera that couldn't be opened |
| `possible` | Only its MAC address says so |
| `none` | Not a camera. Only with `--all` or `inspect` |

### `streams`

| Field | Meaning |
|---|---|
| `url` | `rtsp://`, `http://`, `https://` or `neolink://`. Never contains a login |
| `verified` | The camera confirmed this stream. If `false`, the address is a guess or couldn't be checked |
| `name`, `codec`, `width`, `height`, `fps` | If known |

### `login`

| Field | Meaning |
|---|---|
| `state` | `not_needed`, `not_tried`, `accepted`, `rejected`, or `unknown` if nothing got far enough to tell |
| `source` | The last login sent: `zoneminder`, `supplied` or `factory`. `null` if none was |
| `factory_default` | The factory login works and should be changed |
| `username` | Of the accepted login |
| `password` | Only with `--show-passwords`, and never one from ZoneMinder |
| `failed_attempts` | Logins refused in this scan |
| `note` | For people, such as why no login was tried |

### `usb`

| Field | Meaning |
|---|---|
| `device` | Such as `/dev/video0`. Can change |
| `stable_path` | A path that keeps leading to this camera, or `null` |
| `id`, `port` | USB vendor and product, as in `0458:6006`; and the socket, as in `3-4` |
| `formats` | List of `fourcc`, such as `MJPG`, and `sizes`: `width`, `height`, and `fps`, the fastest at that size |

A USB camera has no `streams`.
