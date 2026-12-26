# Discovery research

How cameras can be found, and where each fact comes from. Researched on 2026-12-26. What the tool speaks today is in
[development.md](development.md#discovery-protocols); what it doesn't is under [Not built](#not-built).

Two questions are easy to mix up:

- **Can we find it?** Which question makes the camera answer on the local network.
- **Can ZoneMinder use it?** Whether there is a stream it can read, directly or through another program.

None of this was tested on a real IP camera. Each claim is marked with how well it is supported:

| Mark | Meaning |
|---|---|
| **A** | The maker's own documentation |
| **B** | Two or more separate sources agree |
| **C** | One implementation or write-up |
| **?** | Unverified, contradictory or a placeholder |

Letters in brackets, such as [bosch], point to [Sources](#sources).

## Not built

Every discovery protocol below is built unless it is listed here. Built means tested with simulated cameras or made-up
answers only.

- mDNS: the two VAPIX services, Matter, `_whistler` and `_http`.
- WS-Discovery: Uniview's source port 3705.
- Makers: VIGI (ODP), 360 Vision, NICE Vision, Tattile, GigE Vision, Tiandy, and scrambled PPPP.
- Saying that a camera [needs go2rtc](#camera-protocols-zoneminder-cant-read).
- [Listening](#listening), [recorder channels](#recorders), [IPv6](#ipv6), and most of the [TCP ports](#tcp-ports-to-add).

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

## Standard protocols

### mDNS / DNS-SD: UDP 5353, 224.0.0.251

One question, many makers, and answers that include the port.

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

- We ask from another port than 5353, with the "unicast reply" bit set, because Avahi usually holds 5353.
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

ONVIF's own discovery. Two refinements are possible:

- **Uniview** (C): one tool sends an extra WS-Discovery question from source port 3705, by multicast and broadcast, for
  Uniview cameras [us2]. It doesn't say why. Worth testing on a real camera only.
- **IPv6:** the group is `ff02::c`. See [IPv6](#ipv6).

## Makers' own protocols

All of these are UDP and need neither root nor a login. "Answer to" is where the reply arrives: *asker* means the port
we asked from, a number means that fixed port.

### Consumer cameras

| Maker | Ask | Question | Answer to | Tells us | Mark |
|---|---|---|---|---|---|
| Hikvision (SADP) | multicast 239.255.255.250:37020, broadcast 37020 | XML `Probe` with an id | 37020 | Model, serial, MAC, HTTP port, whether set up | C [hiktool] [sergei] |
| Dahua (DHIP) | multicast 239.255.255.251:37810, broadcast 37810 | JSON | 37810 | Model, serial, MAC, HTTP port | B [dahuaconsole] [us2] |
| Dahua, older | broadcast 5050 | 32 bytes: `a3 01 00 01`, `02` at 16, the rest zeros | 5050 | MAC, model, serial | B [dahuaconsole] [us2] [python-dvr] |
| Reolink | broadcast 2000 | `aa aa 00 00` | 3000 | Name, IP, TCP port, UID | B [neolink] [nozomi] |
| XMeye / Xiongmai | broadcast 34569 | 20 bytes: `ff`, 13 zeros, `fa 05`, 4 zeros | 34569 | JSON after 20 bytes, `NetWork.NetCommon`: name, MAC, serial, HTTP and TCP ports | B [go2rtc] [python-dvr] |
| TP-Link Tapo, new Kasa | broadcast 20002 and 20004 | 16-byte header, then JSON with an RSA public key; CRC-32 in the header | asker | `device_type` = `SMART.IPCAMERA`, model, MAC, firmware, `factory_default` | C, but well tested [kasa] |
| TP-Link, old Kasa | broadcast 9999 | JSON under their XOR cipher | asker | `IOT.IPCAMERA`, model, MAC | C [kasa] |
| TP-Link VIGI (ODP) | 23001, and 5001 before setup; broadcast or direct | 16-byte header, operation 1, CRC-32 with magic `77805d05` | not stated | IP, MAC, port, whether set up | A [vigi]; that it is UDP is our inference |
| Hanwha / Wisenet | broadcast 7701 | Mostly zeros, first byte 1 (older) or 6 (extended, 334 bytes) | 7711 | IP, MAC, model | Ports A, layout C [hanwha] [wisenet] [us2] |
| PPPP | broadcast 32108 | `f1 30 00 00` | asker | `f1 41` and the device id | B [pppp] [sonoff] [go2rtc] |
| VStarcam | broadcast 8600 | `44 48 01 01` | 8600 | IP, model, serial; starts with `44 48 01 08` | C [us2] |
| Foscam | broadcast 10000 | `MO_I` header, 27 bytes | 10000 | IP, model | C [us2] |

- **SADP** may work only by multicast and broadcast. One tool documents that a direct question is "typically rejected or
  silently dropped" [hiktool]. We ask directly too, but it can't be relied on behind a router.
- **DHIP's** group is used by two separate tools, but we found no Dahua document that names it.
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

### Professional cameras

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
- **Vivotek and Foscam share port 10000.** Their answers differ in the first bytes.
- **Ubiquiti** answers include access points and switches. An answer alone must not make a camera: the model has to
  match. Cameras adopted by a UniFi console are viewed through the console, so report that instead of guessing
  `rtsp://CAMERA/s0`.
- **GigE Vision** isn't worth building unless someone asks. ZoneMinder can't read these cameras.

### Not found

No public description turned up for Avigilon, Milesight, Mobotix (MxManagementCenter), Pelco, Grandstream (GS_Search),
Sunell, Zosi or Swann. Most of them do ONVIF. A packet capture of the maker's own tool would be the way in.

## Techniques

### Broadcast

Nearly every maker's protocol needs it. 255.255.255.255 also reaches cameras configured for another subnet, which the
subnet's own broadcast address may not. On Linux such a broadcast leaves by the interface that holds the socket's own
address, so there is one socket per interface for asking, and one on all addresses for answers to a fixed port.

### Cameras in the wrong subnet

A new camera often has a fixed factory address such as 192.168.1.64, while the network uses another range. It still
answers broadcast and SADP, which a port scan can't replace. We go by the sender's address and don't probe it: the
packets would go to the default gateway and could reach an unrelated host.

- Not built: also keeping the address **inside** the answer.
- Bosch cameras broadcast their answer if the asker is in another subnet [bosch], so listening on all addresses matters.
- With `rp_filter=1`, Linux drops packets from senders it has no matching route to, before we see them. We can't change
  that without root, but could read the setting and warn.
- **Never change a camera's address ourselves.** Many of these protocols can, some without a login. We only ask.

### Listening

Cameras announce themselves when they start: WS-Discovery `Hello`, SSDP `NOTIFY`, mDNS announcements. Listening for
those would find a camera as it is plugged in, and is the only polite way to catch battery cameras during their short
time awake. DHCP requests carry useful names, but need port 67 and so root. Reading the router's or DHCP server's lease
list is the rootless way.

### Recorders

One address can be many cameras. DHIP and XMeye answers include channel counts, Reolink's `GetChannelstatus` lists them,
and ONVIF lists a profile per channel. The output would need a `channels` list or a `parent` field, so decide this
before the format gets a version number.

### Other subnets

Broadcast and multicast stop at the router. Behind one, only these are left: direct questions, TCP ports, and reading a
recorder's camera list. The alternative is a `zm-discover` on that network which reports back. The output is already one
JSON object per line, which suits that.

### IPv6

Scanning a /64 is impossible, so IPv6 depends on asking: WS-Discovery `ff02::c`, mDNS `ff02::fb`, SSDP `ff02::c`, and all
nodes `ff02::1`. Link-local addresses need the interface in the URL, and it is unknown whether ZoneMinder accepts
that. Every camera considered here also has IPv4.

### TCP ports to add

| Port | What | Check with |
|---|---|---|
| 34567 | XMeye DVRIP; Bubble also uses it | Header starts `ff`; needs a question that isn't a login |
| 37777 | Dahua SDK | Open port as a hint only |
| 7441, 7447 | UniFi console RTSPS, RTSP | RTSP `OPTIONS` |
| 8557 | DoorBird RTSP | RTSP `OPTIONS` |
| 8089 | ONVIF on some cheap cameras | ONVIF |
| 19443 | Kasa video | HTTPS |
| 20443 | VIGI OpenAPI | HTTPS |

Each port adds time behind a router, where silence costs 1.5 seconds. An answer to a UDP question can add ports for that
one host only. Foscam's are already tried: most HD models serve RTSP on their HTTP port, 88 [cvkit], and ONVIF on 888.

### Time

Measured in network namespaces with nobody answering: a /20 of neighbours takes 67 seconds, because the kernel's
neighbour table (1024 entries by default) fills up and has to drain. A /20 behind a router takes 416 seconds, from the
silent ports.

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
