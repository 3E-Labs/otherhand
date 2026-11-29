# Security

otherhand can see a computer's screen and control its mouse, keyboard,
clipboard and files. This page says what it protects against, how, and what
it does not protect against yet.

## Reporting a problem

Please do not open a public issue for a security problem. Use GitHub's
private reporting on this repository (Security tab, "Report a vulnerability"),
or email **3e@eeestudios.com** with `otherhand security` in the subject. Include
the version or commit you used, what you did, what happened, and what an
attacker could gain from it. We aim to reply within 7 days. When a fix ships,
we credit you in the release notes unless you ask us not to.

otherhand is new software (first public release 0.2.0). **It has not had an
external security review.** The design and the tests are written so a reviewer
can start from this page and from the permission gate tests in `rd-core`.

## The model in one paragraph

A otherhand network is a private set of devices. The first device you open starts it and holds the
**network key**; it signs the member list (the **roster**). Every other device joins once with a
one-time code. Members find each other from the signed address records they swap, connect straight
to each other, and every session is end to end encrypted between the two devices. There are no
accounts and no otherhand servers. The only optional server is a **relay you run yourself**.

## What it protects against

- **Strangers connecting.** A device accepts connections only from members of the roster signed by the
  network key. There is no password to guess and no public ID to scan for. Devices are identified by
  their Ed25519 public key, checked by the TLS handshake itself. A stranger who connects to the member
  port gets "not a member" and nothing else, not even the member list.
- **A changed or replayed roster.** Each device pins the network key the first time it joins. Rosters
  signed by any other key, and rosters older than the one a device has, are refused. Address records
  are signed by their own device and only newer ones are taken.
- **Guessing the join code.** The code holds a one-time secret (48 bits). It is used with SPAKE2, so
  the secret is never sent and cannot be tested offline. Each code works for one attempt: the first
  well-formed attempt uses it up, right or wrong, and it expires after 10 minutes. The join ends with a
  key confirmation bound to the encrypted connection, and **four check words** that both people compare
  on the two screens; anyone in the middle would make them differ. Only the device that holds the
  network key can accept a join, and only after its owner says yes.
- **A controller doing more than it may.** Every message is checked against the session's permissions
  before it is handled: the intersection of what the controller asked for, what the roster allows and
  what the host's own policy allows. A message that is not allowed ends the session. The check is a
  single exhaustive table, tested against every message under every permission set.
- **Oversized or malformed messages.** Each message has a length limit that is checked before memory is
  allocated, with a small limit before the session is accepted.
- **Files escaping their folder.** Received file names may not contain folders, `..`, drive letters,
  control characters or reserved names. Files are written with no-follow and create-new, checked
  against their size and SHA-256, and never overwrite an existing file. The controller applies the same
  rules to files it fetches.
- **Someone covering their tracks.** Each host keeps a session log in which every entry is chained to
  the one before and signed with the host's key. `otherhand audit --verify` checks the whole chain.
- **A session nobody at the host can see.** While a session is on, the host shows a banner with the
  controller's name and its permissions, on top of other windows. There is no option to hide it.
- **Third parties.** otherhand never contacts n0's public relays or address lookup service, or any other
  service. Router port opening (UPnP / NAT-PMP) is off. Devices are reached, in this order, by a
  direct address (same network, Tailscale, or a public address), by hole-punching through your relay's
  help, or through your relay.

## What each party can and cannot see

| Party | Can see | Cannot see or do |
|---|---|---|
| **A member** (device in the roster) | The member list, each member's name and roles, and the addresses members published. What it is permitted to do to a host. | Read another pair's sessions. Add or remove members (only the key holder can). Change the roster without the key. |
| **The key holder** | Everything a member sees. It signs the roster. | Read other pairs' sessions. |
| **The relay** (if you run one) | Which devices (by key) connect to it, from which IP address and when, how many bytes move, and the member list and address records (it is a member, a headless one that cannot be controlled). | The content of any session: screens, keys, clipboard and files are encrypted end to end between the two devices. Adding members. Joining a new device (a brand-new device cannot join through the relay). |
| **Someone on the network path** (Wi-Fi, ISP) | That two IP addresses exchange encrypted UDP, and how much. | Content, names, member list. |
| **A stranger who finds the member port** | That something answers there. | Anything else: they are closed as "not a member". |
| **Someone who gets a whole join code** | That they can start a join. | Finish it: the first device shows their device name and four words and asks yes or no, and nothing is added without a yes. The code is used up by the attempt. |
| **otherhand's authors** | Nothing. There is no server, no account and no telemetry. | |

## When something goes wrong

- **Remove a device.** On the first device, press Remove next to it (or `otherhand remove NAME`). It signs
  a new roster without that device and sends it to every member it can reach right away. A removed
  device is refused by every member that has the new roster, and any open session it has on a host is
  closed within about two seconds. Members that are switched off learn it the next time they meet a
  member that knows. **Until then, a member that has not yet heard still trusts the removed device**;
  that window is as long as the member stays off the network.
