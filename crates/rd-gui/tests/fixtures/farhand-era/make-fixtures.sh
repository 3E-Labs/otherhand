#!/usr/bin/env bash
# Makes a farhand-era network folder pair with the real farhand command-line app (built from the
# commit before the rename): an owner ("Studio PC") and a member ("Studio Mac") that
# joined it with a code, both run for a few seconds so they hold address records and an audit log.
set -u
BIN=${BIN:?BIN=path to the pre-rename farhand binary}
OUT=${OUT:?OUT=folder to write the two app folders and the key backup to}
LAN=${LAN:-$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -1)}
export FARHAND_NO_TAILSCALE=1
W=$(mktemp -d "${TMPDIR:-/tmp}/farhand-fx.XXXXXX")
A="$W/owner"; B="$W/member"
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; wait 2>/dev/null; }
trap cleanup EXIT
a() { "$BIN" --home "$A" "$@"; }
b() { "$BIN" --home "$B" "$@"; }
wait_for() { for _ in $(seq 1 $(( $3 * 10 ))); do grep -q -- "$2" "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

a init --name "Studio PC" --roles host,controller --owner >"$W/init-a.txt" 2>&1 || exit 1
b init --name "Studio Mac" --roles host,controller >"$W/init-b.txt" 2>&1 || exit 1
"$BIN" --home "$A" node --platform test --invite --yes --bind "$LAN:47311" >"$W/a-node.txt" 2>&1 & PIDS+=($!)
wait_for "$W/a-node.txt" "farhand-join-1:" 15 || { echo "no code"; cat "$W/a-node.txt"; exit 1; }
CODE=$(grep -o 'farhand-join-1:[a-z0-9]*' "$W/a-node.txt" | tail -1)
b join "$CODE" --yes >"$W/join-b.txt" 2>&1 || { echo "join failed"; cat "$W/join-b.txt"; exit 1; }
"$BIN" --home "$B" node --platform test --bind "$LAN:47312" >"$W/b-node.txt" 2>&1 & PIDS+=($!)
for _ in $(seq 1 60); do b members 2>/dev/null | grep -q "Studio PC.*[1-9][0-9]* addresses known" && a members 2>/dev/null | grep -q "Studio Mac.*[1-9][0-9]* addresses known" && break; sleep 0.5; done
# a session each way, so both hold an audit log with lines in it
b snapshot "Studio PC" --out "$W/b-to-a.bmp" >"$W/snap1.txt" 2>&1
a snapshot "Studio Mac" --out "$W/a-to-b.bmp" >"$W/snap2.txt" 2>&1
sleep 1
export FARHAND_KEY_PASSPHRASE="correct horse battery staple"
a key backup --out "$W/key.backup" >"$W/kb.txt" 2>&1
a members >"$W/members-a.txt" 2>&1; b members >"$W/members-b.txt" 2>&1
for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; wait 2>/dev/null; PIDS=()
mkdir -p "$OUT"
for who in owner member; do
  rm -rf "$OUT/farhand-app-$who"; cp -a "$W/$who" "$OUT/farhand-app-$who"
  rm -f "$OUT/farhand-app-$who"/app.lock "$OUT/farhand-app-$who"/app.holder
done
cp "$W/key.backup" "$OUT/key.backup"
cp "$W/members-a.txt" "$OUT/members-owner.txt"; cp "$W/members-b.txt" "$OUT/members-member.txt"
cp "$W/init-a.txt" "$OUT/init-owner.txt"
cp "$W/snap1.txt" "$OUT/snap1.txt"; cp "$W/snap2.txt" "$OUT/snap2.txt"
echo "wrote $OUT (work folder $W)"
