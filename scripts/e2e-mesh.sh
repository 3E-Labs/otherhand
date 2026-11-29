#!/usr/bin/env bash
# The private network, run for real with the command-line app and no clicks: three members on
# this machine, each its own folder and its own process, talking over real QUIC on the LAN address.
# Tailscale is switched off for the whole run (OTHERHAND_NO_TAILSCALE), so every session below is a
# plain LAN/direct one. The members use the built-in test screen, so nothing touches your desktop.
#
#   scripts/e2e-mesh.sh                 BIN=target/debug/otherhand by default
#   LAN=10.0.0.5 scripts/e2e-mesh.sh to pick the address
#
# Checks: start a network, join with one code (check words equal on both sides, wrong code and
# reused code refused), the roster reaches a member that never met the newcomer, a session with
# no address typed in, removal refused everywhere, the key backup and restore.
set -u
cd "$(dirname "$0")/.."
BIN=${BIN:-target/debug/otherhand}
[ -x "$BIN" ] || { echo "build first: cargo build -p rd-app (or set BIN)"; exit 2; }
LAN=${LAN:-$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -1)}
[ -n "$LAN" ] || { echo "no LAN address found; set LAN="; exit 2; }
export OTHERHAND_NO_TAILSCALE=1

W=$(mktemp -d "${TMPDIR:-/tmp}/otherhand-mesh.XXXXXX")
A="$W/alpha"; B="$W/bravo"; C="$W/charlie"
PA=47301; PB=47302; PC=47303
FAILS=0
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  wait 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT

check() { # name, then a command that must succeed
  local name=$1; shift
  if "$@" >/dev/null 2>&1; then echo "PASS  $name"; else echo "FAIL  $name"; FAILS=$((FAILS+1)); fi
}
wait_for() { # file, text, seconds
  for _ in $(seq 1 $(( $3 * 10 ))); do grep -q -- "$2" "$1" 2>/dev/null && return 0; sleep 0.1; done
  return 1
}
until_ok() { # seconds, command...
  local n=$1; shift
  for _ in $(seq 1 $(( n * 2 ))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.5; done
  return 1
}
codes() { grep -o 'otherhand-join-1:[a-z0-9]*' "$W/alpha-node.txt" | wc -l | tr -d ' '; }
latest_code() { grep -o 'otherhand-join-1:[a-z0-9]*' "$W/alpha-node.txt" | tail -1; }
wait_codes() { for _ in $(seq 1 100); do [ "$(codes)" -ge "$1" ] && return 0; sleep 0.1; done; return 1; }
words() { grep -o 'Check words: [a-z ]*' "$1" | head -1 | sed 's/ *$//'; }
a() { "$BIN" --home "$A" "$@"; }
b() { "$BIN" --home "$B" "$@"; }
c() { "$BIN" --home "$C" "$@"; }

# --- start the network on alpha ---
a init --name alpha --roles host,controller --owner >"$W/init.txt" 2>&1
b init --name bravo --roles host,controller >/dev/null 2>&1
c init --name charlie --roles host,controller >/dev/null 2>&1
check "starting a network prints the network words" grep -q "Network words" "$W/init.txt"
"$BIN" --home "$A" node --platform test --invite --yes --bind "$LAN:$PA" >"$W/alpha-node.txt" 2>&1 & PIDS+=($!)
wait_codes 1
check "the first device shows an invitation code" test "$(codes)" -ge 1
CODE1=$(latest_code)
check "the code is short enough to paste" test "${#CODE1}" -lt 300
check "the code carries a LAN address and no Tailscale one" bash -c "! grep -q '100\\.' <<<'$CODE1'"

# --- a wrong code fails and uses the invitation up; a used code never works again ---
WRONG="${CODE1%??}aa"
b join "$WRONG" --yes >"$W/wrong.txt" 2>&1
check "a code with the wrong secret is refused" test $? -ne 0
check "the failed try is shown on the first device" wait_for "$W/alpha-node.txt" "did not work" 8
wait_codes 2
check "a fresh code appears after a failed try" test "$(codes)" -ge 2
b join "$CODE1" --yes >"$W/used.txt" 2>&1
check "the first code no longer works" test $? -ne 0
check "bravo is still not in the network" test ! -f "$B/roster.bin"
wait_codes 3

# --- bravo joins with the newest code ---
CODEB=$(latest_code)
b join "$CODEB" --yes >"$W/join-b.txt" 2>&1
check "bravo joins with one code" grep -q "Joined the network" "$W/join-b.txt"
check "both screens showed the same four words" bash -c "test -n \"$(words "$W/join-b.txt")\" && grep -q \"$(words "$W/join-b.txt")\" '$W/alpha-node.txt'"
"$BIN" --home "$B" node --platform test --bind "$LAN:$PB" >"$W/bravo-node.txt" 2>&1 & PIDS+=($!)

# --- charlie joins with the next code; bravo is told by the members, not by charlie ---
wait_codes 4
CODEC=$(latest_code)
c join "$CODEC" --yes >"$W/join-c.txt" 2>&1
check "charlie joins with one code" grep -q "Joined the network" "$W/join-c.txt"
b join "$CODEB" --yes >"$W/reuse.txt" 2>&1
check "a code that was used cannot be used twice" test $? -ne 0
"$BIN" --home "$C" node --platform test --bind "$LAN:$PC" >"$W/charlie-node.txt" 2>&1 & PIDS+=($!)
check "bravo learns about charlie from the members (roster spread)" until_ok 60 bash -c "'$BIN' --home '$B' members | grep -q charlie"
check "charlie knows bravo and alpha" until_ok 60 bash -c "'$BIN' --home '$C' members | grep -q bravo && '$BIN' --home '$C' members | grep -q alpha"
check "charlie has an address for bravo that bravo's record gave (no address typed)" until_ok 60 bash -c "'$BIN' --home '$C' members | grep bravo | grep -q '[1-9][0-9]* addresses known'"
check "everyone shows everyone online (direct)" until_ok 60 bash -c "grep -q 'bravo: online via direct' '$W/charlie-node.txt' && grep -q 'charlie: online via direct' '$W/bravo-node.txt' && grep -q 'bravo: online via direct' '$W/alpha-node.txt'"
c members >"$W/members-c.txt" 2>&1; b members >"$W/members-b.txt" 2>&1; a members >"$W/members-a.txt" 2>&1
check "no record holds a Tailscale address" bash -c "! cat '$W'/members-[abc].txt | grep -E '\\([1-9][0-9]* Tailscale\\)'"

# --- a session, no address typed, no Tailscale ---
c snapshot bravo --out "$W/c-to-b.bmp" >"$W/snap1.txt" 2>&1
check "charlie sees bravo's screen over the LAN with no address typed" test -s "$W/c-to-b.bmp"
b snapshot alpha --out "$W/b-to-a.bmp" >"$W/snap2.txt" 2>&1
check "bravo sees alpha's screen" test -s "$W/b-to-a.bmp"
c input bravo move 11 22 >"$W/input.txt" 2>&1
check "charlie can send input to bravo" grep -q "Sent" "$W/input.txt"

# --- removal ---
a remove charlie >"$W/remove.txt" 2>&1
check "the first device removes charlie" grep -q "Removed charlie" "$W/remove.txt"
check "bravo drops charlie (told by alpha, not by charlie)" until_ok 60 bash -c "! '$BIN' --home '$B' members | grep -q charlie"
c snapshot bravo --out "$W/x1.bmp" >"$W/rm1.txt" 2>&1
check "bravo refuses the removed charlie" bash -c "test ! -s '$W/x1.bmp' && grep -qi 'refused\\|not allowed' '$W/rm1.txt'"
c snapshot alpha --out "$W/x2.bmp" >"$W/rm2.txt" 2>&1
check "alpha refuses the removed charlie" bash -c "test ! -s '$W/x2.bmp' && grep -qi 'refused\\|not allowed' '$W/rm2.txt'"
check "charlie's node finds out that nobody accepts it" until_ok 40 grep -q "refuses us" "$W/charlie-node.txt"
b snapshot alpha --out "$W/b2.bmp" >/dev/null 2>&1
check "bravo and alpha still work together" test -s "$W/b2.bmp"
check "charlie is gone from alpha's address records too" bash -c "! '$BIN' --home '$A' members | grep -q charlie"

# --- the network key ---
export OTHERHAND_KEY_PASSPHRASE="correct horse battery staple"
a key backup --out "$W/key.backup" >"$W/kb.txt" 2>&1
check "the key backup is written" test -s "$W/key.backup"
check "the backup is not the raw key" bash -c "! grep -q \"$(head -c 16 "$A/owner.key")\" '$W/key.backup'"
OTHERHAND_KEY_PASSPHRASE="a different passphrase!!" b key restore "$W/key.backup" >"$W/kr-bad.txt" 2>&1
check "a wrong passphrase does not open the backup" test $? -ne 0
b key restore "$W/key.backup" >"$W/kr.txt" 2>&1
check "bravo takes over the network key from the backup" bash -c "'$BIN' --home '$B' id | grep -q 'network key here: yes'"
check "a member without the key cannot remove anyone" bash -c "! '$BIN' --home '$C' remove alpha"

echo
if [ $FAILS -eq 0 ]; then echo "all checks passed"; else echo "$FAILS check(s) failed; logs kept in $W"; trap - EXIT; for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; fi
exit $FAILS
