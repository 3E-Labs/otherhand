#!/usr/bin/env bash
# The private network across two real machines, no clicks: this Linux box (alpha = the first device,
# and charlie) and a Mac over ssh (bravo), talking over the LAN. Tailscale is switched off for the
# whole run, so every session is a plain LAN/direct one. The members use the built-in test screen;
# nothing touches either desktop, nothing is changed in the Mac's settings, and the Mac side lives in
# one temp folder that is removed at the end (its process is stopped by exact PID).
#
#   scripts/e2e-mesh-mac.sh
#   MACHOST=user@mac MACLAN=10.0.0.21 scripts/e2e-mesh-mac.sh
#
# Needs the Mac build of the command line app (cargo zigbuild --release --target aarch64-apple-darwin
# -p rd-app, built with cargo-zigbuild as in scripts/build-desktop-apps.sh) and the Linux one (cargo build -p rd-app).
set -u
cd "$(dirname "$0")/.."
BIN=${BIN:-target/debug/otherhand}
MACBIN=${MACBIN:-target/aarch64-apple-darwin/release/otherhand}
MACHOST=${MACHOST:-user@your-mac}
[ -x "$BIN" ] && [ -x "$MACBIN" ] || { echo "build the Linux and the Mac command line apps first"; exit 2; }
LAN=${LAN:-$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -1)}
m() { ssh -o BatchMode=yes -o ConnectTimeout=8 "$MACHOST" "$@"; }
MACLAN=${MACLAN:-$(m "ifconfig | awk '/inet (192\\.168|10\\.|172\\.(1[6-9]|2[0-9]|3[01]))/ {print \$2; exit}'" 2>/dev/null)}
[ -n "$LAN" ] && [ -n "$MACLAN" ] || { echo "need the LAN address of both machines (LAN=, MACLAN=)"; exit 2; }
export OTHERHAND_NO_TAILSCALE=1
RD=/tmp/otherhand-st506-e2e

W=$(mktemp -d "${TMPDIR:-/tmp}/otherhand-meshmac.XXXXXX")
A="$W/alpha"; C="$W/charlie"
PA=47311; PB=47312; PC=47313
FAILS=0
PIDS=()
mac_stop() {
  m "if [ -f $RD/node.pid ]; then kill \$(cat $RD/node.pid) 2>/dev/null; fi; sleep 1; rm -rf $RD" >/dev/null 2>&1
}
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  wait 2>/dev/null
  mac_stop
  rm -rf "$W"
}
trap cleanup EXIT

