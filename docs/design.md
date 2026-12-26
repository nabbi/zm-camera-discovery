# Not built yet

What the code does is described in the [README](../README.md) and in the code. This is the rest.

## Discovery

- [discovery-research.md](discovery-research.md) says which discovery protocols are built, which are not, and
  what has to be settled with real cameras.
- Reolink: the channels of an NVR, as `neolink://NVR?channel=N`, and battery cameras that sleep.
- Video devices that aren't on USB, such as PCI capture cards, and the inputs of USB capture devices. Every device
  is taken to be a camera on input 0.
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
2. Once that has proved itself, remove the old probes, `arp-scan` and the polkit rule. The probe
   for local `/dev/video*` devices stays until this one also finds those that aren't on USB.

ZoneMinder is GPL-2.0-or-later. Its code may be combined into this project, but that would rule out ever offering
this one under another licence. So write from the protocols, not from its source.
