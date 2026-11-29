//! Joining a network with one code.
//!
//! 1. The device that holds the network key opens an invitation. It shows ONE code: where to find
//!    it (its id, addresses, the relay) and a secret of six random bytes. The code works once and for
//!    ten minutes.
//! 2. The new device enters the code. It dials the first device and both run SPAKE2 on the secret.
//!    The result is bound to this exact encrypted connection (TLS exporter), so it cannot be passed
//!    on to another one, and the secret itself never crosses the network. A wrong secret fails once:
//!    the invitation is used up after the first well-formed attempt.
//! 3. As soon as the key is proven, BOTH devices show the same four check words and ask their person
//!    whether they match. The first device also shows the name the new device gave itself.
//! 4. Only after both said yes does the first device sign a new roster that includes the new device
//!    and send it, with the address records of all members. Nothing is saved before that on the new
//!    device, and the first device saves after the new device confirms it stored it.
//!
//! A stolen code lets a thief reach step 3 at most, where the person at the first device sees a
//! name they do not know, and the four words do not match anything they can compare. Whoever uses
//! the code first uses it up, so the real new device then fails loudly instead of the thief joining
//! quietly.

use crate::endpoint::{self, NetOptions};
use crate::mesh::{Ctx, NodeEvent};
use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use iroh::endpoint::Connection;
use rd_core::audit::Event;
use rd_core::mesh::SignedRecord;
use rd_core::names::{ALPN_JOIN, JOIN_PREFIX};
use rd_core::proto::Pair;
use rd_core::roster::{RosterDevice, SignedRoster};
use rd_core::store::Home;
use rd_core::wire::{MAX_PRE_AUTH, read_msg, write_msg};
use rd_core::{Perms, PublicKey, words};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A join code: where the first device is, plus the one-time secret.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct JoinCode {
    pub id: PublicKey,
    pub addrs: Vec<SocketAddr>,
    pub relay: Option<String>,
    pub secret: [u8; 6],
}

impl JoinCode {
    pub fn encode(&self) -> String {
        let bytes = postcard::to_allocvec(self).expect("code encodes");
        format!("{JOIN_PREFIX}{}", data_encoding::BASE32_NOPAD.encode(&bytes).to_lowercase())
    }

    pub fn decode(s: &str) -> Result<JoinCode> {
        let compact: String = s.split_whitespace().collect();
        let body = compact.strip_prefix(JOIN_PREFIX).context("this is not a otherhand join code")?;
        let bytes = data_encoding::BASE32_NOPAD.decode(body.to_uppercase().as_bytes()).context("the code is damaged")?;
        let code: JoinCode = postcard::from_bytes(&bytes).context("the code is damaged")?;
        ensure!(code.addrs.len() <= 8, "the code is damaged");
        Ok(code)
    }
}

/// The few addresses worth putting into a code: the ones a device on another network could use, then
/// the local ones. Capped so the code stays short enough to paste.
pub fn code_addrs(addrs: &[String]) -> Vec<SocketAddr> {
    let mut v: Vec<SocketAddr> = addrs.iter().filter_map(|a| a.parse().ok()).collect();
    v.sort_by_key(|a| {
        // Tailscale and public first, then private LAN, IPv6 last.
        let ip = a.ip();
        let private = match ip {
            std::net::IpAddr::V4(v4) => v4.is_private(),
            std::net::IpAddr::V6(_) => false,
        };
        (ip.is_ipv6(), !rd_core::mesh::is_tailscale(&ip) && private)
    });
    v.dedup();
    v.truncate(5);
    v
}

