#!/bin/bash
# ZoneMinder's own probes and zm-discover on the same simulated cameras.
#   tests/compare.sh CAMERA_SIMULATOR ZONEMINDER_CHECKOUT [REF, default HEAD]
# "Plays" means ffprobe opened the reported stream with the reported login.
cd "$(dirname "$0")/.." || exit 1
zm=${2:?usage: $0 CAMERA_SIMULATOR ZONEMINDER_CHECKOUT [REF]} ref=${3:-HEAD}
net=10.213.79
. tests/cameras.sh
docker build -q -t zmcd-old-probe:lab -f tests/old-probe/Containerfile tests/old-probe >/dev/null || exit 1

src=$out/zm; mkdir -p "$src/lib/ZoneMinder"
show() { git -C "$zm" show "$ref:$1"; }
show web/includes/monitor_probe.php >"$src/monitor_probe.php" && show misc/MacVendors.json >"$src/MacVendors.json" || exit 1
echo '<?php' | tee "$src/networks.php" >"$src/Manufacturer.php"
show web/includes/functions.php | awk '/^function get_(networks|subnets)\(/{p=1} p{print} /^}/{p=0}' >>"$src/networks.php"
git -C "$zm" archive "$ref" onvif/modules/lib onvif/proxy/lib | tar -x -C "$src" || exit 1
show scripts/ZoneMinder/lib/ZoneMinder/ONVIF.pm.in >"$src/lib/ZoneMinder/ONVIF.pm"
show scripts/ZoneMinder/lib/ZoneMinder/Base.pm.in | sed 's/@[A-Z_]*@/0/g' >"$src/lib/ZoneMinder/Base.pm"
show scripts/zmonvif-probe.pl.in | sed 's/@EXTRA_PERL_LIB@//; s|@PERL_EXECUTABLE@|/usr/bin/perl|' >"$src/zmonvif-probe.pl"
chmod -R a+rX "$src"

start_cameras
wait_healthy 8
old() {
  docker run --rm --label "$id" --network "$id" -v "$src:/zm:ro" \
    -v "$PWD/tests/old-probe/run.php:/run.php:ro" zmcd-old-probe:lab "$@"
}
t0=$(date +%s%N)
old php /run.php >"$out/php" 2>"$out/php.err" || { echo "FAIL the old network probe ran"; tail -3 "$out/php.err"; bad=1; }
t1=$(date +%s%N)
old perl -I/zm/lib -I/zm/onvif/modules/lib -I/zm/onvif/proxy/lib /zm/zmonvif-probe.pl probe 1.1,1.2 eth0 \
  >"$out/onvif" 2>"$out/onvif.err" || { echo "FAIL the old ONVIF probe ran"; tail -3 "$out/onvif.err"; bad=1; }
t2=$(date +%s%N)
target/release/zm-discover scan --no-usb -i "$bridge" --show-passwords --attempts-file "$out/a" >"$out/new" || bad=1
t3=$(date +%s%N)

plays() { # reads url<TAB>user<TAB>pass, prints the addresses whose stream opens
  while IFS=$'\t' read -r url user pass; do
    case $url in *@*|'') ;; *) [ -n "$user" ] && url=${url/:\/\//:\/\/$user:$pass@} ;; esac
    ip=$(grep -oE '10\.213\.79\.[0-9]+' <<<"$url" | head -1)
    [ -n "$ip" ] && docker run --rm --label "$id" --network "$id" --entrypoint timeout $image 8 ffprobe -v error \
      -rtsp_transport tcp -show_entries stream=codec_type "$url" </dev/null 2>/dev/null | grep -q video && echo "$ip" &
  done
  wait
}
jq -r '[.url,.user//"",.pass//""]|@tsv' "$out/php" | plays | sort -u >"$out/php.plays"
jq -r 'select(.event=="camera")|.login as $l|.streams[]|[.url,$l.username//"",$l.password//""]|@tsv' "$out/new" |
  plays | sort -u >"$out/new.plays"

# Again, now that the owner gives each tool the login of cameras 12, 13, 16, 17 and 18.
old php /run.php admin Changed-1 >"$out/php2" 2>/dev/null
jq -r '[.url,.user//"",.pass//""]|@tsv' "$out/php2" | plays | sort -u >"$out/php2.plays"
while read -r x; do
  old perl -I/zm/lib -I/zm/onvif/modules/lib -I/zm/onvif/proxy/lib /zm/zmonvif-probe.pl profiles "$x" 1.2 admin Changed-1 \
    </dev/null 2>/dev/null | grep -oE 'rtsp://.*' | sed 's/$/\tadmin\tChanged-1/' &
done < <(grep -oE 'http://[^, ]+' "$out/onvif" | sort -u) >"$out/onvif2"
wait
plays <"$out/onvif2" | sort -u >"$out/onvif2.plays"
echo Changed-1 | target/release/zm-discover scan --no-usb -i "$bridge" --show-passwords -u admin >"$out/new2" || bad=1
jq -r 'select(.event=="camera")|.login as $l|.streams[]|[.url,$l.username//"",$l.password//""]|@tsv' "$out/new2" |
  plays | sort -u >"$out/new2.plays"

jq -r .ip "$out/php" | sort -u >"$out/php.ips"
grep -oE '10\.213\.79\.[0-9]+' "$out/onvif" | sort -u >"$out/onvif.ips"
jq -r 'select(.event=="camera").ip' "$out/new" | sort -u >"$out/new.ips"

cams() { grep -cE '\.1[1-8]$' "$1"; }
others() { grep -vcE '\.1[1-8]$' "$1"; }
row() { printf '%-20s %-14s %-13s %-17s %-20s %s\n' "$@"; }
row "" "cameras of 8" "not cameras" "plays, no login" "plays, login given" seconds
row "old network probe" "$(cams "$out/php.ips")" "$(others "$out/php.ips")" "$(wc -l <"$out/php.plays")" "$(wc -l <"$out/php2.plays")" $(((t1 - t0) / 1000000000))
row "old ONVIF probe" "$(cams "$out/onvif.ips")" "$(others "$out/onvif.ips")" - "$(wc -l <"$out/onvif2.plays")" $(((t2 - t1) / 1000000000))
row "zm-discover" "$(cams "$out/new.ips")" "$(others "$out/new.ips")" "$(wc -l <"$out/new.plays")" "$(wc -l <"$out/new2.plays")" $(((t3 - t2) / 1000000000))
for f in php php2 onvif2 new new2; do echo "plays, $f: $(xargs <"$out/$f.plays")"; done

is "zm-discover finds every camera" "$(cams "$out/new.ips")" 8
is "zm-discover lists nothing else" "$(others "$out/new.ips")" 0
for f in php onvif; do
  is "every camera of the old $f probe is found by the new one" \
    "$(grep -E '\.1[1-8]$' "$out/$f.ips" | comm -23 - "$out/new.ips" | xargs)" ""
done
is "every stream that played before still does" "$(comm -23 "$out/php.plays" "$out/new.plays" | xargs)" ""
is "and with a login given" "$(sort -u "$out/php2.plays" "$out/onvif2.plays" | comm -23 - "$out/new2.plays" | xargs)" ""
is "the old ONVIF probe found cameras at all" "$([ -s "$out/onvif.ips" ] && echo yes)" yes
is "and read streams with a login" "$([ -s "$out/onvif2.plays" ] && echo yes)" yes
exit $bad
