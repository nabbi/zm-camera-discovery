#!/bin/bash
# End to end against simulated cameras, on a private Docker network.
#   tests/lab.sh CAMERA_SIMULATOR
# Touches only its own containers and networks, and never scans anything else.
cd "$(dirname "$0")/.." || exit 1
. tests/cameras.sh

start_cameras

# .19 has only HTTPS, with its own certificate: a TLS proxy shares the camera's network.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=camera -keyout "$out/key" -out "$out/crt" 2>/dev/null
cat "$out/key" "$out/crt" >"$out/tls.pem"; chmod 644 "$out/tls.pem"
cam 19 04:03:12 $(v hikvision 12345) -e CAMSIM_HTTP_PORT=8091
tool python3 --network "container:$id-19" -v "$out/tls.pem:/tls.pem:ro" -v "$PWD/tests/tls-proxy.py:/p.py:ro" \
  $image /p.py /tls.pem 443 8091 >/dev/null

# .20 has a camera maker's MAC address, and RTSP on a port nobody would guess.
tool python3 --network "$id" --ip 10.213.77.20 --mac-address 04:03:12:00:00:20 -v "$PWD/tests/tls-proxy.py:/p.py:ro" \
  $image /p.py - 10999 10.213.77.17:554 >/dev/null

# .78.21 is behind a router: no ARP, no multicast. The scanner runs in a container on .77.
docker network create --internal --label "$id" --subnet 10.213.78.0/24 "$id-far" >/dev/null || exit 1
root="--user 0 --cap-add NET_ADMIN"
docker create --label "$id" --name "$id-router" --network "$id" --ip 10.213.77.2 --sysctl net.ipv4.ip_forward=1 \
  --entrypoint sleep $image 600 >/dev/null
docker network connect --ip 10.213.78.2 "$id-far" "$id-router" && docker start "$id-router" >/dev/null || bad=1
tool sh --name "$id-far21" --network "$id-far" --ip 10.213.78.21 $root $lowport $image \
  -c 'ip route add 10.213.77.0/24 via 10.213.78.2 && exec sleep 600' >/dev/null
camsim --network "container:$id-far21" $(v hikvision 12345)
mkdir "$out/bin"
cp target/release/zm-discover $(ldd target/release/zm-discover | grep -oE '/[^ ]+') "$out/bin/"
tool sh --name "$id-scanner" --network "$id" --ip 10.213.77.3 $root -v "$out/bin:/b:ro" $image \
  -c 'ip route add 10.213.78.0/24 via 10.213.77.2 && exec sleep 600' >/dev/null
wait_healthy 10

scan() { target/release/zm-discover scan --no-usb -i "$bridge" --attempts-file "$out/attempts" "$@"; }
scan --all >"$out/1" || bad=1
get() { jq -r --arg ip "10.213.77.$2" "select(.event==\"camera\" and .ip==\$ip) | $3" "$out/$1"; }

for n in 11 12 13 14 15 16 18 19; do is "camera .$n confirmed" "$(get 1 $n .confidence)" confirmed; done
is "RTSP-only camera .17 found" "$(get 1 17 .confidence)" likely
is "Baichuan-only camera .18 found by its protocol" "$(get 1 18 '.protocols|join(",")')" baichuan
is "web server .30 is not a camera" "$(get 1 30 .confidence)" none
is "silent host .31 is not listed" "$(get 1 31 .confidence)" ""
is "every camera has a MAC address" "$(jq -s '[.[]|select(.event=="camera" and .mac==null)]|length' "$out/1")" 0

for n in "11 hikvision" "12 hikvision" "13 reolink" "14 dahua" "15 axis" "16 tplink" "17 null" "18 reolink" "19 hikvision"; do
  set -- $n; is "maker of .$1" "$(get 1 "$1" .vendor)" "$2"
done
for n in 11 14 15 19; do
  is "factory login accepted on .$n" "$(get 1 $n '"\(.login.state) \(.login.factory_default) \(.login.failed_attempts)"')" "accepted true 0"
  is "streams verified on .$n" "$(get 1 $n '(.streams|length>0) and (.streams|all(.verified))')" true
