#!/usr/bin/env bash
# End-to-end check of the real X11 path on one Linux machine, with two
# virtual screens (Xvfb): the host "desk" on :91 and the controller "laptop"
# on :92. Everything stays on this machine (localhost, plus the Tailscale
# address of this machine if it has one). No load, a few seconds of traffic.
#
#   scripts/e2e-linux.sh            build, run, print PASS/FAIL per check
set -u
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --release -q -p rd-app && cargo build --release -q -p rd-platform --example xprobe || exit 1
[ -x target/release/otherhand ] && [ -x target/release/examples/xprobe ] || { echo "build missing"; exit 1; }
BIN=target/release/otherhand
XP=target/release/examples/xprobe

W=$(mktemp -d "${TMPDIR:-/tmp}/otherhand-e2e.XXXXXX")
DESK="$W/desk"; LAPTOP="$W/laptop"
PORT=47191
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

for d in 91 92; do
  if [ -e "/tmp/.X11-unix/X$d" ]; then echo "display :$d is in use; stop it first"; exit 1; fi
  Xvfb ":$d" -screen 0 800x600x24 -nolisten tcp >/dev/null 2>&1 & PIDS+=($!)
done
sleep 1

# --- set up: laptop starts the network, desk joins with one code ---
$BIN --home "$LAPTOP" init --name laptop --roles host,controller --owner >"$W/init.txt"
$BIN --home "$DESK" init --name desk --roles host >/dev/null
$BIN --home "$DESK" policy --port $PORT >/dev/null
check "starting a network prints the network words" grep -q "Network words" "$W/init.txt"

# The first device runs its node with an invitation open (no screen needed for this part).
$BIN --home "$LAPTOP" node --platform none --invite --yes --advertise-loopback >"$W/laptop-node.txt" 2>&1 & LNODE=$!; PIDS+=($LNODE)
wait_for "$W/laptop-node.txt" "otherhand-join-1:" 10
CODE=$(grep -o 'otherhand-join-1:[a-z0-9]*' "$W/laptop-node.txt" | head -1)

# A wrong code must fail and use up the invitation.
WRONG=$(printf '%s' "$CODE" | sed 's/.$/q/')
$BIN --home "$DESK" join "$WRONG" --yes >"$W/wrong.txt" 2>&1
check "a damaged code is refused" test $? -ne 0 -o -s "$W/wrong.txt"
# The node opens a fresh code by itself after a failed try; use that one, once.
for _ in $(seq 1 100); do [ "$(grep -o 'otherhand-join-1:[a-z0-9]*' "$W/laptop-node.txt" | wc -l)" -ge 2 ] && break; sleep 0.1; done
CODE=$(grep -o 'otherhand-join-1:[a-z0-9]*' "$W/laptop-node.txt" | tail -1)
$BIN --home "$DESK" join "$CODE" --yes >"$W/join.txt" 2>&1
check "joining with the right code" grep -q "Joined the network" "$W/join.txt"
$BIN --home "$DESK" join "$CODE" --yes >"$W/join2.txt" 2>&1
check "the code works only once" test $? -ne 0
words() { grep -o 'Check words: [a-z ]*' "$1" | head -1 | sed 's/ *$//'; }
check "check words match on both sides" test -n "$(words "$W/join.txt")" -a "$(words "$W/laptop-node.txt")" = "$(words "$W/join.txt")"
kill "$LNODE" 2>/dev/null; wait "$LNODE" 2>/dev/null

# --- the host on :91, a known picture on its screen ---
DISPLAY=:91 $XP pattern 120 >"$W/pattern.txt" 2>&1 & PIDS+=($!)
wait_for "$W/pattern.txt" ready 10
DISPLAY=:91 $BIN --home "$DESK" node --platform x11 >"$W/host.txt" 2>&1 & HOST=$!; PIDS+=($HOST)
wait_for "$W/host.txt" "Listening on" 10
check "host starts on X11" grep -q "Listening on" "$W/host.txt"

T=(desk --addr "127.0.0.1:$PORT")
L() { $BIN --home "$LAPTOP" "$@"; }

L snapshot "${T[@]}" --out "$W/snap.ppm" >/dev/null 2>&1
check "snapshot matches the host screen" python3 - "$W/snap.ppm" <<'EOF'
import sys
d = open(sys.argv[1], 'rb').read()
parts = d.split(b'\n', 3)
assert parts[0] == b'P6'
w, h = map(int, parts[1].split()); px = parts[3]
def at(x, y): i = (y * w + x) * 3; return tuple(px[i:i+3])
assert (w, h) == (800, 600), (w, h)
assert at(100, 100) == (255, 0, 0), at(100, 100)
assert at(700, 100) == (0, 255, 0)
assert at(100, 500) == (0, 0, 255)
assert at(700, 500) == (255, 255, 255)
EOF

L input "${T[@]}" move 123 234 >/dev/null 2>&1
check "input move moves the host pointer" test "$(DISPLAY=:91 $XP pos)" = "123 234"
L input "${T[@]}" click >/dev/null 2>&1
check "input click reaches the host" wait_for "$W/pattern.txt" "button Left" 3
L input "${T[@]}" key return >/dev/null 2>&1
check "input key reaches the host" wait_for "$W/pattern.txt" "key 0xff0d" 3
L input "${T[@]}" type hi >/dev/null 2>&1
check "typed text reaches the host" bash -c "grep -q 'key 0x68' '$W/pattern.txt' && grep -q 'key 0x69' '$W/pattern.txt'"

