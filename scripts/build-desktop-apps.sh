#!/usr/bin/env bash
# Build the two double-click otherhand apps from Linux and zip each into dist/:
#   otherhand-mac-app-<version>-<date>-<sha>.zip      otherhand.app (universal arm64 + x86_64) + START HERE.html
#   otherhand-windows-app-<version>-<date>-<sha>.zip  otherhand.exe (window, no console) + START HERE.html
#
# Needs: cargo-zigbuild and zig on PATH, Rust targets
# x86_64-pc-windows-gnu, aarch64-apple-darwin and x86_64-apple-darwin. No Apple SDK (link stubs in
# packaging/macos-stubs) and no Microsoft SDK. Neither app is signed: the Mac one is opened the
# first time with Done, then System Settings > Privacy & Security > Open Anyway (macOS 15 and later),
# the Windows one with SmartScreen "More info > Run anyway". The Mac app is signed with a self-made
# certificate kept outside the repo (below), so its code identity is the same in every build.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
COMMIT=$(git rev-parse --short=7 HEAD)$(git diff --quiet HEAD || echo -dirty)
STAMP="$VERSION-$(date -u +%Y%m%d)-$COMMIT"
MAC="otherhand-mac-app-$STAMP"
WIN="otherhand-windows-app-$STAMP"
STUBS="$PWD/packaging/macos-stubs"
mkdir -p dist

# No path of the build machine may end up in a shipped binary. Rust writes the source paths of
# every dependency (and of this repo) into panic messages and debug info, so they are rewritten to
# fixed, generic ones. (/rustc/<hash> paths for the standard library are already generic.)
REMAP="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$PWD=/build"
case "${CARGO_TARGET_DIR:-}" in ""|"$PWD"/*) ;; *) REMAP="$REMAP --remap-path-prefix=$CARGO_TARGET_DIR=/target";; esac

# Fails the build when a binary still names a home folder, a user folder or the builder's account.
check_no_machine_paths() {
  local f=$1 who pat hits; who=$(id -un)
  pat="/home/|/Users/|[/\\\\]$who[/\\\\]|$HOME"
  hits=$(strings -a "$f" | grep -a -c -E -- "$pat" || true)
  if [ "$hits" != 0 ]; then
    echo "machine paths found in $f ($hits strings), for example:"
    strings -a "$f" | grep -a -E -- "$pat" | head -5 || true
    exit 1
  fi
  echo "no machine paths in $(basename "$f") (0 hits for /home/, /Users/ and the builder's account)"
}

# ---------- Mac ----------
MACOSX_DEPLOYMENT_TARGET=11.0 \
RUSTFLAGS="$REMAP -C link-arg=-F$STUBS -C link-arg=-L$STUBS/lib" \
  cargo zigbuild --release --target universal2-apple-darwin -p rd-gui

rm -rf "dist/$MAC" "dist/$MAC.zip"
APP="dist/$MAC/otherhand.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "${CARGO_TARGET_DIR:-target}/universal2-apple-darwin/release/otherhand-app" "$APP/Contents/MacOS/otherhand"
cp assets/logo/otherhand.icns "$APP/Contents/Resources/otherhand.icns"
chmod 755 "$APP/Contents/MacOS/otherhand"
check_no_machine_paths "$APP/Contents/MacOS/otherhand"
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$COMMIT/" packaging/desktop/Info.plist.in > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$COMMIT/" packaging/desktop/START-HERE-mac.html > "dist/$MAC/START HERE.html"

# Sign the whole bundle with a self-made certificate (no paid account, no Apple SDK, no notarisation).
# macOS keeps the Screen Recording and Accessibility grants by the app's "designated requirement".
#  - Ad-hoc signing makes it `cdhash H"..."`, which is different in every build: each update silently
#    loses the grants (the switch looks on in System Settings and does nothing).
#  - A certificate makes it `identifier "<bundle id>" and certificate root = H"<cert sha1>"`: the same
#    in every build signed with the same certificate, so an update keeps the grants.
# The certificate lives in $OTHERHAND_SIGNING_DIR (default ~/.local/share/otherhand-signing: otherhand-signing.crt
# and otherhand-signing.key), never in the repo. Make one with:
#   openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=otherhand (3E Labs)" \
#     -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
#     -keyout otherhand-signing.key -out otherhand-signing.crt
# Without it the build stops: set OTHERHAND_ALLOW_ADHOC=1 to build an ad-hoc app anyway (grants will break on update).
# rcodesign (apple-codesign, pure Rust, runs on Linux): RCODESIGN=/path/to/rcodesign, or on PATH.
RCODESIGN=${RCODESIGN:-$(command -v rcodesign || true)}
[ -z "$RCODESIGN" ] && [ -x "$HOME/.local/opt/rcodesign/apple-codesign-0.29.0-x86_64-unknown-linux-musl/rcodesign" ] \
  && RCODESIGN="$HOME/.local/opt/rcodesign/apple-codesign-0.29.0-x86_64-unknown-linux-musl/rcodesign"
[ -n "$RCODESIGN" ] || { echo "rcodesign not found: the Mac app must be signed (see the comment in this script)"; exit 1; }
BUNDLE_ID=$(sed -n 's/.*<key>CFBundleIdentifier<\/key><string>\(.*\)<\/string>.*/\1/p' "$APP/Contents/Info.plist")
SIGN_DIR=${OTHERHAND_SIGNING_DIR:-$HOME/.local/share/otherhand-signing}
if [ -f "$SIGN_DIR/otherhand-signing.crt" ] && [ -f "$SIGN_DIR/otherhand-signing.key" ]; then
  "$RCODESIGN" sign --pem-file "$SIGN_DIR/otherhand-signing.crt" --pem-file "$SIGN_DIR/otherhand-signing.key" "$APP" >/dev/null
  KIND="signed with the otherhand certificate"
