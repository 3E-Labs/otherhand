<p align="center">
  <img src="assets/logo/otherhand-512.png" width="96" alt="otherhand icon: the 3E mark inside a cobalt frame, with a pointer">
</p>

<h1 align="center">otherhand</h1>

<p align="center">See and use your own computers from your other computers, with no account and no company server.</p>

<p align="center">
  <a href="https://github.com/3E-Labs/otherhand/releases">Download</a> ·
  <a href="#install">Install</a> ·
  <a href="#using-it">Using it</a> ·
  <a href="#what-it-does-not-do">What it does not do</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20(X11)-1F3CFF" alt="Platforms: Windows, macOS, Linux (X11)">
  <img src="https://img.shields.io/badge/release-0.2.0-1F3CFF" alt="Release 0.2.0">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-1F3CFF" alt="Licence: MIT"></a>
</p>

<p align="center"><sub>An open source tool from <a href="https://github.com/3E-Labs">3E Labs</a></sub></p>

<p align="center">
  <img src="docs/images/triple-e-banner.jpg" width="880" alt="Triple E, the 3E Labs mascot, at his desk looking at a second screen; beside him, two otherhand windows: the live view of another computer, and the list of devices with who is online">
</p>

---

You have a desk computer, a laptop and maybe a home server, and you want to
see and use one from another. otherhand lets the computers you own find each
other and open a session: you see the other screen, use its mouse and
keyboard, copy text across and move files. Only devices you have added
yourself can connect, and each one can only do what you allowed it.

No account, no sign-up, no server of ours. Devices talk to each other
directly, over your own network or Tailscale, or through a relay you run
yourself.