L clip "${T[@]}" set "hello from laptop" >/dev/null 2>&1
check "clipboard set on the host" test "$(DISPLAY=:91 $XP clip-get)" = "hello from laptop"
DISPLAY=:91 $XP clip-hold "hello from desk" 8 >"$W/hold.txt" & PIDS+=($!)
wait_for "$W/hold.txt" holding 5
check "clipboard read from the host" test "$(L clip "${T[@]}" get 2>/dev/null)" = "hello from desk"

head -c 300000 /dev/urandom >"$W/in.bin"
L send "${T[@]}" "$W/in.bin" >/dev/null 2>&1
check "file sent lands in the inbox, same bytes" cmp "$W/in.bin" "$DESK/inbox/in.bin"
printf 'report\n' >"$DESK/outbox/report.txt"
check "outbox listing" bash -c "'$BIN' --home '$LAPTOP' files desk --addr 127.0.0.1:$PORT | grep -q report.txt"
mkdir -p "$W/got"
L fetch "${T[@]}" report.txt --to "$W/got" >/dev/null 2>&1
check "file fetched from the outbox" cmp "$DESK/outbox/report.txt" "$W/got/report.txt"
L fetch "${T[@]}" ../device.key --to "$W/got" >"$W/fetchbad.txt" 2>&1
check "fetching outside the outbox is refused" bash -c "test ! -e '$W/got/device.key' && grep -qi 'name' '$W/fetchbad.txt'"

# --- the viewer window on :92, driven by XTEST there ---
DISPLAY=:92 L view "${T[@]}" --seconds 12 >"$W/view.txt" 2>&1 & VIEW=$!
wait_for "$W/view.txt" Viewing 10
sleep 1
check "session banner shows on the host screen" test "$(DISPLAY=:91 $XP pixel 790 9)" = "31 60 255"
DISPLAY=:92 $XP move 400 300; sleep 0.7
check "viewer pointer moves the host pointer" test "$(DISPLAY=:91 $XP pos)" = "400 300"
N=$(grep -c "button Left" "$W/pattern.txt")
DISPLAY=:92 $XP click; sleep 0.7
check "viewer click reaches the host" test "$(grep -c 'button Left' "$W/pattern.txt")" -gt "$N"
DISPLAY=:92 $XP key F5; sleep 0.7
check "viewer key reaches the host" grep -q "key 0xffc2" "$W/pattern.txt"
wait $VIEW
check "viewer ran and closed cleanly" test $? -eq 0
sleep 1
check "session banner is gone after the session" test "$(DISPLAY=:91 $XP pixel 790 9)" = "0 255 0"

# --- a device not in the roster is refused ---
# The stranger copies the roster (it is not secret) but is not listed in it.
$BIN --home "$W/stranger" init --name stranger --roles controller >/dev/null
cp "$LAPTOP/roster.bin" "$LAPTOP/owner.pub" "$W/stranger/"

$BIN --home "$W/stranger" snapshot desk --addr "127.0.0.1:$PORT" --out "$W/x.ppm" >"$W/stranger.txt" 2>&1
check "a stranger is refused by the host" bash -c "test ! -e '$W/x.ppm' && grep -q 'refused the session' '$W/stranger.txt'"

# --- view-only permission: input ends the session, the pointer does not move ---
L set-perms laptop view >/dev/null
DISPLAY=:91 $XP move 10 10
L input "${T[@]}" move 500 500 >/dev/null 2>&1
check "view-only controller cannot move the pointer" test "$(DISPLAY=:91 $XP pos)" = "10 10"
L set-perms laptop all >/dev/null

check "audit log verifies" bash -c "'$BIN' --home '$DESK' audit --verify | grep -q 'Audit log OK'"
check "audit log lists the sessions" bash -c "'$BIN' --home '$DESK' audit | grep -q SessionStarted"
check "audit log lists the refusal" bash -c "'$BIN' --home '$DESK' audit | grep -q SessionRejected"

# --- optional: host on the Tailscale address only ---
TS=$(tailscale ip -4 2>/dev/null | head -1)
if [ -n "$TS" ]; then
  kill "$HOST" 2>/dev/null; wait "$HOST" 2>/dev/null; sleep 0.5
  $BIN --home "$DESK" policy --tailnet-only true >/dev/null
  DISPLAY=:91 $BIN --home "$DESK" node --platform x11 >"$W/host2.txt" 2>&1 & PIDS+=($!)
  wait_for "$W/host2.txt" "Listening on" 10
  check "tailnet-only host listens only on $TS" bash -c "grep 'Listening on' '$W/host2.txt' | grep -q '$TS' && ! grep 'Listening on' '$W/host2.txt' | grep -q '0.0.0.0'"
  L snapshot desk --addr "$TS:$PORT" --out "$W/ts.ppm" >/dev/null 2>&1
  check "session over the Tailscale address" test -s "$W/ts.ppm"
  L snapshot desk --addr "127.0.0.1:$PORT" --out "$W/lo.ppm" >"$W/lo.txt" 2>&1
  check "tailnet-only host is not reachable on localhost" bash -c "test ! -e '$W/lo.ppm' && grep -qi 'reach' '$W/lo.txt'"
fi

echo
if [ $FAILS -eq 0 ]; then echo "all checks passed"; else echo "$FAILS check(s) failed; logs kept in $W"; trap - EXIT; for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; fi
exit $FAILS