elif [ "${OTHERHAND_ALLOW_ADHOC:-}" = 1 ]; then
  "$RCODESIGN" sign "$APP" >/dev/null
  KIND="ad-hoc signed (grants break on every update)"
else
  echo "no signing certificate in $SIGN_DIR (see the comment in this script); OTHERHAND_ALLOW_ADHOC=1 builds an ad-hoc app"; exit 1
fi
SIG=$("$RCODESIGN" print-signature-info "$APP")
echo "$SIG" | grep -q "identifier: $BUNDLE_ID" || { echo "signature identifier is not $BUNDLE_ID"; exit 1; }
echo "$SIG" | grep -q "'Info (1):" && echo "$SIG" | grep -q "'Resources (3):" || { echo "Info.plist or resources not sealed"; exit 1; }
echo "mac app $KIND as $BUNDLE_ID (Info.plist bound, resources sealed)"
python3 - "dist/$MAC" "dist/$MAC.zip" <<'PYEOF'
import os, struct, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
files = []
for root, dirs, fs in os.walk(src):
    dirs.sort()
    for f in sorted(fs):
        p = os.path.join(root, f)
        files.append((p, os.path.relpath(p, src)))
files.sort(key=lambda t: (t[1] != "START HERE.html", t[1]))
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
    for p, n in files:
        zi = zipfile.ZipInfo.from_file(p, n)
        zi.compress_type = zipfile.ZIP_DEFLATED
        zi.external_attr = (0o100755 if n.endswith("Contents/MacOS/otherhand") else 0o100644) << 16
        zi.create_system = 3
        with open(p, "rb") as f:
            z.writestr(zi, f.read())
with zipfile.ZipFile(dst) as z:
    assert z.testzip() is None
    exe = z.getinfo("otherhand.app/Contents/MacOS/otherhand")
    assert (exe.external_attr >> 16) & 0o111, "the app program lost its execute bit"
    assert "otherhand.app/Contents/Info.plist" in z.namelist()
    data = z.read("otherhand.app/Contents/MacOS/otherhand")
magic, n = struct.unpack(">II", data[:8])
assert magic == 0xCAFEBABE and n == 2, "not a two-architecture universal binary"
cpus = sorted(struct.unpack(">I", data[8 + 20 * i:12 + 20 * i])[0] for i in range(n))
assert cpus == [0x1000007, 0x100000C], f"unexpected CPU types {cpus}"
print("mac zip ok: otherhand.app is a universal binary (arm64 + x86_64) with its execute bit")
PYEOF

# ---------- Windows ----------
RUSTFLAGS="$REMAP" cargo zigbuild --release --target x86_64-pc-windows-gnu -p rd-gui
rm -rf "dist/$WIN" "dist/$WIN.zip"
mkdir -p "dist/$WIN"
cp "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release/otherhand-app.exe" "dist/$WIN/otherhand.exe"
check_no_machine_paths "dist/$WIN/otherhand.exe"
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$COMMIT/" packaging/desktop/START-HERE-windows.html > "dist/$WIN/START HERE.html"
python3 - "dist/$WIN" "dist/$WIN.zip" <<'PYEOF'
import os, struct, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
order = ["START HERE.html", "otherhand.exe"]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
    for n in order:
        z.write(os.path.join(src, n), n)
with zipfile.ZipFile(dst) as z:
    assert z.testzip() is None and sorted(z.namelist()) == sorted(order)
    d = z.read("otherhand.exe")
# PE header: subsystem 2 = Windows GUI (no console window).
pe = struct.unpack("<I", d[0x3c:0x40])[0]
assert d[pe:pe + 4] == b"PE\0\0"
sub = struct.unpack("<H", d[pe + 24 + 68:pe + 24 + 70])[0]
assert sub == 2, f"otherhand.exe would open a console (subsystem {sub})"
print("windows zip ok: otherhand.exe is a GUI-subsystem program (no console)")
PYEOF
echo "mac:     $(pwd)/dist/$MAC.zip ($(du -h "dist/$MAC.zip" | cut -f1))"
echo "windows: $(pwd)/dist/$WIN.zip ($(du -h "dist/$WIN.zip" | cut -f1))"