check() { local name=$1; shift; if "$@" >/dev/null 2>&1; then echo "PASS  $name"; else echo "FAIL  $name"; FAILS=$((FAILS+1)); fi; }
wait_for() { for _ in $(seq 1 $(( $3 * 10 ))); do grep -q -- "$2" "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
until_ok() { local n=$1; shift; for _ in $(seq 1 $(( n * 2 ))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.5; done; return 1; }
codes() { grep -o 'otherhand-join-1:[a-z0-9]*' "$W/alpha-node.txt" | wc -l | tr -d ' '; }
latest_code() { grep -o 'otherhand-join-1:[a-z0-9]*' "$W/alpha-node.txt" | tail -1; }
wait_codes() { for _ in $(seq 1 100); do [ "$(codes)" -ge "$1" ] && return 0; sleep 0.1; done; return 1; }
words() { grep -o 'Check words: [a-z ]*' "$1" | head -1 | sed 's/ *$//'; }
a() { "$BIN" --home "$A" "$@"; }
c() { "$BIN" --home "$C" "$@"; }
mb() { m "OTHERHAND_NO_TAILSCALE=1 $RD/otherhand --home $RD/bravo $*"; }

echo "Linux $LAN  <->  Mac $MACLAN (macOS $(m sw_vers -productVersion 2>/dev/null), $(m uname -m 2>/dev/null))"
m "rm -rf $RD; mkdir -p $RD" || { echo "cannot reach the Mac over ssh"; exit 2; }
scp -q -o BatchMode=yes "$MACBIN" "$MACHOST:$RD/otherhand" && m "chmod 755 $RD/otherhand"
check "the Mac program starts" bash -c "ssh -o BatchMode=yes '$MACHOST' '$RD/otherhand --version' | grep -q otherhand"

a init --name alpha --roles host,controller --owner >"$W/init.txt" 2>&1
mb init --name bravo --roles host,controller >"$W/mac-init.txt" 2>&1
c init --name charlie --roles host,controller >/dev/null 2>&1
"$BIN" --home "$A" node --platform test --invite --yes --bind "$LAN:$PA" >"$W/alpha-node.txt" 2>&1 & PIDS+=($!)
wait_codes 1
check "the first device (Linux) shows a code" test "$(codes)" -ge 1

# The Mac joins over the LAN with the code.
CODE=$(latest_code)
mb join "$CODE" --yes >"$W/join-mac.txt" 2>&1
check "the Mac joins the Linux device's network with one code" grep -q "Joined the network" "$W/join-mac.txt"
check "both screens showed the same four words" bash -c "test -n \"$(words "$W/join-mac.txt")\" && grep -q \"$(words "$W/join-mac.txt")\" '$W/alpha-node.txt'"
mb join "$CODE" --yes >"$W/reuse.txt" 2>&1
check "the used code does not work a second time" test $? -ne 0
mb policy --port $PB >/dev/null 2>&1
# The Mac node must stay inside its ssh session (a local background ssh, node started with exec so the
# remote PID is the node's). A process detached from the session (nohup, reparented to launchd) loses
# macOS's Local Network permission and cannot reach LAN addresses at all (it only works over Tailscale).
ssh -o BatchMode=yes "$MACHOST" "cd $RD && echo \$\$ > node.pid && OTHERHAND_NO_TAILSCALE=1 exec ./otherhand --home bravo node --platform test ${MACBIND:+--bind $MACLAN:$PB} > node.txt 2>&1 < /dev/null" >/dev/null 2>&1 & PIDS+=($!)
check "the Mac node is up" until_ok 20 bash -c "ssh -o BatchMode=yes '$MACHOST' 'grep -q \"On the network\" $RD/node.txt'"

# Charlie (Linux) joins with the next code.
wait_codes 3
c join "$(latest_code)" --yes >"$W/join-c.txt" 2>&1
check "a third member (Linux) joins with the next code" grep -q "Joined the network" "$W/join-c.txt"
"$BIN" --home "$C" node --platform test --bind "$LAN:$PC" >"$W/charlie-node.txt" 2>&1 & PIDS+=($!)

check "the roster reaches the Mac without charlie ever dialling it first: the Mac lists charlie" until_ok 60 bash -c "ssh -o BatchMode=yes '$MACHOST' 'OTHERHAND_NO_TAILSCALE=1 $RD/otherhand --home $RD/bravo members' | grep -q charlie"
check "everyone shows everyone online, direct" until_ok 60 bash -c "grep -q 'bravo: online via direct' '$W/charlie-node.txt' && grep -q 'bravo: online via direct' '$W/alpha-node.txt' && ssh -o BatchMode=yes '$MACHOST' 'grep -q \"alpha: online via direct\" $RD/node.txt && grep -q \"charlie: online via direct\" $RD/node.txt'"
mb members >"$W/members-mac.txt" 2>&1
c members >"$W/members-c.txt" 2>&1
check "no record holds a Tailscale address" bash -c "! cat '$W'/members-mac.txt '$W'/members-c.txt | grep -E '\\([1-9][0-9]* Tailscale\\)'"
check "the Mac has an address for every other member, from the members themselves" bash -c "! grep -E 'no address known|\\[0 addresses' '$W/members-mac.txt'"

# Sessions both ways over the LAN, with no address typed.
c snapshot bravo --out "$W/c-to-mac.bmp" >"$W/snap1.txt" 2>&1
check "Linux (charlie) sees the Mac member's screen, no address typed" test -s "$W/c-to-mac.bmp"
a snapshot bravo --out "$W/a-to-mac.bmp" >"$W/snap1b.txt" 2>&1
check "Linux (alpha) sees the Mac member's screen" test -s "$W/a-to-mac.bmp"
mb snapshot alpha --out $RD/mac-to-a.bmp >"$W/snap2.txt" 2>&1
check "the Mac sees alpha's screen, no address typed" bash -c "ssh -o BatchMode=yes '$MACHOST' 'test -s $RD/mac-to-a.bmp'"
mb snapshot charlie --out $RD/mac-to-c.bmp >"$W/snap3.txt" 2>&1
check "the Mac sees charlie, an address it only knew from the members" bash -c "ssh -o BatchMode=yes '$MACHOST' 'test -s $RD/mac-to-c.bmp'"

# Removal: alpha removes charlie; the Mac is told by alpha and refuses charlie.
a remove charlie >"$W/remove.txt" 2>&1
check "the first device removes charlie" grep -q "Removed charlie" "$W/remove.txt"
check "the Mac drops charlie (told by the other members)" until_ok 60 bash -c "! ssh -o BatchMode=yes '$MACHOST' 'OTHERHAND_NO_TAILSCALE=1 $RD/otherhand --home $RD/bravo members' | grep -q charlie"
c snapshot bravo --out "$W/x1.bmp" >"$W/rm1.txt" 2>&1
check "the Mac refuses the removed charlie" bash -c "test ! -s '$W/x1.bmp' && grep -qi 'refused\\|not allowed' '$W/rm1.txt'"
c snapshot alpha --out "$W/x2.bmp" >"$W/rm2.txt" 2>&1
check "alpha refuses the removed charlie" bash -c "test ! -s '$W/x2.bmp' && grep -qi 'refused\\|not allowed' '$W/rm2.txt'"
check "charlie's node finds out nobody accepts it" until_ok 40 grep -q "refuses us" "$W/charlie-node.txt"
mb snapshot alpha --out $RD/mac-to-a2.bmp >/dev/null 2>&1
check "the Mac and alpha still work together" bash -c "ssh -o BatchMode=yes '$MACHOST' 'test -s $RD/mac-to-a2.bmp'"

# Leave nothing behind (keep a copy of the Mac node log for the report first).
m "cat $RD/node.txt" >"$W/mac-node.txt" 2>&1
mac_stop
check "nothing of ours is left on the Mac" bash -c "! ssh -o BatchMode=yes '$MACHOST' 'ls $RD' 2>/dev/null | grep -q ."
for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; wait 2>/dev/null; PIDS=()
check "nothing of ours is left running here" bash -c "! ps -eo args | grep -F '$W' | grep -v grep | grep -q ."

echo
if [ $FAILS -eq 0 ]; then echo "all checks passed"; else echo "$FAILS check(s) failed; logs kept in $W"; trap - EXIT; for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; fi
exit $FAILS