type HmacSha256 = Hmac<Sha256>;

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).expect("hmac key");
    for p in parts {
        m.update(&(p.len() as u64).to_le_bytes());
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// Keys that come out of the exchange.
struct Agreed {
    key: [u8; 32],
    check: String,
}

/// Run SPAKE2 on the secret and bind the result to this connection. `theirs_first` is their SPAKE2
/// message when it has already been read (the first device reads it to know the attempt is real).
async fn exchange(
    conn: &Connection,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
    secret: &[u8],
    new_device: &PublicKey,
    first_device: &PublicKey,
    theirs_first: Option<Vec<u8>>,
) -> Result<Agreed> {
    let (state, msg) = Spake2::<Ed25519Group>::start_symmetric(
        &Password::new(secret),
        &Identity::new(concat!(rd_core::app_name!(), " join v1").as_bytes()),
    );
    write_msg(send, &Pair::Spake { msg }).await?;
    let theirs = match theirs_first {
        Some(t) => t,
        None => match read_msg::<_, Pair>(recv, MAX_PRE_AUTH).await? {
            Some(Pair::Spake { msg }) => msg,
            Some(Pair::Abort { reason }) => bail!("the other device stopped: {reason}"),
            _ => bail!("unexpected message while joining"),
        },
    };
    let shared = state.finish(&theirs).map_err(|e| anyhow::anyhow!("exchange failed: {e:?}"))?;
    let mut binding = [0u8; 32];
    conn.export_keying_material(&mut binding, b"join channel binding", b"")
        .map_err(|e| anyhow::anyhow!("channel binding: {e:?}"))?;
    let key = mac(&shared, &[b"key", &binding, new_device.as_bytes(), first_device.as_bytes()]);
    let check_bytes = mac(&key, &[b"check words"]);
    Ok(Agreed { key, check: words::encode(&check_bytes[..4]) })
}

/// What the new device learned.
pub struct Joined {
    pub owner: PublicKey,
    pub roster_version: u64,
    pub inviter_name: String,
    /// The name the network gave this device (it may have been made unique).
    pub name: String,
}

/// New device: join the network the code names. `confirm` gets the four check words as soon as the key is
/// proven (and blocks while a person compares them with the other screen).
pub async fn join(
    home: &Home,
    opts: &NetOptions,
    code: &JoinCode,
    confirm: impl FnOnce(&str) -> bool,
) -> Result<Joined> {
    ensure!(home.roster()?.is_none(), "this device is already in a network");
    let key = home.device_key()?;
    let me = key.public();
    let info = home.info()?;
    let mut opts = opts.clone();
    if opts.relay.is_none() {
        opts.relay = code.relay.clone();
    }
    let ep = endpoint::bind(key, vec![], &opts).await?;
    let result = async {
        // This throw-away endpoint is not where the device will be reached, so it claims no
        // addresses; the device's own node publishes the real ones as soon as it starts.
        let record = home.save_own_record(vec![])?;
        let strings: Vec<String> = code.addrs.iter().map(|a| a.to_string()).collect();
        let dial = endpoint::dial_addr(code.id, &strings, opts.relay.as_deref())?;
        let conn = tokio::time::timeout(Duration::from_secs(20), ep.connect(dial, ALPN_JOIN))
            .await
            .context("could not reach the first device (is it open, and is the code still valid?)")?
            .map_err(|e| anyhow::anyhow!("could not reach the first device: {e}"))?;
        ensure!(conn.remote_id() == code.id, "connected to a different device than the code names");
        let (mut send, mut recv) = conn.open_bi().await?;
        let agreed = exchange(&conn, &mut send, &mut recv, &code.secret, &me, &code.id, None).await?;
        write_msg(&mut send, &Pair::Confirm { mac: mac(&agreed.key, &[b"joiner confirms"]) }).await?;
        match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await? {
            Some(Pair::Confirm { mac: m }) if m == mac(&agreed.key, &[b"inviter confirms"]) => {}
            Some(Pair::Abort { reason }) => bail!("the first device refused: {reason}"),
            None => bail!("the first device closed the connection (wrong or used-up code?)"),
            _ => bail!("the code did not match"),
        }
        let info_bytes = postcard::to_allocvec(&(&info.name, &info.roles, &record))?;
        write_msg(
            &mut send,
            &Pair::DeviceInfo {
                name: info.name.clone(),
                roles: info.roles,
                record: record.clone(),
                mac: mac(&agreed.key, &[b"device info", &info_bytes]),
            },
        )
        .await?;
        if !tokio::task::block_in_place(|| confirm(&agreed.check)) {
            let _ = write_msg(&mut send, &Pair::Abort { reason: "check words did not match".into() }).await;
            let _ = send.finish();
            bail!("joining cancelled: the check words did not match");
        }
        write_msg(&mut send, &Pair::Accept { mac: mac(&agreed.key, &[b"new device accepts"]) }).await?;
        let (owner, roster, inviter_name, records, m) = match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH * 16).await? {
            Some(Pair::Adopt { owner, roster, inviter_name, records, mac }) => (owner, roster, inviter_name, records, mac),
            Some(Pair::Abort { reason }) => bail!("the first device stopped: {reason}"),
            None => bail!("the first device ended the join (it did not accept the check words)"),
            _ => bail!("unexpected message while joining"),
        };
        let adopt_bytes = postcard::to_allocvec(&(&owner, &roster, &inviter_name, &records))?;
        ensure!(m == mac(&agreed.key, &[b"adopt", &adopt_bytes]), "the roster failed its check");
        let r = roster.open_for(&owner)?;
        ensure!(owner == code.id || r.device(&code.id).is_some(), "the roster does not include the device that invited us");
        let mine = r.device(&me).context("the roster does not include this device")?;
        ensure!(mine.roles == info.roles, "the roster gives this device different roles");
        home.save_roster(&roster)?;
        home.merge_records(&records)?;
        let mut info2 = info.clone();
        info2.name = mine.name.clone();
        home.save_info(&info2)?;
        home.mark_mesh()?;
        write_msg(&mut send, &Pair::Done).await?;
        send.finish()?;
        let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
        Ok::<_, anyhow::Error>(Joined { owner, roster_version: r.version, inviter_name, name: mine.name.clone() })
    }
    .await;
    ep.close().await;
    result.map_err(|e| {
        if format!("{e:#}").contains("closed by peer") {
            e.context("the first device ended the join (wrong or used-up code, or it was cancelled there)")
        } else {
            e
        }
    })
}

