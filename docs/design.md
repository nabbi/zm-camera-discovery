# Not built yet

What the code does is described in the [README](../README.md) and in the code. This is the rest.

## Discovery

- mDNS, SSDP, Hikvision SADP (UDP 37020) and Dahua (UDP 37810). Dahua's multicast address is unconfirmed.
- Reolink: the channels of an NVR, as `neolink://NVR?channel=N`, and battery cameras that sleep.
- Cameras that wait for their first password: report them as not activated.
- IPv6, and RTSP over TLS.
- The port list comes from general knowledge and needs checking against real cameras.

## Web page

`zm-discover serve`: the same events over HTTP as they happen, with a small page. Loopback only unless told
otherwise, and a cargo feature so that packagers can leave it out. The `started` event should carry a format
version before anything relies on the output.

## In ZoneMinder

1. Add Monitors runs `zm-discover` when it is installed, and the old probe otherwise. It runs as a separate
   program, with arguments as an array and passwords on standard input, never in arguments. ZoneMinder keeps
   its own permission checks.
2. Once that has proved itself, remove the old probes, `arp-scan` and the polkit rule. Finding local
   `/dev/video*` devices is separate and stays.

ZoneMinder is GPL-2.0-or-later. Its code may be combined into this project, but that would rule out ever offering
this one under another licence. So write from the protocols, not from its source.
