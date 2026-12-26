# Not built yet

## Discovery

- Reporting that a camera needs go2rtc, and with which kind of address.
- Recorders: a report per channel. For Reolink, `neolink://NVR?channel=N`. This changes the output format.
- Listening for cameras that announce themselves, which would also catch battery cameras while they are awake.
- More protocols: VIGI, scrambled PPPP, the new Axis mDNS services, Matter, and
  [others](discovery-research.md#not-built).
- Video devices that aren't on USB, such as PCI capture cards, and the inputs of USB capture devices. Every device is
  taken to be a camera on input 0.
- IPv6, and RTSP over TLS.
- Tests with real IP cameras: [what they have to settle](discovery-research.md#to-settle-with-real-cameras). The list of
  TCP ports also comes from general knowledge and needs checking.

## Web page

`zm-discover serve`: the same events over HTTP as they happen, with a small page. Loopback only unless told otherwise,
and a cargo feature so that packagers can leave it out. The `started` event should carry a format version before
anything relies on the output.

## In ZoneMinder

1. Add Monitors runs `zm-discover` when it is installed, and the old probe otherwise. It runs as a separate program,
   with arguments as an array and passwords on standard input, never in arguments. ZoneMinder keeps its own permission
   checks.
2. Once that has proved itself, remove the old probes, `arp-scan` and the polkit rule. The probe for local `/dev/video*`
   devices stays until this one also finds those that aren't on USB.