- **A device is lost or stolen.** Remove it from the first device. The device's own key is the only
  thing that proved it, so once every member has the new roster it cannot connect anywhere. If the
  thief can unlock the device before you remove it, they have what that device was permitted to do
  until then; treat it like a lost phone, and remove it quickly. Device keys are stored as files only
  the user can read (see below), not in a hardware key yet.
- **The first device is lost.** The network key is only there. Without a backup the network cannot add or
  remove members any more: start a new one. With a backup (Network settings > Back up the network key,
  an AES-256-GCM encrypted file with a passphrase of at least 12 characters), another member can restore
  the key (Take over the network key) and carry on; then remove the lost device. Use the key on one device
  at a time: two devices that both hold it can each sign a different roster.
- **A backup file is stolen.** The file is protected by its passphrase (PBKDF2-HMAC-SHA256, 600,000
  rounds). A strong passphrase makes it useless; a weak one lets the thief take over the network from any
  device that holds the roster. Keep the file and the passphrase apart. A later version may move to a
  memory-hard function (Argon2).
- **A join code is stolen or leaked.** Whoever holds the whole code can start a join, once, within ten
  minutes. They are added only if the person at the first device clicks yes, and that screen shows the
  newcomer's device name and four check words to compare with the person who is really adding a device;
  click no if you did not expect it. Treat the code as private anyway. If it may have leaked, press New
  code: that replaces the open one. A stranger who can reach the first device can also use up an open code
  by sending one attempt, which stops the real person from joining until you make a new code. That is an
  annoyance, not a way in.
- **The first device is off.** Everyone already in the network keeps working with each other. Only
  adding and removing members need the first device, and the app says so ("the first device must be on
  to approve").

## What it does not protect against

- Someone who already controls the host or controller computer (malware, or another admin account)
  can read the keys in the config folder.
- Keys are stored as files readable only by your user, not in a hardware key or the system keychain yet.
- A removed device keeps access to a member until that member has seen the new roster (see above).
- **A relay sees metadata** (who connects, from where, when, how much). It cannot read sessions. If that
  matters, do not set a relay: devices then reach each other directly (same network, Tailscale, or a
  public address) and nobody sits in the middle at all.
- **Without a relay, devices in different places that are both behind home routers may not be able to
  connect.** The relay is the meeting point that lets them find a way through. Say this plainly to
  anyone you set otherhand up for.
- **Joining a brand-new device needs the first device to be reachable from it directly** (same network,
  Tailscale, or a public address). The relay does not carry a join.
- **A viewer window and the node of the same device compete for one relay slot** (iroh gives the newest
  connection of a key the traffic). While a viewer window is open over the relay, other devices may not be
  able to reach that device through the relay until it is closed. Direct paths are not affected.
- A fork of the roster (two devices that both hold the network key) is not detected.
- otherhand has had no external security review (said again on purpose).
- On X11, any program on the host can already read the screen and send input; otherhand does not change
  that.
- On Windows, any administrator on the host can read the keys, in the user folder or the service folder.
- On Windows, a session may stay open (and its banner up) after the controller loses its connection
  without closing, until the connection times out.
- On a Mac, the app needs Local Network, Screen Recording and Accessibility permission. macOS decides
  those; otherhand cannot switch them on.

## Keys and files

| File | What it is | Mode |
|---|---|---|
| `device.key` | This device's private key | 0600, refused if wider |
| `owner.key` | The network key, only on the first device (or after a restore) | 0600, refused if wider |
| `owner.pub` | The pinned network public key | 0600 |
| `roster.bin` | The signed member list | 0600 |
| `records.bin` | Signed address records of members | 0600 |
| `mesh.toml` | Marks the folder as a network member (format 1) | 0600 |
| `policy.toml` | This host's own limits | 0600 |
| `audit.log` | The signed session log | 0600 |

The config folder is created with mode 0700.

### On Windows

Windows has no file modes, so the "0600, refused if wider" checks above are
for Linux. On Windows the keys are protected by the folder they are in:

- **Run as your user:** `%APPDATA%\otherhand`. Windows lets only you, SYSTEM
  and administrators read your profile folders.
- **Run as the service:** `%ProgramData%\otherhand`. `--system init` and
  `service install` remove the inherited permissions from this folder and
  allow only SYSTEM and Administrators (by their fixed IDs, so it works in
  any Windows language).

## The Windows service

The service is optional. It exists because Windows keeps normal programs away
from the lock screen, the sign-in screen and UAC prompts.

- The service runs as SYSTEM. It starts one helper, also as SYSTEM, inside
  the session at the physical screen, and restarts it when that session
  changes. The helper is the host: it follows whichever desktop has the
  input, so the lock screen and UAC prompts can be seen and used.
- This means a flaw in how the host handles network messages would be a
  flaw with SYSTEM rights. The same checks apply as for a user host: only
  roster devices get a session, and every message passes the permission
  gate before it is handled. Use the service only if you need the lock
  screen or UAC prompts.
- `service install` copies the program to `%ProgramFiles%\otherhand`, where
  only administrators can change it, and the service runs that copy. A
  normal user cannot replace the file that runs as SYSTEM.
- If the host's policy asks before each session, the question appears in a
  window on the desktop that has the input, the lock screen included.