/// A name that is not taken yet: "Laptop", then "Laptop 2", "Laptop 3".
fn unique_name(roster: &rd_core::roster::Roster, wanted: &str, id: &PublicKey) -> String {
    let taken = |n: &str| roster.device_by_name(n).is_some_and(|d| &d.id != id);
    if !taken(wanted) {
        return wanted.to_string();
    }
    (2..100).map(|i| format!("{wanted} {i}")).find(|n| !taken(n)).unwrap_or_else(|| format!("{wanted} {}", rd_core::now_ms()))
}

/// First device: a new device dialled the join protocol. Whatever happens, the invitation is used up
/// once a well-formed attempt arrives; a connection that sends nothing leaves it open.
pub async fn serve(ctx: &Ctx, conn: Connection) -> Result<()> {
    let Some((secret, expires)) = ctx.mesh.take_invite() else {
        conn.close(1u32.into(), b"no invitation is open");
        bail!("a join attempt arrived but no invitation is open");
    };
    let burnt = AtomicBool::new(false);
    let r = serve_inner(ctx, &conn, &secret, &burnt).await;
    if !burnt.load(Ordering::Relaxed) {
        ctx.mesh.restore_invite(secret, expires);
    }
    match &r {
        Ok(name) => ctx.mesh.event(NodeEvent::MemberJoined(name.clone())),
        Err(e) if burnt.load(Ordering::Relaxed) => {
            ctx.log(Event::PairingFailed { peer: conn.remote_id().to_string(), reason: e.to_string() });
            ctx.mesh.event(NodeEvent::JoinFailed(format!("{e:#}")));
        }
        Err(_) => {}
    }
    // Let the last message reach the other side before closing.
    let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
    r.map(|_| ())
}