done
is "ONVIF details on .11" "$(get 1 11 '"\(.model) \(.streams[0].width)x\(.streams[0].height) ptz=\(.ptz)"')" "DS-2DE2A404IW-DE3 1280x720 ptz=true"
is "changed password on .12: one login, refused" "$(get 1 12 '"\(.login.state) \(.login.failed_attempts)"')" "rejected 1"
is "no login sent to .16, none is known" "$(get 1 16 '"\(.login.state) \(.login.failed_attempts)"')" "not_tried 0"
# Its stream paths can't be guessed, so whether it wants a login is unknown.
is "no login sent to .17, maker unknown" "$(get 1 17 '"\(.login.state) \(.login.failed_attempts)"')" "unknown 0"
is ".18 comes with the address ZoneMinder needs" "$(get 1 18 '"\(.streams[0].url) \(.login.state)"')" "neolink://10.213.77.18 not_tried"

scan >"$out/2" || bad=1
is "second scan sends .12 no login" "$(get 2 12 '"\(.login.state) \(.login.failed_attempts)"')" "not_tried 0"
is "second scan finds the same cameras" "$(jq -r 'select(.event=="camera").ip' "$out/2" | sort | xargs)" \
  "$(jq -r 'select(.event=="camera" and .confidence!="none").ip' "$out/1" | sort | xargs)"

echo Changed-1 | scan -u admin --no-login 10.213.77.13 >"$out/3" || bad=1
for n in 12 16; do is "supplied login accepted on .$n" "$(get 3 $n .login.state)" accepted; done
is "--no-login respected on .13" "$(get 3 13 '"\(.login.state) \(.login.failed_attempts)"')" "not_tried 0"
is "no password in any output" "$(cat "$out"/[123] | grep -cE 'Changed-1|12345"')" 0

target/release/zm-discover inspect 10.213.77.15 --attempts-file "$out/attempts" >"$out/4" || bad=1
is "inspect one address" "$(get 4 15 .vendor)" axis

is "camera .20 found on an unusual port" "$(get 1 20 '"\(.confidence) \(.open_ports|join(",")) \(.evidence[0])"')" \
  "likely 10999 also has open ports 10999"
is "and that leads to no login" "$(get 1 20 '"\(.vendor) \(.login.failed_attempts)"')" "null 0"
is "no other host had all its ports checked" \
  "$(jq -r 'select(.event=="camera" and (.evidence|any(startswith("also has open")))).ip' "$out/1" | xargs)" 10.213.77.20
is "HTTPS-only camera .19: ONVIF over TLS" "$(get 1 19 '"\(.onvif_url) \(.model)"')" \
  "https://10.213.77.19/onvif/device_service DS-2DE2A404IW-DE3"
is "MAC address names the company of .15" "$(get 1 15 '.mac_vendor|ascii_downcase|contains("axis")')" true

is "the far network is only reachable through the router" \
  "$(docker exec "$id-scanner" ip route get 10.213.78.21 | grep -o 'via [0-9.]*')" "via 10.213.77.2"
docker exec "$id-scanner" /b/ld-linux-x86-64.so.2 --library-path /b /b/zm-discover scan -s 10.213.78.0/24 \
  --attempts-file /tmp/attempts >"$out/5" || bad=1
far() { jq -r "select(.event==\"camera\" and .ip==\"10.213.78.21\") | $1" "$out/5"; }
is "camera behind a router confirmed" "$(far '"\(.confidence) \(.vendor) mac=\(.mac)"')" "confirmed hikvision mac=null"
is "it answered ONVIF discovery through the router" "$(far '.evidence|index("answered ONVIF discovery")!=null')" true
is "its factory login and streams work" "$(far '"\(.login.state) \([.streams[]|select(.verified)]|length)"')" "accepted 2"
is "nothing outside the named subnet is reported" "$(jq -r 'select(.event=="camera").ip' "$out/5" | grep -vc '^10.213.78.')" 0
jq -r 'select(.event=="finished")|"scan: \(.hosts) hosts, \(.cameras) cameras, \(.elapsed_ms) ms"' "$out/1"
[ $bad = 0 ] || cat "$out/1" "$out/5"
exit $bad
