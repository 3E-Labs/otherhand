# Decisions

The choices that shape otherhand, and why. Each stays until someone has a
reason to change it.

| Decision | Taken | Why |
|---|---|---|
| Licence | MIT, copyright 3E Studios LLC. No RustDesk (AGPL) code. | Anyone can use, change and ship it. |
| Name | otherhand. One macro in `crates/rd-core/src/names.rs` and the `[[bin]]` names in `crates/rd-app/Cargo.toml` and `crates/rd-gui/Cargo.toml` hold it. | Checked against package registries (crates.io, npm, PyPI, Homebrew), GitHub and web search for products in the same field before the first release. Two earlier candidates were dropped for clashes. A trademark search by a person is still open. |
| Public relays and lookup | Off. The n0 public relays and lookup service are never used. A relay is used only if the network names one. | No third party should see that two devices talk. |
| How devices reach each other | Direct and Tailscale first; then a relay you run (`otherhand relay`). No paid hosting is needed or offered. | Nothing of ours sits in the middle. |
| Router port opening | UPnP and NAT-PMP **off**. (The networking library's default is on.) | A tool about private access should not open your router by itself. |
| Code signing | The Mac app is signed with a certificate we made (`otherhand (3E Labs)`), so macOS keeps permission grants between updates; it is not notarized. The Windows app is unsigned. | Apple signing and a Windows certificate cost money and a company account. The warnings are explained in the README. |
| External security review | Not done yet. | It is paid. [SECURITY.md](../SECURITY.md) is written so a reviewer can start there. |
| Guest access | Later, off by default. | The first release is for your own devices only. |
| Platforms | Linux (X11), Windows and macOS. Linux first because it can be tested unattended. | |

## Choices made while building

| Choice | Taken | Why |
|---|---|---|
| Windows toolchain | `x86_64-pc-windows-gnu`, linked by zig through cargo-zigbuild | Builds on Linux with no Microsoft SDK, so no licence has to be accepted. |
| Window app | egui draws, a small CPU rasteriser paints, a thin native layer per OS shows the pixels (Win32, Cocoa through objc2). No web view, no big GUI toolkit. | Both apps cross-build from Linux. |
| Mac build | Links the Apple frameworks against text stubs (`packaging/macos-stubs`); every system call is looked up at run time. | No Apple SDK on Linux. |
| Lock screen and UAC | A SYSTEM service plus one SYSTEM helper in the console session | The usual way to reach the secure desktop. The service itself never touches the screen. |
| Key storage on Windows | Folder permissions (user profile, or ProgramData locked to SYSTEM and Administrators) | Windows has no file modes. The system keychain is in "Later" in the [roadmap](ROADMAP.md). |
| Approving a session at a service host | A Yes/No window on the desktop that has the input | The service has no terminal to ask in. |
| Session banner | On every platform, no option to hide it | No hidden sessions. |
| Windows clipboard | `clipboard-win` called directly (not through `arboard`); a read waits out a busy or just-rewritten clipboard for up to about a second and fails loudly instead of returning an empty string | A read right after a write came back empty: other programs (clipboard history, managers) open and may rewrite the clipboard after each change. Rules and tests: `crates/rd-platform/src/clip_read.rs`. |

## The private network

| Choice | Taken | Why |
|---|---|---|
| Shape | One private network per owner. The first device starts it and shows a code; others join with one code. Members sync with each other. | Open it and the devices appear, but private and with no accounts. |
| Who is a member | The signed roster under the network key. Never an address, never Tailscale. | A device's Tailscale address is one more way to reach it, not a way in. |
| Network key | Stays on the first device. Encrypted backup (AES-256-GCM, PBKDF2-HMAC-SHA256 with 600,000 rounds, 12+ character passphrase) and a restore on another member. Adding and removing members need the key holder, and the app says so. | The key never travels on its own. A memory-hard function (Argon2) may replace PBKDF2 later. |
| Join | SPAKE2 on a one-time secret in the code, bound to the connection, four check words on both screens, the first device says yes. Ten minutes. The first well-formed attempt uses the code up. | A stranger who reaches the port can use up an open code (an annoyance, not a way in); documented in SECURITY.md. |
| Reaching devices | Direct (LAN, Tailscale, public), then hole-punching with the network's relay, then through it. | |
| Relay | `otherhand relay`: a headless member that cannot be controlled, with HTTP, PEM TLS or Let's Encrypt, and address discovery on UDP. Built and tested on loopback; the certificate paths have not been run against a real domain. | Setup page: [relay-setup.md](relay-setup.md). |
| Joining through the relay | Not supported. | A new device has no proof of membership to give the relay yet. |
| Older test folders | On first start, the app and the command line copy the config folder of the pre-release name to the new name (the old one stays), and the Windows app drops the old start-with-Windows entry. | The device keeps its key and its place in the network. Covered by tests. The new bundle id means macOS asks for its permissions again. |
