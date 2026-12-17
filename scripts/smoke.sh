#!/usr/bin/env bash
# Uji asap server: jalankan server sungguhan, pasang dan batalkan order lewat HTTP,
# lalu restart dan pastikan keadaan dibangun ulang dari jurnal dengan hash yang sama.
set -euo pipefail
BIN=${BIN:-target/release/server}
PORT=${PORT:-18080}
DATA=$(mktemp -d)
B="http://127.0.0.1:$PORT"
start() { DATA_DIR="$DATA" PORT="$PORT" BOT="${1:-1}" STATIC_DIR=docs "$BIN" >"$DATA/log" 2>&1 & PID=$!; for _ in $(seq 50); do curl -sf "$B/api/health" >/dev/null && return; sleep 0.1; done; cat "$DATA/log"; exit 1; }
stop() { kill "$PID"; wait "$PID" 2>/dev/null || true; }
json() { python3 -c "import sys,json;d=json.load(sys.stdin);print($1)"; }
fail() { echo "GAGAL: $*"; exit 1; }

start 1
sleep 1.5
TOKEN=$(curl -sf -X POST "$B/api/session" | json "d['token']")
AUTH="Authorization: Bearer $TOKEN"
CT='Content-Type: application/json'

R=$(curl -s -X POST "$B/api/orders" -H "$AUTH" -H "$CT" -d '{"side":"buy","type":"market","qty":3}')
echo "$R" | json "d['events'][0]['type']" | grep -q accepted || fail "market order: $R"

LAST=$(curl -sf "$B/api/snapshot" | json "d['book']['bids'][0][0]")
R=$(curl -s -X POST "$B/api/orders" -H "$AUTH" -H "$CT" -d "{\"side\":\"buy\",\"type\":\"limit\",\"tif\":\"GTC\",\"price\":$((LAST - 200000)),\"qty\":4}")
ID=$(echo "$R" | json "[e['id'] for e in d['events'] if e['type']=='rested'][0]") || fail "limit: $R"

OTHER=$(curl -sf -X POST "$B/api/session" | json "d['token']")
curl -s -X DELETE "$B/api/orders/$ID" -H "Authorization: Bearer $OTHER" | grep -q NOT_OWNER || fail "orang lain bisa membatalkan"
curl -s -X DELETE "$B/api/orders/$ID" -H "$AUTH" | grep -q '"cancelled"' || fail "batal"

curl -s -o /dev/null -w '%{http_code}' -X POST "$B/api/orders" -H "$CT" -d '{"side":"buy","qty":1}' | grep -q 401 || fail "tanpa sesi harus 401"
curl -s -X POST "$B/api/orders" -H "$AUTH" -H "$CT" -d '{"side":"buy","qty":-1}' | grep -q BAD_JSON || fail "angka negatif"
curl -s -o /dev/null -w '%{http_code}' --path-as-is "$B/../Cargo.toml" | grep -q 404 || fail "path traversal"
curl -sf "$B/" | grep -q "Mesin pencocokan" || fail "halaman utama"
curl -sI "$B/" | grep -qi "content-security-policy" || fail "header CSP"

V=$(curl -sf "$B/api/verify")
echo "$V" | json "d['match']" | grep -q True || fail "verifikasi live: $V"
BEFORE=$(echo "$V" | json "d['live']['state_hash']")
CMDS=$(echo "$V" | json "d['commands']")
stop

start 0
SNAP=$(curl -sf "$B/api/snapshot")
AFTER=$(echo "$SNAP" | json "d['stats']['state_hash']")
EVENT=$(echo "$SNAP" | json "d['stats']['event_hash']")
N=$(echo "$SNAP" | json "d['stats']['commands']")
stop
# Alat replay offline harus menghasilkan hash yang sama dengan server yang baru menyala.
"${REPLAY:-target/release/replay}" "$DATA"/*.journal --expect-event "$EVENT" --expect-state "$AFTER" >/dev/null || fail "replay offline berbeda"
[ "$N" -ge "$CMDS" ] || fail "perintah hilang setelah restart ($N < $CMDS)"
if [ "$N" -eq "$CMDS" ]; then [ "$BEFORE" = "$AFTER" ] || fail "hash berbeda setelah restart"; fi
echo "uji asap lolos: $N perintah, hash keadaan setelah restart $AFTER"