async fn serve_inner(ctx: &Ctx, conn: &Connection, secret: &[u8; 6], burnt: &AtomicBool) -> Result<String> {
    ensure!(ctx.home.has_owner_key(), "this device does not hold the network key");
    let peer = conn.remote_id();
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await.context("nothing was sent")??;
    let theirs = match tokio::time::timeout(Duration::from_secs(10), read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH))
        .await
        .context("nothing was sent")??
    {
        Some(Pair::Spake { msg }) => msg,
        _ => bail!("the first message was not a join attempt"),
    };
    burnt.store(true, Ordering::Relaxed);
    let agreed = exchange(conn, &mut send, &mut recv, secret, &peer, &ctx.me, Some(theirs)).await?;
    match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await? {
        Some(Pair::Confirm { mac: m }) if m == mac(&agreed.key, &[b"joiner confirms"]) => {}
        _ => {
            let _ = write_msg(&mut send, &Pair::Abort { reason: "wrong code".into() }).await;
            let _ = send.finish();
            bail!("a device tried to join with the wrong code");
        }
    }
    write_msg(&mut send, &Pair::Confirm { mac: mac(&agreed.key, &[b"inviter confirms"]) }).await?;
    let (name, roles, record) = match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await? {
        Some(Pair::DeviceInfo { name, roles, record, mac: m }) => {
            let b = postcard::to_allocvec(&(&name, &roles, &record))?;
            ensure!(m == mac(&agreed.key, &[b"device info", &b]), "device info failed its check");
            (name, roles, record)
        }
        _ => bail!("unexpected message while joining"),
    };
    ensure!(record.open().map(|r| r.id == peer).unwrap_or(false), "the joining device's address record is not its own");
    ensure!(!name.trim().is_empty() && name.len() <= 64, "the device name must be 1 to 64 characters");
    let confirm = ctx.mesh.join_confirm();
    let ok = match confirm {
        Some(f) => {
            let (check, n) = (agreed.check.clone(), name.clone());
            tokio::task::block_in_place(|| f(&check, &n, roles))
        }
        None => false,
    };
    if !ok {
        let _ = write_msg(&mut send, &Pair::Abort { reason: "check words did not match".into() }).await;
        let _ = send.finish();
        bail!("joining cancelled: the check words did not match");
    }
    match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await? {
        Some(Pair::Accept { mac: m }) if m == mac(&agreed.key, &[b"new device accepts"]) => {}
        Some(Pair::Accept { .. }) => bail!("the new device's answer failed its check"),
        Some(Pair::Abort { reason }) => bail!("the new device refused: {reason}"),
        None => bail!("the new device ended the join (it did not accept the check words)"),
        _ => bail!("unexpected message while joining"),
    }
    let owner_key = ctx.home.owner_key()?;
    let roster = ctx.home.roster()?.context("no roster on this device")?;
    let given_name = unique_name(&roster, name.trim(), &peer);
    let mut next = roster.clone();
    next.upsert(RosterDevice { id: peer, name: given_name.clone(), roles, perms: Perms::all() })?;
    let signed: SignedRoster = next.sign_next(&owner_key)?;
    // Our own record is fresh (the sync loop keeps it so); pass on everything we know.
    let mut records: Vec<SignedRecord> = ctx.home.signed_records();
    records.push(record.clone());
    let adopt_bytes = postcard::to_allocvec(&(&owner_key.public(), &signed, &ctx.home.info()?.name, &records))?;
    write_msg(
        &mut send,
        &Pair::Adopt {
            owner: owner_key.public(),
            roster: signed.clone(),
            inviter_name: ctx.home.info()?.name,
            records: records.clone(),
            mac: mac(&agreed.key, &[b"adopt", &adopt_bytes]),
        },
    )
    .await?;
    match read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await? {
        Some(Pair::Done) => {}
        Some(Pair::Abort { reason }) => bail!("the new device refused: {reason}"),
        _ => bail!("the new device did not confirm"),
    }
    let r = ctx.home.save_roster(&signed)?;
    ctx.home.merge_records(&[record])?;
    ctx.log(Event::MemberAdded { name: given_name.clone(), id: peer.to_string(), roster_version: r.version });
    ctx.mesh.event(NodeEvent::RosterChanged);
    ctx.mesh.poke();
    Ok(given_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rd_core::roster::Roles;

    #[test]
    fn a_join_code_round_trips_and_stays_short() {
        let k = rd_core::SecretKey::generate();
        let c = JoinCode {
            id: k.public(),
            addrs: vec!["100.64.0.7:47110".parse().unwrap(), "10.0.0.5:47110".parse().unwrap()],
            relay: Some("https://relay.example.com".into()),
            secret: [1, 2, 3, 4, 5, 6],
        };
        let s = c.encode();
        assert!(s.starts_with(JOIN_PREFIX));
        assert!(s.len() < 260, "one line to paste: {} chars", s.len());
        assert_eq!(JoinCode::decode(&s).unwrap(), c);
        assert_eq!(JoinCode::decode(&format!("  {}\n", s.replace("-1:", "-1:  "))).unwrap(), c, "spaces and line breaks do not matter");
        assert!(JoinCode::decode("hello").is_err());
        assert!(JoinCode::decode(&format!("{JOIN_PREFIX}zzzz")).is_err());
    }

    #[test]
    fn names_are_made_unique() {
        let owner = rd_core::SecretKey::generate();
        let mut r = rd_core::roster::Roster::new(owner.public());
        let a = rd_core::SecretKey::generate().public();
        let b = rd_core::SecretKey::generate().public();
        r.upsert(RosterDevice { id: a, name: "Laptop".into(), roles: Roles { host: true, controller: true }, perms: Perms::all() }).unwrap();
        assert_eq!(unique_name(&r, "Laptop", &a), "Laptop");
        assert_eq!(unique_name(&r, "Laptop", &b), "Laptop 2");
        assert_eq!(unique_name(&r, "Desk", &b), "Desk");
    }
}
