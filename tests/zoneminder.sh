#!/bin/bash
# Cameras that ZoneMinder already uses: its own schema in MariaDB and MySQL, on a private Docker network.
#   tests/zoneminder.sh CAMERA_SIMULATOR ZONEMINDER_CHECKOUT [REF, default HEAD]
cd "$(dirname "$0")/.." || exit 1
zm=${2:?usage: $0 CAMERA_SIMULATOR ZONEMINDER_CHECKOUT [REF]} ref=${3:-HEAD}
net=10.213.83
. tests/cameras.sh

# ZoneMinder's own Monitors table, and monitors as a user would have made them.
{
  echo 'USE zm; SET FOREIGN_KEY_CHECKS=0;'
  git -C "$zm" show "$ref:db/zm_create.sql.in" |
    sed -n 's/@ZM_MYSQL_ENGINE@/InnoDB/; /^CREATE TABLE `Monitors` (/,/ENGINE=/p'
  cat <<SQL
INSERT INTO Monitors (Id, Name, Type, Path, User, Pass, Deleted) VALUES
  (1, 'Front', 'Ffmpeg', 'rtsp://$net.12:554/Streaming/Channels/101', 'admin', 'Changed-1', 0),
  (2, 'Gate', 'Ffmpeg', 'rtsp://admin:Changed-1@$net.17:554/main', '', '', 0),
  (3, 'Open', 'Ffmpeg', 'rtsp://$net.11/Streaming/Channels/101', '', '', 0),
  (5, 'Gone', 'Ffmpeg', 'rtsp://$net.14/x', 'admin', 'Old-pass', 1),
  (6, 'Stale', 'Ffmpeg', 'rtsp://$net.13/h264Preview_01_main', 'admin', 'Old-pass', 0),
  (7, 'Named', 'Ffmpeg', 'rtsp://cam15.invalid/axis-media/media.amp', 'root', 'pass', 0),
  (9, 'Kit', 'Ffmpeg', 'neolink://$net.18/main', 'admin', 'Changed-1', 0),
  (8, 'Front low', 'Ffmpeg', 'rtsp://$net.12:554/Streaming/Channels/102', 'admin', 'Other-pass', 0);
INSERT INTO Monitors (Id, Name, Type, ONVIF_URL, ONVIF_Username, ONVIF_Password) VALUES
  (4, 'Side', 'Ffmpeg', 'http://$net.16/onvif/device_service', 'admin', 'Changed-1');
SQL
} >"$out/1.sql"
{ cat "$out/1.sql"; echo "CREATE USER tls IDENTIFIED BY 'tls-pw' REQUIRE SSL; GRANT SELECT ON zm.* TO tls;"; } >"$out/2.sql"

mkdir "$out/tls" "$out/sock"; chmod 1777 "$out/sock"
# MariaDB takes over the socket's directory, so give it back before cleaning up.
trap 'docker exec --user 0 "$id-40" chown -R "$(id -u)" /sock 2>/dev/null; cleanup' EXIT
for ca in ca other; do
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=$ca" -keyout "$out/tls/$ca.key" -out "$out/tls/$ca.pem" 2>/dev/null
done
openssl req -newkey rsa:2048 -nodes -subj /CN=db -keyout "$out/tls/db.key" -out "$out/tls/db.csr" 2>/dev/null
openssl x509 -req -in "$out/tls/db.csr" -CA "$out/tls/ca.pem" -CAkey "$out/tls/ca.key" -CAcreateserial -days 2 \
  -extfile <(echo "subjectAltName=IP:$net.40") -out "$out/tls/db.pem" 2>/dev/null
