# Roadmap

## In the 0.3.0 release

- A new window: setup one question at a time, your devices as cards, a new live
  window, a new session banner on the Mac, and every screen in a Windows form.
- A network made by farhand (the earlier name) opens on Your devices after the
  rename: its roster, address records, audit log and key backup are accepted,
  and new ones are written only in the otherhand form.
- Join has a Back button; a network that cannot be opened says so.

## In the 0.2.0 release

- Device keys, a network key, a signed roster with a version, and pinning of
  the network key by every member.
- A private network: one code to join (SPAKE2, four check words, one use, ten
  minutes), members that keep each other's signed roster and address records
  up to date, removal that is refused everywhere and closes an open session,
  and an encrypted backup of the network key.
- Sessions over QUIC (iroh), direct, over Tailscale or through a relay you
  run. No public relay, no lookup service, no router port opening.
- A default-deny permission gate: view, input, clipboard text, files to the
  host, files from the host. A host's own policy can lower any of them and can
  require someone at the host to say yes to each session.
- The screen as compressed 64 px tiles, sending only what changed; several
  monitors.
- Pointer, buttons, scroll, keys and text; clipboard text; files to an inbox
  and from an outbox.
- A signed, hash-chained session log on each host (`otherhand audit`).
- A session banner on the controlled computer, always on.
- Backends: X11 (XTEST, GetImage, RandR), Windows (DXGI Desktop Duplication
  with GDI as the fallback, SendInput, a SYSTEM service for the lock screen
  and UAC prompts), macOS (CoreGraphics, CGEvent), and a test backend.
- A window app for Windows and macOS, and a command line for all three.
- The optional relay (`otherhand relay`).

## Known gaps

- Ctrl+Alt+Del on Windows (it needs SendSAS and a policy setting).
- The Windows key and Alt+Tab in the Windows viewer (a keyboard hook would
  be needed).
- The mouse pointer drawn into the picture, on every system.
- The Mac capture call used is the older CoreGraphics one. Apple marks it
  obsolete from macOS 15, but it still works; ScreenCaptureKit is the
  replacement.
- A relay on a public server with a real domain and certificate, and
  hole-punching across two real home routers, have not been checked.
- Apple notarisation and a Windows code signature (both paid).

## Later

- H.264 or AV1 video for slow links, with hardware encoders where present.
- Wayland (portals and libei).
- A Linux window app.
- Guest invites for people who are not you: time-limited, view-only by
  default, off unless turned on.
- Android and iOS controllers.
- The network key in a hardware key or the system keychain.
- An external security review.
