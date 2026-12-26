#!/bin/bash
# Discovery protocols, motion JPEG, large networks and wrong addresses, against simulated cameras.
# Needs jq, python3 and unprivileged user namespaces; no root, no Docker. Takes about four minutes.
# Everything happens in network namespaces of its own, with no way to a real network.
cd "$(dirname "$0")/.." || exit 1
if [ -z "${inside:-}" ]; then
  cargo build -q --release || exit 1
  inside=1 exec unshare -rnm --pid --fork --kill-child --mount-proc "$0"
fi
set -u
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
bad=0
is() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got '$2', want '$3'"; bad=1; fi; }

# The cameras live in a second namespace, at the other end of two cables.
unshare -n sleep 1200 & far=$!
until [ "$(readlink /proc/$far/ns/net)" != "$(readlink /proc/$$/ns/net)" ]; do sleep 0.1; done
cams() { nsenter -t $far -n "$@"; }
for n in 0 1; do
  ip link add eth$n type veth peer name cam$n netns $far
  ip link set eth$n up
  cams ip link set cam$n up
done
ip link set lo up
cams ip link set lo up
ip addr add 10.50.0.1/16 dev eth0
ip addr add 10.51.0.1/24 dev eth1
# Nobody is there. It is what makes answers from foreign addresses pass the kernel's checks, as at home.
ip route add default via 10.50.0.2
for a in 1.{11..29} 17.16; do cams ip addr add 10.50.$a/16 dev cam0; done
cams ip addr add 10.51.0.18/24 dev cam1
cams ip addr add 192.168.1.64/24 dev cam0
cams python3 tests/makers.py >"$out/cameras" 2>&1 &
for _ in $(seq 50); do grep -q ready "$out/cameras" && break; sleep 0.1; done
is "the simulated cameras are up" "$(cat "$out/cameras")" ready

discover=${CARGO_TARGET_DIR:-target}/release/zm-discover
scan() { "$discover" scan --no-usb --no-zoneminder --attempts-file "$out/attempts" "$@"; }
get() { jq -r --arg ip "$2" "select(.event==\"camera\" and .ip==\$ip) | $3" "$out/$1"; }
cameras() { jq -r 'select(.event=="camera").ip' "$out/$1" | sort -V | xargs; }

scan >"$out/1" || bad=1
is "by default only part of an attached /16 is scanned" "$(jq -c 'select(.event=="started").networks' "$out/1")" \
  '["10.50.0.0/22","10.51.0.0/24"]'
is "and no time warning is given" "$(grep -c 'could take' "$out/1")" 0
is "each camera is listed once; web server, plug and media server never" "$(cameras 1)" \
  "$(echo 10.50.1.{11..14} 10.50.1.{16..22} 10.50.1.{24..26} 10.50.1.{28,29} 10.51.0.18 192.168.1.64)"

found() { # what, address, vendor, protocol, model, activated
  is "$1" "$(get 1 "$2" '"\(.confidence) \(.vendor) \(.protocols|join(",")) \(.model) \(.activated)"')" "confirmed $3 $4 $5 $6"
}
found "Hikvision by SADP, multicast only" 10.50.1.11 hikvision sadp DS-2CD2042WD-I false
found "Hikvision by SADP, broadcast only" 10.50.1.16 hikvision sadp DS-2CD2143G0-I true
found "Dahua by DHIP, direct only" 10.50.1.12 dahua dhip IPC-HFW1230S null
found "Dahua by its old protocol" 10.50.1.17 dahua dahua IPC-HF3100N null
found "Reolink" 10.50.1.18 reolink reolink null null
found "XMeye" 10.50.1.19 xiongmai xmeye null null
found "older Hanwha" 10.50.1.20 hanwha hanwha SNV-6084 null
found "newer Hanwha, no password yet" 10.50.1.21 hanwha hanwha XNV-6080RSA false
found "TP-Link Tapo" 10.50.1.22 tplink tplink C100 true
found "TP-Link Kasa" 10.50.1.28 tplink kasa "EC60(US)" null
found "HomeKit camera" 10.50.1.24 null homekit "Cam X" null
found "PPPP" 10.50.1.29 null pppp null null
is "names and serial numbers" "$(get 1 10.50.1.18 '"\(.name) \(.serial)"') $(get 1 10.50.1.29 .serial)" \
  "Garage 95270000YGAKNWKJ VSTC-123456-ABCDE"
is "RTSP on a port that only mDNS names" "$(get 1 10.50.1.25 '"\(.open_ports|contains([7555])) \(.streams[0].url) \(.streams[0].verified)"')" \
  "true rtsp://10.50.1.25:7555/ true"
is "Axis by its UPnP description" "$(get 1 10.50.1.26 '"\(.vendor) \(.model)"')" "axis P3245-LV"
is "questions go out of every interface" "$(get 1 10.51.0.18 '"\(.vendor) \(.name)"')" "reolink Shed"
is "a camera with an address of another network is listed, not probed" \
  "$(get 1 192.168.1.64 '"\(.confidence) \(.vendor) \(.model) \(.wrong_subnet) \(.open_ports|length)"')" \
  "confirmed hikvision DS-2CD1021-I true 0"
is "no other camera is said to be on another network" \
  "$(jq -r 'select(.event=="camera" and .wrong_subnet).ip' "$out/1" | xargs)" 192.168.1.64
is "ESP32 camera" "$(get 1 10.50.1.13 '"\(.vendor) \(.streams[0].url) \(.streams[0].verified)"')" \
  "esp32cam http://10.50.1.13:81/stream true"
is "bare motion JPEG" "$(get 1 10.50.1.14 '"\(.confidence) \(.streams[0].url)"')" "confirmed http://10.50.1.14:8081/"
is "no camera got a login" "$(jq -s '[.[]|select(.event=="camera" and .login.source!=null)]|length' "$out/1")" 0

python3 -c 'import socket, time
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("", 3000)); time.sleep(600)' & holder=$!
sleep 1
scan -s 10.51.0.0/24 >"$out/2" || bad=1
is "a port in use gives a warning" \
  "$(jq -r 'select(.event=="warning" and (.message|test("reolink.*3000";"i")))|.event' "$out/2")" warning
# The one camera there is Reolink, so it is missed now.
is "nothing outside the named subnet is reported" "$(cameras 2)" ""
kill $holder

scan -s 10.50.0.0/19 >"$out/0" 2>&1
is "a /19 is refused without --large" "$? $(grep -c 'could take.*--large' "$out/0")" "1 1"
scan --large -s 10.50.0.0/19 >"$out/3" || bad=1
is "with --large it warns about the time" \
  "$(jq -r 'select(.event=="warning" and (.message|contains("could take")))|.event' "$out/3")" warning
is "mjpg-streamer in a later block" "$(get 3 10.50.17.16 '"\(.vendor) \(.streams[0].url)"')" \
  "mjpgstreamer http://10.50.17.16:8080/?action=stream"
is "each camera is still listed once" "$(cameras 3 | tr ' ' '\n' | uniq -d)" ""

is "every question was well formed, and no session was opened" "$(grep -v ready "$out/cameras" | sort | uniq -c | head -5)" ""
for n in 1 2 3; do jq -r 'select(.event=="finished")|"scan: \(.hosts) hosts, \(.cameras) cameras, \(.elapsed_ms) ms"' "$out/$n"; done
[ $bad = 0 ] || jq -c 'if .event=="camera" then {ip,confidence,vendor,model,protocols,open_ports,wrong_subnet,evidence} else . end' "$out"/[12]
exit $bad