chmod -R a+rX "$out/tls" "$out"/*.sql

db() { # address, image, schema, docker options and -- server options
  local ip=$1 img=$2 sql=$3; shift 3
  docker run -d --label "$id" --name "$id-$ip" --network "$id" --ip "$net.$ip" -v "$sql:/docker-entrypoint-initdb.d/1.sql:ro" \
    -v "$out/tls:/tls:ro" -v "$out/sock:/sock" -e MYSQL_ROOT_PASSWORD=r -e MARIADB_ROOT_PASSWORD=r \
    -e MYSQL_USER=zmuser -e MYSQL_PASSWORD='zm-db#pw' -e MYSQL_DATABASE=zm "$img" "$@" >/dev/null || bad=1
}
db 40 mariadb:11.8 "$out/2.sql" --socket=/sock/db.sock --ssl-ca=/tls/ca.pem --ssl-cert=/tls/db.pem --ssl-key=/tls/db.key
# Strict mode refuses the default that ZoneMinder gives a text column.
db 41 mysql:8.4 "$out/1.sql" --sql-mode=NO_ENGINE_SUBSTITUTION
start_cameras
wait_healthy 8
for ip in 40 41; do
  for _ in $(seq 60); do
    # The servers' first start, which loads the schema, has no network.
    (exec 3<>"/dev/tcp/$net.$ip/3306") 2>/dev/null && break
    [ "$(docker inspect -f '{{.State.Running}}' "$id-$ip")" = true ] || { echo "FAIL database .$ip stopped"; docker logs "$id-$ip" 2>&1 | tail -5; exit 1; }
    sleep 1
  done
done

conf() { # name, host, user, password, more lines
  mkdir -p "$out/$1/conf.d"
  printf 'ZM_DB_TYPE=mysql\nZM_DB_HOST=wrong\nZM_DB_NAME=zm\nZM_DB_USER=%s\nZM_DB_PASS="%s"\n%b' "$3" "$4" "${5:-}" >"$out/$1/zm.conf"
  echo "ZM_DB_HOST = $2" >"$out/$1/conf.d/99-local.conf"
}
ca="ZM_DB_SSL_CA_CERT=$out/tls"
conf tcp "$net.40" zmuser 'zm-db#pw'
conf mysql "$net.41:3306" zmuser 'zm-db#pw'
conf socket "localhost:$out/sock/db.sock" zmuser 'zm-db#pw'
conf tls "$net.40" tls tls-pw "$ca/ca.pem\n"
conf plain "$net.40" tls tls-pw
conf badca "$net.40" tls tls-pw "$ca/other.pem\n"
conf noverify "$net.40" tls tls-pw "$ca/other.pem\nZM_DB_SSL_VERIFY_SERVER_CERT=0\n"
conf denied "$net.40" zmuser wrong-pw

tool_() { target/release/zm-discover "$@"; }
tool_ scan -i "$bridge" --zm-config "$out/tcp/zm.conf" --attempts-file "$out/a" --show-passwords >"$out/r" || bad=1
get() { jq -r --arg ip "$net.$1" "select(.event==\"camera\" and .ip==\$ip) | $2" "$out/r"; }
login='"\(.login.state) \(.login.source) \(.login.failed_attempts)"'
is ".12: login from its columns" "$(get 12 "$login")" "accepted zoneminder 0"
is ".12: both monitors are named" "$(get 12 '[.monitors[]|"\(.id) \(.name)"]|join(", ")')" "1 Front, 8 Front low"
is ".17: login and path from its URL" "$(get 17 "$login")" "accepted zoneminder 0"
is ".17: unknown make, yet its stream works" "$(get 17 '"\(.confidence) \(.streams[0].verified)"')" "confirmed true"
is ".16: only an ONVIF login is stored" "$(get 16 "$login")" "accepted zoneminder 0"
is ".11: in use without a login, so no factory one" "$(get 11 "$login")" "not_tried null 0"
is ".13: stale login refused once, nothing else sent" "$(get 13 "$login")" "rejected zoneminder 1"
is ".18: a neolink monitor is recognised" "$(get 18 '"\(.monitors[0].name) \(.streams[0].url)"')" "Kit neolink://$net.18"
is ".14: deleted monitor, so it is a new camera" "$(get 14 "$login, (.monitors|length)" | xargs)" "accepted factory 0 0"
is "a host name that can't be looked up gives a warning" "$(jq -r 'select(.event=="warning").message' "$out/r" | grep -c cam15.invalid)" 1
is "stored passwords are never printed" "$(grep -cE 'Changed-1|Old-pass|zm-db#pw' "$out/r")" 0
is "nor written to the attempts file" "$(grep -cE 'Changed-1|Old-pass' "$out/a")" 0

mkdir "$out/bin"
cp target/release/zm-discover $(ldd target/release/zm-discover | grep -oE '/[^ ]+') "$out/bin/"
docker run --rm --label "$id" --network "$id" --add-host "cam15.invalid:$net.15" -v "$out/bin:/b:ro" -v "$out/tcp:/etc/zm:ro" \
  --entrypoint /b/ld-linux-x86-64.so.2 $image --library-path /b /b/zm-discover inspect "$net.15" --attempts-file /tmp/a >"$out/r" 2>&1 || bad=1
is ".15: found by host name, from /etc/zm by default" "$(get 15 "$login, .monitors[0].name" | xargs)" "accepted zoneminder 0 Named"

one() { tool_ inspect "$net.$2" --zm-config "$out/$1/zm.conf" --attempts-file "$out/a.$1" >"$out/r.$1" || bad=1; }
for c in mysql socket tls noverify; do one $c 12 & done
for c in plain badca denied; do one $c 15 & done
wait
for c in mysql socket tls noverify; do cp "$out/r.$c" "$out/r"; is "database over $c" "$(get 12 "$login")" "accepted zoneminder 0"; done
for c in plain badca denied; do
  cp "$out/r.$c" "$out/r"
  is "database refused ($c): a warning, and no factory login" \
    "$(jq -r 'select(.event=="warning").message' "$out/r" | grep -c 'no factory login') $(get 15 "$login")" "1 not_tried null 0"
done
is "no database password in warnings" "$(cat "$out"/r.* | grep -cE 'wrong-pw|tls-pw')" 0
changed() { docker exec "$id-40" mariadb -uroot -pr --socket=/sock/db.sock zm -Ne 'SELECT COUNT(*), SUM(Id) FROM Monitors'; }
is "the database is unchanged" "$(changed | xargs)" "9 45"
[ $bad = 0 ] || { cut -c1-600 "$out"/r.*; docker logs "$id-40" 2>&1 | grep -iE "error" | head; docker logs "$id-41" 2>&1 | grep -iE "error" | head; }
exit $bad
