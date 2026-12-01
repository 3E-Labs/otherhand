# Setting up the otherhand relay

One page. You only need a relay if your devices are in different places (home, office, a phone hotspot)
and are not all on Tailscale. On one network, or over Tailscale, devices reach each other without it.

**What it is.** A small server with a public address. It is the meeting point that lets two devices behind
home routers find a path to each other (hole-punching), and the fallback that carries their traffic when no
direct path works. It carries encrypted bytes it cannot read. It serves only the devices in your network.
It does see which devices connect, from which IP address, when, and how many bytes (see `SECURITY.md`).
Without one, "away from home" works only if one side is reachable directly.

**This setup does not deploy anything by itself.** Run it on a server you choose, from any provider.
Nothing in this repository logs in to a server for you, and nothing of ours runs one.

## What the server needs

- A Linux server with a public IPv4 address, 256 MB of memory is enough.
- A DNS name pointing at it, for example `relay.example.com` (an `A` record).
- Open to the internet: **443/tcp** (HTTPS), **7842/udp** (address discovery) and, optionally, the
  member port **47110/udp** (so members can also reach the relay itself directly). The program also
  listens on 80/tcp by default; keep that closed to the internet and add `--http 127.0.0.1:8080`, or open it.
- The `otherhand` program for Linux x86_64 (`cargo build --release -p rd-app`, copy
  `target/release/otherhand` to `/usr/local/bin/`).
- A user that is not root and may bind low ports (see the unit below).

## Steps

1. **Make the first device ready.** On your first device, run `otherhand node --invite` (or press *Add a
   device* in the app) to get a join code. The relay joins like any other device, so it needs the
   first device reachable directly for this one step (same network, Tailscale, or a public address).
2. **On the server**, as the service user, join once (the relay is a member that cannot be controlled):

   ```
   otherhand relay --join otherhand-join-1:... --domain relay.example.com --production
   ```

   Run this once **in a terminal** (it asks you to compare four check words: type yes there, and say yes
   on the first device too). When it prints "Relay running", press Ctrl-C and let the service below take
   over; the join is saved, so later runs do not need `--join`. Without `--production` it uses Let's Encrypt's test service, which is
   good for a first try: members will not trust that certificate.
   Your own certificate instead: `--cert fullchain.pem --key privkey.pem`.
   No TLS at all (only on a LAN or tailnet, or behind your own proxy): `--http 0.0.0.0:80`.
3. **Run it as a service.** `/etc/systemd/system/otherhand-relay.service`:

   ```
   [Unit]
   Description=otherhand relay
   After=network-online.target
   Wants=network-online.target

   [Service]
   User=otherhand
   Environment=OTHERHAND_HOME=/var/lib/otherhand
   ExecStart=/usr/local/bin/otherhand relay --domain relay.example.com --production --http 127.0.0.1:8080 --contact you@example.com
   AmbientCapabilities=CAP_NET_BIND_SERVICE
   Restart=on-failure
   StateDirectory=otherhand

   [Install]
   WantedBy=multi-user.target
   ```

   Then `systemctl enable --now otherhand-relay`. The certificate is kept in the state folder and renewed
   by the program. Firewall: allow 443/tcp, 7842/udp (and 47110/udp if you want it).
4. **Tell the network about it.** On the first device: Settings > Advanced > Helper server, enter
   `https://relay.example.com` and Save (or `otherhand set-relay https://relay.example.com`). Other devices
   pick it up the next time they meet a member, and use it after they restart otherhand.
5. **Check.** `otherhand members` on any device shows each member's last path; "through the relay" means
   it is carrying that pair. To go back: Settings > Advanced > Helper server > Remove.

## Good to know

- The relay is a member, so it sees the member list and the address records. It cannot add or remove
  members and cannot read sessions.
- A brand-new device cannot join through the relay. Joining needs the first device reachable directly.
- If the relay is down, devices that can reach each other directly are not affected.
- To remove the relay from the network, remove the device named `relay` like any other member, and clear
  the relay setting.
- A viewer window on a device competes with that device's main program for its relay slot; while a viewer
  is open over the relay, others may not reach that device through the relay. Direct paths are unaffected.
- The certificate code paths (Let's Encrypt and PEM) are compiled and covered only by a loopback test over
  plain HTTP; they have not been run against a real domain yet. Try the test service first.
