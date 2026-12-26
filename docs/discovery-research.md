# Next phase: cameras we can't find yet

Research from 2026-12-26. [Status](#status) says what has been built since. It covers two questions that are easy to mix up:

- **Can we find it?** Which question makes the camera answer on the local network.
- **Can ZoneMinder use it?** Whether there is a stream it can read, directly or through another program.

Nothing was tested on a real camera. Each claim is marked with how well it is supported:

| Mark | Meaning |
|---|---|
| **A** | The maker's own documentation |
| **B** | Two or more separate sources agree |
| **C** | One implementation or write-up |
| **?** | Unverified, contradictory or a placeholder |

Letters in brackets, such as [bosch], point to [Sources](#sources).

## Status

By the steps of the [suggested order](#suggested-order). Built means tested with simulated cameras or made-up answers only.

| Step | State |
|---|---|
| 1. Fix first | Built |
| 2. Engine | Built: broadcast, answer ports, "wrong subnet" state. It goes by the sender's address; the one inside the answer is not used |
| 3. mDNS and SSDP | Built. Not the two VAPIX services, Matter or `_whistler` |
| 4. Reolink, XMeye, TP-Link, Hanwha | Built |
| 5. "Needs go2rtc" | Not built |
| 6. PPPP and VStarcam | PPPP built, without the scrambled variants. VStarcam built |
| 7. Professional makers | Built: Bosch, Ubiquiti, Vivotek, Foscam, Panasonic, and Sony's old SNC. Not built: VIGI, and the rest of the table |
| 8. Recorder channels, `--listen` | Not built |
| 9. IPv6 | Not built |

## In short

1. **Most of the gap is discovery, not video.** Many cameras that ONVIF misses still serve RTSP. They only need a
   different question.
2. **The best next steps are mDNS, SSDP and four small UDP probes:** Reolink, XMeye, TP-Link and Hanwha. After those, the
   probes for professional makers are cheap to add as a table.
3. **Two likely flaws in what we have:** Hikvision cameras probably ignore our unicast question, and Foscam's RTSP on
   port 88 is never tried. See [Fix first](#fix-first).
4. **Our discovery engine lacks three things** that these protocols need: broadcast, a separate port for answers, and
   handling of cameras whose address is in another subnet.
5. **Some cameras have no stream ZoneMinder can read.** go2rtc can translate several of them to RTSP. Reporting
   "found, needs go2rtc" is more useful than saying nothing.
6. **Cloud-only cameras stay out of reach.** For these, the honest result is a name and a reason.

## What ZoneMinder can read

Checked in the ZoneMinder 1.39.62 source [zm].

| Source type | Reads |
|---|---|
| Ffmpeg | Anything the installed FFmpeg opens from a URL. Also `neolink://`, for which ZoneMinder runs neolink |
| Remote, cURL | HTTP JPEG and motion JPEG; Remote also has an old RTSP client |
| Local | V4L2 devices |
| VNC, File, WebSite | Not cameras |

ZoneMinder's go2rtc, Janus and RTSP2Web settings are for **viewing**. ZoneMinder gives go2rtc the monitor's own path; it
doesn't read cameras through it. To use a go2rtc-only camera, someone has to set up the camera in go2rtc and give
ZoneMinder the resulting `rtsp://GO2RTC:8554/NAME`.

ZoneMinder's own probe looks for ONVIF, local devices and a few makers by MAC address (Axis, Panasonic, ACTi, Hikvision,
Ubiquiti, Vivotek, Wansview). It uses none of the makers' discovery protocols below.

### Camera protocols ZoneMinder can't read

| Protocol | Cameras | Way in | Needs | LAN discovery |
|---|---|---|---|---|
| Baichuan | Reolink | `neolink://`, already in ZoneMinder | Camera login | Yes |
| DVRIP / Sofia / NetIP, TCP 34567 | XMeye, iCSee and countless no-name DVRs | go2rtc `dvrip://`. Many also have RTSP | Camera login | Yes |
| Tapo | TP-Link Tapo, some VIGI | Usually RTSP, once a camera account is set in the app. Otherwise go2rtc `tapo://` | Cloud password, used locally | Yes |
| Kasa, HTTPS 19443 | Kasa KC, KD, EC | go2rtc `kasa://` | Cloud login, used locally | Yes |
| Bubble, EseeCloud | dvr163 and eseecloud DVRs | go2rtc `bubble://`, `eseecloud://` | Camera login | None found |
| HomeKit | HomeKit cameras of any maker | go2rtc `homekit://` | Pairing code, and not already paired elsewhere | mDNS |
| MISS over CS2 or TUTK | Xiaomi, some Yi | go2rtc `xiaomi://` | Mi account, and internet for keys at **every** connection | Partly |
| TUTK (Kalay) | Wyze | go2rtc `wyze://` | Wyze account once, then local | Not without the camera's id |
| PPPP: CS2, iLnk, Yi | A9 mini cameras and other cheap Wi-Fi cameras | No general bridge found | Device id, sometimes a shared key | Yes |
| Matter 1.5 (WebRTC) | New since late 2025 | None for ZoneMinder found | Joining a Matter fabric | Weak |
| UniFi Protect | UniFi cameras | RTSPS from the **console**, port 7441 | Turned on per camera in Protect | Yes |
| GigE Vision | Industrial cameras | None; needs Aravis or similar | Usually no login | Yes |
| Tuya, Ring, Nest | Cloud cameras | go2rtc, through the maker's cloud | Cloud account | Not useful |

The go2rtc column is from its documentation at commit d9f8b7a [go2rtc].

## Fix first

These concerned code that already existed. All four are done; the text is kept for the reasons.

**1. (Done) Hikvision's SADP is asked in a way it probably ignores.** (C)
After the sweep, `hello::search` sends the SADP question to every live host directly. One SADP tool documents that
cameras listen only for multicast and broadcast: a direct question is "typically rejected or silently dropped" [hiktool].
If so, these probes achieve nothing, including behind a router, and SADP finds cameras only by multicast.
*Do:* also broadcast it to 255.255.255.255:37020 on each interface. Keep the direct question until a real camera settles
it. Don't promise SADP for remote subnets.

**2. (Done) RTSP on port 88 is missed.** (B for the port; our behaviour read in the code)
Most Foscam HD models serve RTSP on their HTTP port, 88 [cvkit]. `probe_ports` in `host.rs` asks for RTSP only on ports
that are not in `HTTP_PORTS`, and 88 is in it. *Do:* try RTSP on a web port too, at least on 88. Foscam's ONVIF is on 888,
which we don't check either.

**3. (Done) Older Dahua devices speak another protocol.** (B)
We ask only DHIP on 37810. Older devices answer a 32-byte binary question on UDP 5050 [dahuaconsole] [us2]
[python-dvr]. *Do:* add it, and also broadcast the DHIP question.

**4. (Done) `design.md` is out of date.** SADP and DHIP are listed there as not built, but are in the working tree. The Dahua
group 239.255.255.251, called unconfirmed there, is used by two separate tools [dahuaconsole] [us2], though we found no
Dahua document that names it.

## Standard protocols

### mDNS / DNS-SD: UDP 5353, 224.0.0.251

The best value of everything here: one question, many makers, and answers that include the port.

| Service | Means | Mark |
|---|---|---|
| `_axis-video._tcp` | Axis camera. DoorBird uses it too: tell them apart by MAC, 1C:CA:E3 for DoorBird | A, B |
| `_axis-nvr._tcp` | Axis recorder | A |
| Two VAPIX services, HTTP and HTTPS | Axis OS 11.4 and later. They replace the two above, which Axis plans to remove. Exact names still to be looked up | A |
| `_hap._tcp` with TXT `ci=17` or `ci=18` | HomeKit camera, or video doorbell. `sf` says whether it still can be paired | C |
| `_matterc._udp` with TXT `DT` | Matter device ready to be added. `DT` is the device type; a camera is reported to be 0x0142 | A; the number ? |
| `_matter._tcp` | Matter device already added. The TXT record has no device type, so it can't be recognised as a camera | A |
| `_arec._tcp` | Arecont Vision | C |
| `_whistler._tcp` | Honeywell | C |
| `_rtsp._tcp`, `_http._tcp` | Generic. Treat only as a port to try | ? |

Sources: [axis-mdns] [ha] [go2rtc] [matter] [us2].

- Ask from port 5353 and join the group, or ask from another port with the "unicast reply" bit set. Avahi usually holds
  5353 already, so either share it (`SO_REUSEADDR`) or use the second way.
- Some routers repeat mDNS from other networks, so the sender may not be the camera. We drop an answer whose address
  records don't include the sender.
- mDNS doesn't cross routers. Asking a known host directly on 5353 sometimes works and costs one packet.
- Names are set by the owner, so by the rule in `vendors.toml` they must not confirm a maker. Service types may, but
  not `_axis-video`: because of DoorBird it only says "camera".

### SSDP / UPnP: UDP 1900, 239.255.255.250

Send `M-SEARCH`, then fetch the XML at `LOCATION`, which has `manufacturer`, `modelName` and `serialNumber`. Axis,
Hikvision, Dahua, Foscam, Vivotek and Pelco support it, but often switched off: Axis disables it by default from OS 12
[cvkit].

`LOCATION` is a URL chosen by whoever answered. Fetch it only if its host is the address that answered, passes
`may_scan`, and don't follow redirects. Otherwise any device on the network can aim our requests at another one.

### WS-Discovery: what is left

Already built. Two refinements:

- **Uniview** (C): one tool sends an extra WS-Discovery question from source port 3705, by multicast and broadcast, for
  Uniview cameras [us2]. It doesn't say why. Worth testing on a real camera only.
- **IPv6:** the group is `ff02::c`. See [IPv6](#ipv6).

## Makers' own protocols

All of these are UDP and need neither root nor a login. "Answer to" is where the reply arrives: *asker* means the port
we asked from, a number means that fixed port.

### Consumer cameras: build these first

| Maker | Ask | Question | Answer to | Tells us | Mark |
|---|---|---|---|---|---|
| Reolink | broadcast 2000 | `aa aa 00 00` | 3000 | Name, IP, TCP port, UID | B [neolink] [nozomi] |
| XMeye / Xiongmai | broadcast 34569 | 20 bytes: `ff`, 13 zeros, `fa 05`, 4 zeros | 34569 | JSON after 20 bytes, `NetWork.NetCommon`: name, MAC, serial, HTTP and TCP ports | B [go2rtc] [python-dvr] |
| TP-Link Tapo, new Kasa | broadcast 20002 and 20004 | 16-byte header, then JSON with an RSA public key; CRC-32 in the header | asker | `device_type` = `SMART.IPCAMERA`, model, MAC, firmware, `factory_default` | C, but well tested [kasa] |
| TP-Link, old Kasa | broadcast 9999 | JSON under their XOR cipher | asker | `IOT.IPCAMERA`, model, MAC | C [kasa] |
| TP-Link VIGI (ODP) | 23001, and 5001 before setup; broadcast or direct | 16-byte header, operation 1, CRC-32 with magic `77805d05` | not stated | IP, MAC, port, whether set up | A [vigi]; that it is UDP is our inference |
| Hanwha / Wisenet | broadcast 7701 | Mostly zeros, first byte 1 (older) or 6 (extended, 334 bytes) | 7711 | IP, MAC, model | Ports A, layout C [hanwha] [wisenet] [us2] |
| PPPP | broadcast 32108 | `f1 30 00 00` | asker | `f1 41` and the device id | B [pppp] [sonoff] [go2rtc] |
| VStarcam | broadcast 8600 | `44 48 01 01` | 8600 | IP, model, serial; starts with `44 48 01 08` | C [us2] |
| Foscam | broadcast 10000 | `MO_I` header, 27 bytes | 10000 | IP, model | C [us2] |

- **Reolink** closes the gap of cameras that only speak Baichuan on an unusual port, and gives the UID. It only finds
  cameras that are awake [bairelay]. A later step, broadcast to 2015 and 2018, starts a connection; we don't need it.
- **XMeye** writes the IP as little-endian hex (`0x0A01A8C0` is 192.168.1.10). The same boards usually have RTSP on 554
  and ONVIF on 8899, which we already try, so discovery alone may make them usable without go2rtc.
- **TP-Link's** `device_type` is what counts. The same question makes every TP-Link plug and bulb answer, and those must
  not be reported. `factory_default` fits our `activated` field.
- **ODP and Tapo** share their header layout, so one encoder may do for both. ODP is documented to work across subnets,
  which few others are.
- **PPPP** cameras are the ones people most often can't find any other way. Some makers scramble every packet, the
  question included, with a key shared by all their devices. The common keys are published [pppp], so asking takes a
  handful of packets instead of one. Yi's version expects a 24-byte payload [palant], so it may not answer at all.
  **Stop at the first answer.** Replying to it opens a session.

#### Layouts of the answers

Offsets in bytes from the start. Text is padded with zeros.

| Protocol | Layout | Mark |
|---|---|---|
| Reolink | 388 bytes. 58 type (`IPC`), 80 MAC in binary, 104 the question repeated, 108 IP, 132 name, 164 MAC as text, 228 UID | C [ha-reolink] |
| Hanwha | 262 bytes, or 334 extended. 0 kind (11, or 12 extended), 19 MAC, 37 IP, 109 model, 120 HTTP port (little-endian). Extended only: 293 new model name, 325 device type (0 to 3 are cameras, encoders, decoders and recorders), 330 HTTPS port, 333 is 1 if no password is set | C [wisenet]; the first 262 agree with [us2] |
| Dahua 5050 | `b3`, then 2 length of the second part, 20 length of the third (16 bits), 40 model, 56 IP. The second part starts at 120: 17 characters of MAC, then the full model. The third is lines such as `SerialNo:...` | B [us2] [python-dvr] |

The same source notes that cameras sold as Lumus answer Reolink's question too.

### Professional cameras: a table of small probes

Most of these also answer ONVIF or mDNS. The gain is cameras with ONVIF off, unset or on another subnet.

| Maker | Ask | Question | Answer to | Mark |
|---|---|---|---|---|
| Bosch | broadcast 1757, or 1800 (also multicast 225.86.67.83) | `99 39 a4 27`, random 4 bytes, `00 00`, reply port | the port we name | A [bosch] |
| Panasonic / i-PRO | broadcast 10670 | 52 bytes including our own IP and a checksum | 10669 | C [us2] |
| Vivotek | broadcast 10000 | counter byte, `4a 5d 8f 1c` | asker | C [us2] |
| Sony (old SNC) | broadcast 2380 | `02`, `ENQ:allinfo`, `ff 03` | asker | C [us2] |
| Ubiquiti | broadcast 10001, multicast 233.89.188.1 | `01 00 00 00`, and `02 08 00 00` for version 2 | asker | B [nmap] [us2] |
| 360 Vision | broadcast 3600 | `DISCOVER\n` | 3600 | C [us2] |
| NICE Vision | broadcast 2007 | `NICE`, counter, reply port | the port we name | C [us2] |
| Tattile (number plates) | broadcast 42000 | 68 bytes, layout not found | asker | ports C [nozomi] |
| GigE Vision | broadcast 3956 | `42 11 00 02 00 00`, request id | asker | B |
| Tiandy | broadcast 3000 | Unknown. The one tool that has it calls its own question a placeholder | ? | ? [us2] |

As built, Bosch's answers come back to port 1758, and Ubiquiti counts only if the model names a camera or doorbell.
Ubiquiti is also asked directly, so it works across a router.

- **Bosch** is the only one fully documented by its maker. Cameras wait up to 2 seconds before answering, so our
  3-second window is barely enough. Its reply may be 32 binary bytes or XML.
- **Vivotek and Foscam share port 10000.** Use one socket and tell the answers apart by their first bytes.
- **Ubiquiti** answers include access points and switches. An answer alone must not make a camera: the model has to
  match. Cameras adopted by a UniFi console are viewed through the console, so report that instead of guessing
  `rtsp://CAMERA/s0`.
- **GigE Vision** isn't worth building unless someone asks. ZoneMinder can't read these cameras.

### Not found

No public description turned up for Avigilon, Milesight, Mobotix (MxManagementCenter), Pelco, Grandstream (GS_Search),
Sunell, Zosi or Swann. Most of them do ONVIF. A packet capture of the maker's own tool would be the way in.

## Techniques the engine needs

The makers' protocols are small. These are the harder parts.

### 1. Broadcast

`hello.rs` only sends multicast and direct questions. Nearly every protocol above needs broadcast: set `SO_BROADCAST`
and send from each interface's own address. 255.255.255.255 also reaches cameras configured for another subnet, which
the subnet's own broadcast address may not.

On Linux a broadcast to 255.255.255.255 leaves by the interface that holds the socket's own address. So there is one
socket per interface for asking, and one on all addresses for answers to a fixed port.

### 2. A port for answers

Reolink (3000), Hanwha (7711), Panasonic (10669), XMeye (34569) and others answer to a fixed port. The probe needs to
listen there, and to say so if the port is taken: a maker's own tool or a second scan may hold it. Today `open` falls
back silently to a random port. A host firewall blocks these answers too, which is worth a line in the README.

### 3. Cameras in the wrong subnet

A common reason a new camera "can't be found": it has a fixed factory address such as 192.168.1.64, and the network
uses another range. Such cameras still answer broadcast and SADP. This may be the most valuable
technique of all, because a port scan can't do it.

Built so far: a sender outside every network we scan is reported and not probed. With `-s` it is left out, unless
`--local` is given too. The address inside the answer is not kept yet.

- Keep the address **inside** the answer as well as the sender's. `hello.rs` keeps only the sender's.
- If no interface covers it, don't scan its ports. They time out, or worse, the packets go to the default gateway and
  reach an unrelated host with that address.
- Report it with a new state: "found at 192.168.1.64, which this machine can't reach; change its address or add one".
- Bosch cameras broadcast their answer if the asker is in another subnet [bosch], so listening on all addresses matters.
- With `rp_filter=1`, Linux drops packets from senders it has no matching route to, before we see them. We can't change
  that without root, but we can read the setting and warn.
- **Never change a camera's address ourselves.** Many of these protocols can, some without a login. We only ask.

### 4. Listening

Cameras announce themselves when they start: WS-Discovery `Hello`, SSDP `NOTIFY`, mDNS announcements. A
`--listen 60s` option, or `serve` listening all the time, would find a camera as it is plugged in, and is the only
polite way to catch battery cameras during their short time awake. DHCP requests carry useful names, but need port 67
and so root. Reading the router's or DHCP server's lease list is the rootless way.

### 5. Recorders

One address can be many cameras. Report the channels: DHIP and XMeye answers include channel counts, Reolink's
`GetChannelstatus` lists them, and ONVIF lists a profile per channel. The output would need a `channels` list or a
`parent` field, so decide this before the format gets a version number.

### 6. Other subnets

Broadcast, multicast and mDNS stop at the router. Behind one, only these are left: direct questions (WS-Discovery,
DHIP, ODP, Ubiquiti, TP-Link), TCP ports, and reading a recorder's camera list. The alternative is a `zm-discover` on
that network which reports back. The output is already one JSON object per line, which suits that.

### 7. IPv6

Scanning a /64 is impossible, so IPv6 depends on asking: WS-Discovery `ff02::c`, mDNS `ff02::fb`, SSDP `ff02::c`, and all
nodes `ff02::1`. Link-local addresses need the interface in the URL, and it is unknown whether ZoneMinder accepts
that. Every camera considered here also has IPv4, so this comes last.

### 8. TCP ports to add

| Port | What | Check with |
|---|---|---|
| 88, 888 | Foscam RTSP, ONVIF | RTSP `OPTIONS`; ONVIF |
| 34567 | XMeye DVRIP; Bubble also uses it | Header starts `ff`; needs a question that isn't a login |
| 37777 | Dahua SDK | Open port as a hint only |
| 7441, 7447 | UniFi console RTSPS, RTSP | RTSP `OPTIONS` |
| 8557 | DoorBird RTSP | RTSP `OPTIONS` |
| 8089 | ONVIF on some cheap cameras | ONVIF |
| 19443 | Kasa video | HTTPS |
| 20443 | VIGI OpenAPI | HTTPS |

Added so far: 888, and RTSP on 88.

Each port adds time behind a router, where silence costs 1.5 seconds. An answer to a UDP question should add ports for
that one host, as `http_port` already does.

### 9. Time

Measured on this machine, in network namespaces with nobody answering: a /20 of neighbours takes 67 seconds, because the
kernel's neighbour table (1024 entries by default) fills up and has to drain. A /20 behind a router takes 416 seconds,
from the silent ports. Larger networks are scanned a /20 at a time.

## Left out on purpose

- **Hikvision's Ethernet frames** (type 0x8033). SADP also works without IP [sergei], but raw frames need root.
- **Wi-Fi and Bluetooth setup modes.** Finding a camera that isn't on the network yet needs radio access and is the
  maker's app's job.
- **Asking P2P servers.** Looking up device ids at CS2, TUTK or Reolink servers tells a third party about the user's
  cameras. It also resembles the scanning that these networks were abused for.
- **Cloud accounts** (Ring, Nest, Tuya, Wyze, Xiaomi). go2rtc does that. We could name the camera and point there.
- **Anything that changes a camera:** activating, setting an address, resetting a password.

## Rules for every new probe

1. It asks once or twice and never logs in, starts a session or changes anything.
2. The answer must be recognised by its content, never just by its port. Ports 3000, 9999 and 10000 belong to many
   other programs.
3. Brands that also sell other things (TP-Link, Ubiquiti, HomeKit, Matter) need a device type that says camera.
4. An answer proves the **protocol's** maker, not the label on the camera. The factory login rule in `vendors.toml` has
   to be decided for each protocol: Hikvision's and Dahua's are used by dozens of brands.
5. Every parser gets a fuzz target and a seed, as `hello` has.
6. Unknown devices receive our packets too. Industrial equipment can be fragile, so keep the professional makers' probes
   to one round, and consider making them optional.

### Licences

As with ZoneMinder, write from the protocol, not from the source. Of the programs read here, go2rtc, python-dvr,
pppp-dissector and DahuaConsole are MIT-style; neolink is AGPL-3.0, python-kasa GPL-3.0, UniversalScanner LGPL-3.0. nmap
and Hanwha's tool have licences of their own: take facts from those, never code.

## Suggested order

| Step | What | Why here |
|---|---|---|
| 1 | [Fix first](#fix-first): SADP by broadcast, RTSP on 88, Dahua 5050 | Small, and improves what users already rely on |
| 2 | Engine: broadcast, answer ports, address inside the answer, "wrong subnet" state | Everything later needs it |
| 3 | mDNS and SSDP | Standards; many makers at once |
| 4 | Reolink, XMeye, TP-Link (both), Hanwha | The most common home cameras, with streams ZoneMinder can read |
| 5 | "Needs go2rtc" in the output, with the kind of address to use | Makes Tapo, Kasa, XMeye and HomeKit results useful |
| 6 | PPPP and VStarcam | Identify only: no stream for ZoneMinder |
| 7 | Bosch, Ubiquiti, Vivotek, Foscam, Panasonic, Sony, VIGI | Cheap once step 2 exists |
| 8 | Recorder channels, `--listen` | Changes the output format or how it runs |
| 9 | IPv6 | Little gain today |

Steps 2 to 4 are the core of the phase. Steps 6 to 9 can each wait or be dropped.

## To settle with real cameras

- [ ] Does any Hikvision camera answer SADP sent directly to it?
- [ ] Which Hanwha question works: 1 or 6? One source says 6 gets answers from many unrelated devices.
- [ ] Do Tapo cameras answer on 20002, 20004 or both, and with the cloud turned off?
- [ ] Is VIGI's ODP plain UDP, and do its cameras also answer on 20002?
- [ ] Does Reolink answer `aa aa 00 00` on current firmware, NVRs included?
- [ ] Do Lorex, Amcrest and Imou answer DHIP? They use Dahua hardware, but nobody confirms it.
- [ ] The names of the two new Axis mDNS services.
- [ ] Does Uniview really need source port 3705?

The simulated cameras can test our parsers, but not these: they would only repeat our own assumptions. Useful
substitutes are packet captures from users, and the sample answers in UniversalScanner and python-kasa.

## Sources

All read 2026-12-26.

| Key | Source |
|---|---|
| [zm] | ZoneMinder 1.39.62 snapshot of 2026-12-19: `src/zm_ffmpeg_camera.cpp`, `src/zm_monitor_go2rtc.cpp`, `web/skins/classic/views/monitorprobe.php`, `definemonitor_source.rst` |
| [go2rtc] | <https://github.com/AlexxIT/go2rtc> d9f8b7a |
| [neolink] | <https://github.com/QuantumEntangledAndy/neolink> 6e05e78, `dissector/udp.md` |
| [python-dvr] | <https://github.com/OpenIPC/python-dvr> ab17910, `DeviceManager.py` |
| [kasa] | <https://github.com/python-kasa/python-kasa> 44bf98c, `kasa/discover.py` and the `smartcam` samples |
| [pppp] | <https://github.com/magicus/pppp-dissector> 3ea9a72, `PPPP.md` |
| [palant] | <https://palant.info/2025/11/05/an-overview-of-the-pppp-protocol-for-iot-cameras/> |
| [sonoff] | <https://github.com/EpicLPer/Sonoff_GK-200MP2-B_Dump/wiki/Infodump>, search extract only |
| [dahuaconsole] | <https://github.com/mcw0/DahuaConsole> e0fe598, `net.py` |
| [us2] | <https://github.com/hellsun77/UniversalScanner-2> c50ce18, a fork; the original repository could not be fetched |
| [bosch] | [RCP+ documentation](https://download.catalogosicurezza.com/DOWNLOAD/Bosch/Software/TVCC/Prodotti_IP/FIRMWARE/ENCODER%20e%20Decoder/VIPX1XF/CPP3_FW_5_73_0046_Software_CPP3_H.264_5.73.0046_all_11019363339/rcpdoc.htm) from firmware 5.73, "Autodetecting Devices" |
| [vigi] | [VIGI IPC Open API 1.3](https://static.tp-link.com/upload/manual/2026/202607/20260715/VIGI%20IPC%20Open%20API%20DocumentV1.3.pdf), section 3 |
| [hanwha] | [Device Manager white paper](https://upload.hanwhavision.com/hanwha-global/wp-content/uploads/2024/01/240105_Device-Manager_White-Paper_EN.pdf), ports only, search extract. Hanwha's own port list says 7701 is TCP |
| [ha-reolink] | <https://github.com/xannor/ha_reolink_discovery>, `core.py` |
| [wisenet] | <https://github.com/melchi45/wisenet-camera-discovery> 67fef1d |
| [nozomi] | [Discovery Strategies Reference Guide](https://technicaldocs.nozominetworks.com/out/pdf-output/Discovery%20Strategies-Reference%20Guide.pdf), 2026-08-17: ports, packet sizes and fields |
| [nmap] | <https://github.com/nmap/nmap/blob/master/scripts/ubiquiti-discovery.nse> |
| [axis-mdns] | <https://www.axis.com/for-developers/news/mdns-service> |
| [ha] | Home Assistant `homeassistant/generated/zeroconf.py`, branch `dev` |
| [matter] | <https://github.com/project-chip/connectedhomeip>, `src/lib/dnssd/TxtFields.h`; and [Google's primer](https://developers.home.google.com/matter/primer/commissionable-and-operational-discovery). The device type number is from a blog |
| [cvkit] | <https://github.com/cvkitio/cameras> 2ba2d1f. Marks its own unverified entries |
| [hiktool] | <https://github.com/cameronnewman/hikvision-tooling>, README |
| [sergei] | <https://sergei.nz/reverse-engineering-hikvision-sadp-tool/> |
| [bairelay] | <https://docs.rs/crate/bairelay/1.1.2/source/docs/cloud-interception.md>, search extract only |

GigE Vision's packet is from search extracts of pyGigEVision and a protocol write-up. The standard itself wasn't read.