otherhand is new: this is the first public release. Read
[What it does not do](#what-it-does-not-do) and [Security](#security) before
you rely on it.

<p align="center">
  <img src="docs/images/window-ready.png" width="380" alt="The otherhand window on a Mac: the Get this Mac ready card, this computer with its three network words, the choice of connecting straight away or asking first, and the start of the device list with a Connect button">
  <img src="docs/images/window-devices.png" width="380" alt="The same window with a note that no relay is set and what that means for two devices in different places">
</p>

## Requirements

- **Windows 10 or 11**, 64-bit, or
- **macOS 11 or newer**, Apple silicon or Intel, or
- **Linux with an X11 session** (command line only, built from source;
  Wayland without XWayland is not supported yet).
- A network path between your devices: the same local network, Tailscale, a
  public address, or a [relay you run](docs/relay-setup.md) for two devices
  in different places that are both behind home routers.

## Install

Download the zip for your system from the
[releases page](https://github.com/3E-Labs/otherhand/releases). Each zip holds
the app and a `START HERE.html` page with the steps and pictures of what your
system will ask. `SHA256SUMS` on the same page lets you check the download.

The apps are **not code-signed by a company**, so your system will warn you.
This is expected, and the steps below say what to press. If you would rather
not trust a download, build it yourself (see
[Build from source](#build-from-source)).

### macOS

1. Open the zip, then double-click **otherhand**.
2. macOS says it cannot check otherhand for malware. Press **Done** (not
   "Move to Bin").
3. Open **System Settings**, then **Privacy & Security**, scroll to Security
   and press **Open Anyway** next to "otherhand was blocked". On macOS 14 or
   older, right-click the app, choose **Open**, then **Open** again.
4. Press **Install in Applications**. The app copies itself there and opens
   from there, which keeps the permissions below working.
5. Follow **Get this Mac ready** in the window: Local network, Screen
   Recording and Accessibility, one button each. otherhand notices when you
   switch it on. After Screen Recording, it restarts itself once.

The Mac app is signed with a certificate we made ourselves
(`otherhand (3E Labs)`), not one from Apple, and it is not notarized. That is
why macOS warns. The certificate stays the same between releases, so macOS
keeps your permission grants when you update.

### Windows

1. Unzip the file anywhere you like and run **otherhand.exe**.
2. Windows may say "Windows protected your PC". Press **More info**, then
   **Run anyway**. The Windows build has no code signature at all.
3. Windows Firewall may ask once: allow private networks (and public, if
   Tailscale shows as public).

To remove otherhand, delete `otherhand.exe` and the folder
`%APPDATA%\otherhand-app`. On a Mac, drag the app to the Bin and delete
`~/Library/Application Support/otherhand-app`.

### Coming from farhand

otherhand is the new name of farhand, which was only ever used inside our own
testing. If you have a farhand app:

- Quit farhand first. On first start otherhand copies farhand's folder, so
  the computer keeps its place in your network and nothing has to be joined
  again. The old folder is left where it is.
- **macOS will ask for Local network, Screen Recording and Accessibility one
  more time**, because the app's identity changed and macOS ties those
  permissions to it. The list in the window walks you through it.
- Old and new versions cannot talk to each other. Update every computer.

## Using it

- Open otherhand on your first device and press **Start my network**. Give
  the device a name.
- Press **Add a device**, then **Copy code**. Send the code to the other
  computer in any way you like (a message to yourself, an email, AirDrop, a
  USB stick). It works once and ends after ten minutes.
- On the other computer, open otherhand. It sees the code on the clipboard
  and shows **Join that network**.
- Both screens now show the same four words. If they match, press **Yes,
  they match** on each. If they differ, press **No**: someone else got the
  code.
- Devices then list each other with who is online. Press **Connect** next to
  one to open a live window: the other screen, its mouse and keyboard,
  clipboard text and files.
- While a session is on, the controlled computer shows a small blue banner
  at the top of its screen with the controller's name and what it may do.
  There is no way to hide it.
- Your other devices can connect to a computer while otherhand is open on it.
  Keep its window open; you can minimise it.
- On each computer you choose whether a connection is accepted straight away
  or only after someone there says yes.

The first device holds the **network key**. Adding or removing a device needs
that device to be on. Everything else works without it. Back the key up in
**Network settings**, under *Back up the network key*, with a passphrase of at
least 12 characters.

### The command line

The same program has a command line (build it from source). On Linux it is the
only interface.

```
otherhand init --name laptop --roles host,controller --owner
otherhand node --invite              # prints a join code; keep it running

otherhand init --name desk --roles host,controller
otherhand join otherhand-join-1:...
otherhand node

otherhand members
otherhand view desk
```

Other commands: `snapshot`, `clip`, `send`, `files`, `fetch`, `input`,
`set-perms`, `remove`, `key backup`, `set-relay`, `relay`, `policy` and
`audit`. Run `otherhand --help` for all of them. In PowerShell, put lists with
commas in quotes, for example `--roles 'host,controller'`.

On Windows the host can also run as a service, to reach the lock screen and
UAC prompts: `otherhand service install` from a PowerShell opened as
administrator. [SECURITY.md](SECURITY.md#the-windows-service) says what that
means.

## What it does not do

- **No audio, no printing, no sessions with several controllers at once.**
- **No Wayland, Android or iOS.** On Linux there is no window app yet and no
  login screen.
- **No video encoding.** The screen is sent as compressed tiles, which suits a
  local network or Tailscale. A slow link will look slow.
- **No hidden sessions and no hiding the banner.** That is on purpose.
- **No guest access** for people who are not you.
- **No accounts, and no public relays or directory servers from us.** None
  are needed. otherhand never contacts any other service either: there is no
  update check and no telemetry.
- **On Windows**, it cannot send Ctrl+Alt+Del yet, and the viewer cannot pass
  on keys Windows keeps for itself (the Windows key, Alt+Tab).
- **The mouse pointer is not drawn into the picture yet**, on any system.
- **Not tested on every machine.** The Windows app was cross-built from Linux
  and has had less hands-on checking than the Mac and Linux builds. If
  something does not work, please [open an issue](https://github.com/3E-Labs/otherhand/issues).

## Privacy

Nothing goes to us or to any company server. otherhand has no account, no
telemetry and no update check.

- **Stored on each device**, in `otherhand-app` under your user's application
  data folder: the device key, the signed roster of your devices, the host's
  rules, the last seen addresses of your other devices, and on hosts a
  session log. The files are readable only by you.
- **Sent between your devices**: the screen, input, clipboard text and files of
  a session, encrypted end to end (QUIC with TLS 1.3, keys pinned to each
  device).
- **Through a relay**, if you set one: the same encrypted traffic, which the
  relay cannot read. The relay can see which devices connect to it, from which
  address and when. It only serves devices in your network.

## Security

otherhand can see your screen and control your mouse and keyboard, so it
treats every connection as hostile until proven otherwise.

- A device accepts a connection only from a member of a roster signed by your
  network key. There is no password to guess and no public ID to scan.
- A join code is used with SPAKE2: the secret is never sent, a code works for
  one attempt, and both people compare four words.
- Every message from a controller is checked against the session's
  permissions before it is handled.

**otherhand has had no external security review.** The design and the threat
model are in [SECURITY.md](SECURITY.md), written so a reviewer can start from
them. Please report security problems privately, not in a public issue; see
[SECURITY.md](SECURITY.md#reporting-a-problem).

## How it works

Each device has an Ed25519 key, and its public key is its address. The network
key, kept on the first device, signs a roster: the list of your devices,
their roles and what each controller may do. Joining uses a one-time secret
in the code with SPAKE2, so the secret is never sent, a key confirmation
bound to the encrypted connection, and four check words. Members swap the
signed roster and signed address records every few seconds, so each learns the
others. Sessions run over QUIC (the [iroh](https://github.com/n0-computer/iroh)
library), directly, or through a relay you run. Devices are reached in this
order: a direct address (same network, Tailscale, a public address), then
hole-punching with the relay's help, then through the relay.

```
crates/rd-core      keys, roster, permissions gate, protocol, audit log, file rules, tile codec
crates/rd-platform  screen, input, clipboard and banner per OS (X11, Windows, macOS; a test backend)
crates/rd-net       joining, mesh sync, host, controller, relay (iroh / QUIC)
crates/rd-gui       the otherhand window app (Windows and Mac): egui, a CPU rasteriser, thin native shells
crates/rd-app       the otherhand command line app and the Windows service
scripts/            end-to-end checks, the app builds, the icon and picture scripts
packaging/          the START HERE pages, the Mac Info.plist, macOS link stubs
docs/               decisions, roadmap, relay setup, manual test checklist
assets/logo/        the logo: SVG master, PNG sizes, .ico and .icns
```

## Build from source

Needs Rust 1.91 or newer.

```
cargo build --release
cargo test --workspace
scripts/e2e-linux.sh        # needs Xvfb; uses displays :91 and :92
```

`target/release/otherhand` is the command line app and
`target/release/otherhand-app` the window app.

**The Windows and Mac apps, built on Linux.** `scripts/build-desktop-apps.sh`
builds both, with no Windows or Apple SDK. It needs zig and
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild), the Rust
targets `x86_64-pc-windows-gnu`, `aarch64-apple-darwin` and
`x86_64-apple-darwin`, and `rcodesign` for the Mac signature. The Mac build
links the Apple frameworks against the text stubs in
[packaging/macos-stubs](packaging/macos-stubs); at run time the Mac supplies
the real ones. The release zips are made by this script from the tagged
commit. Building on Windows or a Mac with the usual Rust setup should work
but is not what we tested.

For real hardware, follow [docs/manual-test-checklist.md](docs/manual-test-checklist.md).

## Licence

MIT. See [LICENSE](LICENSE). Copyright 3E Studios LLC. Every dependency has a
permissive licence (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0,
CDLA-Permissive-2.0 and similar); none is copyleft-only, and no code comes
from RustDesk. The window app bundles the Geist and Space Grotesk fonts under
the SIL Open Font License; the licence texts are in
[crates/rd-gui/assets/fonts](crates/rd-gui/assets/fonts).

## About the pictures

Triple E, the mascot of 3E Labs, is drawn from our own character art. The
banner above places that art next to two real otherhand windows. The
remote screen in the banner is a demo picture, not a real computer. The
window pictures were made by the app's own screenshot mode, with made-up
device names.

---

<sub><b>3E Labs</b> makes open source tools anyone can use, datasets
technical teams can rely on, and custom software for companies and
institutions. <a href="https://github.com/3E-Labs">More from 3E Labs</a>.
3E Labs is the public name of 3E Studios LLC.</sub>
