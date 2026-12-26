# Sourced by the other scripts: simulated cameras on private Docker networks.
# Only containers and networks labelled $id are ever touched.
set -u
net=${net:-10.213.77}
simulator=${1:?usage: $0 CAMERA_SIMULATOR, the directory that holds camsim/}
id=zmcd-lab-$$
out=$(mktemp -d)
chmod 755 "$out"
bad=0
cleanup() {
  docker rm -f $(docker ps -aq --filter "label=$id") >/dev/null 2>&1
  docker network rm $(docker network ls -q --filter "label=$id") >/dev/null 2>&1
  rm -rf "$out"
}
trap cleanup EXIT
is() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got '$2', want '$3'"; bad=1; fi; }

image=zmcd-camsim:lab
docker build -q -t $image -f "$simulator/camsim/Containerfile" "$simulator/camsim" >/dev/null || exit 1
cargo build -q --release || exit 1
docker network create --internal --label "$id" --subnet $net.0/24 "$id" >/dev/null || exit 1
bridge=br-$(docker network inspect -f '{{.Id}}' "$id" | cut -c1-12)

lowport="--sysctl net.ipv4.ip_unprivileged_port_start=0"
camsim() { docker run -d --label "$id" --tmpfs /tmp --read-only --cap-drop ALL "$@" $image >/dev/null || bad=1; }
cam() { # last octet, MAC prefix or -, docker options...
  local ip=$1 mac=$2; shift 2
  [ "$mac" = - ] && mac= || mac="--mac-address $mac:00:00:$ip"
  camsim --name "$id-$ip" --network "$id" --ip "$net.$ip" $mac $lowport "$@"
}
v() { echo "-e CAMSIM_VENDOR=$1 -e CAMSIM_PASSWORD=$2 -e CAMSIM_USERNAME=${3:-admin}"; }
tool() { docker run -d --no-healthcheck --label "$id" --entrypoint "$1" "${@:2}"; }

start_cameras() {
  cam 11 04:03:12 $(v hikvision 12345)
  cam 12 04:03:12 $(v hikvision Changed-1)
  cam 13 60:fb:00 $(v reolink Changed-1)
  cam 14 9c:14:63 $(v dahua admin)
  cam 15 00:40:8c $(v axis pass root)
  cam 16 f0:a7:31 $(v onvif Changed-1)
  cam 17 - $(v generic Changed-1)
  cam 18 60:fb:00 $(v baichuan Changed-1)
  # Not cameras: a web server, and a host with nothing open.
  tool python3 --network "$id" --ip $net.30 $image -m http.server 80 >/dev/null
  tool sleep --network "$id" --ip $net.31 $image 600 >/dev/null
}
wait_healthy() { # how many
  local up
  for _ in $(seq 60); do
    up=$(docker ps --filter "label=$id" --filter health=healthy -q | wc -l)
    [ "$up" -ge "$1" ] && break
    sleep 1
  done
  is "$1 simulated cameras are up" "$up" "$1"
}
