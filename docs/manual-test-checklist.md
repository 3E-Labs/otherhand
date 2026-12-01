# Manual test checklist (real hardware)

The automated checks run on one machine with virtual screens
(`scripts/e2e-linux.sh`, `scripts/e2e-mesh.sh`). This list is for real
computers. Write the date, the machines and the result next to each line.

Setup: computers A and B, on the same network or the same tailnet. `host` is
an alias of `node`.

## The private network

`scripts/e2e-mesh.sh` and `scripts/e2e-mesh-mac.sh` cover the parts a script can check. By hand:

- [ ] `otherhand init --name A --roles host,controller --owner` on A prints three network words.
- [ ] `otherhand node --invite` on A shows a join code under 300 characters.
- [ ] On B: `otherhand init --name B --roles host,controller`, then `otherhand join <code>`: both screens show
      the same four check words. Answering `n` on either side adds nothing.
- [ ] The same code a second time fails. A wrong code fails and A shows a fresh one.
- [ ] After `y` on both, `otherhand members` on A and on B lists A and B.
- [ ] A third device C joins with the next code: B lists C without B and C ever meeting, within about
      30 seconds. `otherhand node` on each shows the others online (and how: direct, over Tailscale,
      through the relay).
- [ ] `otherhand remove C` on A: B and A refuse C right away, C's node says nobody accepts it, B and A still
      work together. A session C had open closes within a few seconds.
- [ ] `otherhand key backup --out FILE` on A (passphrase 12+ characters); a wrong passphrase on `otherhand key
      restore FILE` on B fails; the right one makes B hold the network key.
- [ ] With Tailscale off on both machines (same Wi-Fi), `otherhand view B` from A works with no address.
- [ ] The app (Windows and Mac): Start a new network, Add a device, Join a network, the same four words, the
      list with Connect, Remove with confirmation, Settings (when a device connects, key backup, Advanced).
- [ ] Two devices in different places with a relay set up per `docs/relay-setup.md`: both listed online,
      Connect works, the list says "through the relay" or "direct" truthfully.


## The apps

- [ ] **macOS:** the zip opens, the app is blocked once, Open Anyway in
      Privacy & Security lets it run, Install in Applications copies it and
      opens the copy. The setup steps finish after
      you switch Local network, Screen Recording and Accessibility on.
- [ ] **macOS, from an earlier test build:** with a config folder of the pre-release name present,
      the first start shows the same device and network, the old folder is
      still there, and macOS asks for its three permissions again.
- [ ] **Windows:** otherhand.exe runs with no console window; SmartScreen's
      More info / Run anyway lets it start; the firewall asks once.
- [ ] Start a new network on the first computer, Add a device, Copy code; the other computer joins with the
      code; the same four words on both; They match on both; the list shows both.
- [ ] Connect opens a live window: the screen follows changes, the mouse, scroll, keys and clipboard buttons work.
- [ ] The banner shows on the controlled computer while the session is on and goes away at once when it ends.
      On a Mac its Stop button ends the session.
- [ ] **From farhand or 0.2.0:** a computer that ran farhand opens on Your devices, not on Join; a roster
      made by farhand still opens; a second start changes nothing in the old folder.
- [ ] Ask me first: the controlled computer asks before each session; No refuses.

## Sessions

- [ ] `otherhand host` on B lists its addresses.
- [ ] `otherhand view B` on A opens a window showing B's screen within a few
      seconds, and it follows changes on B (move a window there).
- [ ] Moving the mouse in the window moves B's pointer to the same place.
- [ ] Clicks, right-click, scroll and typing (including capitals and
      symbols) arrive on B.
- [ ] Two monitors on B: `otherhand view B --monitor 1` shows the second one,
      and the pointer stays on it.
- [ ] `otherhand clip B set hello` then paste on B gives `hello`. Copy text on
      B, then `otherhand clip B get` prints it.
- [ ] `otherhand send B somefile` puts it in B's inbox; sending again gives
      `somefile (1)`.
- [ ] A file in B's outbox shows in `otherhand files B` and `otherhand fetch B
      NAME` saves it with the same bytes.
- [ ] Closing the viewer window ends the session; `otherhand audit` on B shows
      the session start and end.


## Limits

- [ ] `otherhand set-perms A view` on A, then `otherhand view B`: the screen
      shows, but input in the window does nothing on B. Set it back with
      `otherhand set-perms A all`.
- [ ] `otherhand policy --max-perms view` on B: same result even with `all` in
      the roster.
- [ ] `otherhand policy --unattended false` on B: B asks before each session;
      answering `n` refuses it.
- [ ] A third computer C set up with its own `init` (not paired) cannot open
      a session with B, even with a copy of the roster.
- [ ] `otherhand remove C` after C has joined: C can still reach a host until the
      host has seen the new roster, then is refused.
- [ ] `otherhand policy --tailnet-only true` on B: B lists only its Tailscale
      address; A reaches it over Tailscale.
- [ ] `otherhand audit --verify` on B says OK. Change one character in
      `audit.log`, and it reports the broken line.


## Relay

- [ ] `otherhand relay` on a machine you run, `otherhand set-relay
      http://<that machine>:47120` on A, then one session from A to B
      (devices learn the relay with the roster at the next session).
- [ ] `otherhand view B --relay-only` works through the relay.
- [ ] A device not in the roster is refused by the relay.


## Windows

### Windows host, with a Linux, Mac or Windows controller

Use the real config folders this time (no `--home`).

- [ ] Join the Windows PC to the network (`otherhand init --name win --roles host`,
      `otherhand join CODE`, `otherhand node`). Windows may ask about the
      firewall: allow private networks.
- [ ] `otherhand node` on Windows, `otherhand view win` on the controller: the
      screen shows and follows changes; the banner shows on Windows while
      the session is on and goes away when the window is closed.
- [ ] Pointer, clicks, right-click, wheel. Typing in Notepad: lower case,
      capitals, symbols (`!@#`), and with a non-US layout if you use one.
- [ ] Ctrl+C in Notepad on Windows, `otherhand clip win get` on the
      controller prints it; `otherhand clip win set hello`, Ctrl+V on Windows.
- [ ] Two monitors on Windows: `otherhand view win --monitor 1`.
- [ ] Open an administrator PowerShell on Windows. With the user host, input
      into that window is refused and the controller says why. (The service
      below reaches it.)
- [ ] A Windows controller: `otherhand view` from a Windows PC to a Linux or
      Windows host opens the viewer window and input works.

### The service: lock screen and UAC

Needs a second device as the controller, because the PC being tested gets
locked.

- [ ] In an administrator PowerShell: `.\otherhand --system init --name win
      --roles host`, `.\otherhand --system join CODE` (say yes on the first
      device), `.\otherhand service install`. It says installed and started.
- [ ] `otherhand service status` says Running. `C:\ProgramData\otherhand` cannot
      be opened by a normal user account.
- [ ] From the controller, `otherhand view win`: the desktop shows.
- [ ] Press Windows+L on the PC: the controller now shows the lock screen,
      and you can sign in from the controller (type the PIN or password).
- [ ] Start something that asks for UAC (for example, run PowerShell as
      administrator): the prompt shows on the controller and Yes works from
      there.
- [ ] Sign out and sign in as another user (if the PC has one): the session
      can be opened again after the switch.
- [ ] Restart the PC: the controller can reach the sign-in screen without
      anyone logging in.
- [ ] `otherhand --system policy --unattended false`: a Yes/No window asks on
      the PC before each session, also when it is locked.
- [ ] `otherhand service uninstall`: the service and firewall rule are gone;
      it says which folders it kept.

