//! The network: members keep each other up to date and know who is online.
//!
//! Every member dials every other member now and then (and whenever something changes), on its own
//! protocol. Each side sends the signed roster it has and the signed address records it knows; each
//! side keeps what is newer and valid. So a new member, a removed member or a new address reaches
//! everyone through whichever members can reach each other, with no server in the middle. The relay,
//! if there is one, only carries bytes.
//!
//! What this does not do: it never trusts an address. An address only says where to knock; who
//! answers is checked by the device key in the encrypted connection, and whether they may come in by
//! the roster the network key signed.

use crate::endpoint::{self, NetOptions};
use crate::join::JoinCode;
use anyhow::{Context, Result, bail};
use iroh::Endpoint;
use iroh::endpoint::Connection;
use rd_core::audit::{AuditLog, Event};
use rd_core::mesh::Via;
use rd_core::names::ALPN_MESH;
use rd_core::proto::Mesh as MeshMsg;
use rd_core::roster::{self, Roles, RosterDevice, Update};
use rd_core::store::Home;
use rd_core::wire::{read_msg, write_msg};
use rd_core::PublicKey;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How long a join code stays valid.
pub const INVITE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// How often members check on each other.
pub const SYNC_EVERY: Duration = Duration::from_secs(12);
const MAX_SYNC_MSG: usize = 1024 * 1024;

/// Asked on the network key's device when someone joins: do the four words match, add them?
pub type JoinConfirm = Arc<dyn Fn(&str, &str, Roles) -> bool + Send + Sync>;

/// What happened that the screen may want to show.
#[derive(Debug, Clone)]
pub enum NodeEvent {
    /// A newer roster arrived (someone joined, was removed, the relay changed).
    RosterChanged,
    /// On the network key's device: this device joined.
    MemberJoined(String),
    JoinFailed(String),
}

/// What this device knows about another member right now.
#[derive(Debug, Clone)]
pub struct Presence {
    pub online: bool,
    pub last_seen_ms: u64,
    pub via: Via,
    /// Why not, when it is not online ("no answer", "refused: not a member", ...).
    pub note: String,
    /// The member answered the network's protocol but said we are not a member.
    pub refused: bool,
}

struct ActiveInvite {
    secret: [u8; 6],
    expires: Instant,
}

/// Shared state of the running network node.
pub struct Mesh {
    presence: Mutex<HashMap<PublicKey, Presence>>,
    invite: Mutex<Option<ActiveInvite>>,
    confirm: Mutex<Option<JoinConfirm>>,
    events: Mutex<Option<Sender<NodeEvent>>>,
    pub wake: Notify,
}

impl Mesh {
    pub fn new() -> Arc<Mesh> {
        Arc::new(Mesh {
            presence: Mutex::new(HashMap::new()),
            invite: Mutex::new(None),
            confirm: Mutex::new(None),
            events: Mutex::new(None),
            wake: Notify::new(),
        })
    }

    pub fn set_events(&self, tx: Sender<NodeEvent>) {
        *self.events.lock().unwrap() = Some(tx);
    }

    pub fn set_join_confirm(&self, f: JoinConfirm) {
        *self.confirm.lock().unwrap() = Some(f);
    }

    pub(crate) fn join_confirm(&self) -> Option<JoinConfirm> {
        self.confirm.lock().unwrap().clone()
    }

    pub(crate) fn event(&self, e: NodeEvent) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send(e);
        }
    }

    pub fn presence(&self, id: &PublicKey) -> Option<Presence> {
        self.presence.lock().unwrap().get(id).cloned()
    }

    pub fn snapshot(&self) -> HashMap<PublicKey, Presence> {
        self.presence.lock().unwrap().clone()
    }

    fn mark(&self, id: PublicKey, online: bool, via: Via, note: &str, refused: bool) {
        let mut p = self.presence.lock().unwrap();
        let old = p.get(&id).map(|o| o.last_seen_ms).unwrap_or(0);
        p.insert(
            id,
            Presence { online, last_seen_ms: if online { rd_core::now_ms() } else { old }, via, note: note.into(), refused },
        );
    }

    /// Ask the sync loop to run now.
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    /// Open an invitation: one code, one use, ten minutes. Needs the network key on this device.
    pub fn open_invite(&self, home: &Home, id: PublicKey, addrs: &[String], relay: Option<String>) -> Result<JoinCode> {
        anyhow::ensure!(home.has_owner_key(), "only the device that holds the network key can invite new devices");
        let secret = rd_core::random_bytes::<6>();
        *self.invite.lock().unwrap() = Some(ActiveInvite { secret, expires: Instant::now() + INVITE_LIFETIME });
        Ok(JoinCode { id, addrs: crate::join::code_addrs(addrs), relay, secret })
    }

    pub fn close_invite(&self) {
        *self.invite.lock().unwrap() = None;
    }

    /// Time left on the open invitation, if there is one.
    pub fn invite_left(&self) -> Option<Duration> {
        let g = self.invite.lock().unwrap();
        g.as_ref().and_then(|i| i.expires.checked_duration_since(Instant::now()))
    }

    pub(crate) fn take_invite(&self) -> Option<([u8; 6], Instant)> {
        let mut g = self.invite.lock().unwrap();
        match g.take() {
            Some(i) if i.expires > Instant::now() => Some((i.secret, i.expires)),
            _ => None,
        }
    }

    pub(crate) fn restore_invite(&self, secret: [u8; 6], expires: Instant) {
        let mut g = self.invite.lock().unwrap();
        if g.is_none() && expires > Instant::now() {
            *g = Some(ActiveInvite { secret, expires });
        }
    }
}

/// What the handlers need: the device folder, its single audit log (one writer keeps the chain
/// intact), who we are.
pub struct Ctx {
    pub home: Home,
    pub audit: Mutex<AuditLog>,
    pub me: PublicKey,
    pub mesh: Arc<Mesh>,
    pub net: NetOptions,
}

impl Ctx {
    pub fn log(&self, e: Event) {
        if let Err(err) = self.audit.lock().unwrap().append(e) {
            tracing::error!("audit log write failed: {err}");
        }
    }
}

/// Adopt a roster someone showed us if it is newer and signed by our network key.
pub(crate) fn take_roster(ctx: &Ctx, offered: &Option<rd_core::roster::SignedRoster>, from: &PublicKey) -> Option<roster::Roster> {
    let off = offered.as_ref()?;
    let current = ctx.home.roster().ok().flatten()?;
    match roster::consider(&current, off) {
        Ok(Update::Newer(r)) => {
            if ctx.home.save_roster(off).is_ok() {
                ctx.log(Event::RosterUpdated { version: r.version, from: from.to_string() });
                ctx.mesh.event(NodeEvent::RosterChanged);
                return Some(r);
            }
            None
        }
        _ => None,
    }
}

/// A member dialled us: swap rosters and records, if they are a member.
pub async fn handle_mesh(ctx: &Ctx, conn: Connection) -> Result<()> {
    let peer = conn.remote_id();
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await.context("no message")??;
    let Some(MeshMsg::Sync { roster: offered, records }) =
        tokio::time::timeout(Duration::from_secs(10), read_msg::<_, MeshMsg>(&mut recv, MAX_SYNC_MSG)).await.context("no message")??
    else {
        bail!("closed before the first message");
    };
    let mut current = ctx.home.roster()?.context("this device has no roster")?;
    if let Some(r) = take_roster(ctx, &offered, &peer) {
        current = r;
    }
    if current.device(&peer).is_none() {
        // A stranger, or a device that was removed: it gets nothing, not even the member list.
        conn.close(1u32.into(), b"not a member");
        bail!("{} is not a member", peer.fmt_short());
    }
    ctx.home.merge_records(&records)?;
    write_msg(&mut send, &MeshMsg::Sync { roster: ctx.home.signed_roster()?, records: ctx.home.signed_records() }).await?;
    send.finish()?;
    ctx.mesh.mark(peer, true, endpoint::via_of(&conn), "", false);
    let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
    Ok(())
}

async fn sync_one(ctx: &Ctx, ep: &Endpoint, peer: &RosterDevice, relay: Option<&str>) {
    let addrs = endpoint::member_addrs(&ctx.home, &peer.id);
    let result: Result<Via> = async {
        let dial = endpoint::dial_addr(peer.id, &addrs, relay)?;
        let conn = tokio::time::timeout(Duration::from_secs(8), ep.connect(dial, ALPN_MESH))
            .await
            .context("no answer")?
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(conn.remote_id() == peer.id, "a different device answered");
        let (mut send, mut recv) = conn.open_bi().await?;
        write_msg(&mut send, &MeshMsg::Sync { roster: ctx.home.signed_roster()?, records: ctx.home.signed_records() }).await?;
        send.finish()?;
        let reply = tokio::time::timeout(Duration::from_secs(8), read_msg::<_, MeshMsg>(&mut recv, MAX_SYNC_MSG))
            .await
            .context("no reply")??;
        let Some(MeshMsg::Sync { roster: theirs, records }) = reply else {
            let why = conn.close_reason().map(|r| r.to_string()).unwrap_or_default();
            bail!("{}", if why.is_empty() { "closed without a reply".into() } else { why });
        };
        take_roster(ctx, &theirs, &peer.id);
        ctx.home.merge_records(&records)?;
        let via = endpoint::via_of(&conn);
        conn.close(0u32.into(), b"ok");
        Ok(via)
    }
    .await;
    match result {
        Ok(via) => ctx.mesh.mark(peer.id, true, via, "", false),
        Err(e) => {
            let text = format!("{e:#}");
            let refused = text.contains("not a member");
            let note = if refused { "refused: not a member".to_string() } else if text.contains("no address") { "no address known".into() } else { "no answer".to_string() };
            tracing::debug!("sync with {} failed: {text}", peer.name);
            ctx.mesh.mark(peer.id, false, Via::Unknown, &note, refused);
        }
    }
}

/// The sync loop: runs until the endpoint closes.
pub async fn run(ctx: Arc<Ctx>, ep: Endpoint, relay: Option<String>) {
    loop {
        if let Ok(Some(roster)) = ctx.home.roster() {
            let addrs = endpoint::local_addrs(&ep, &ctx.net).await;
            if let Err(e) = ctx.home.save_own_record(addrs) {
                tracing::warn!("could not update this device's address record: {e:#}");
            }
            let mut set = tokio::task::JoinSet::new();
            let mut ids = Vec::new();
            for d in roster.devices.iter().filter(|d| d.id != ctx.me) {
                ids.push(d.id);
                let ctx = ctx.clone();
                let ep = ep.clone();
                let d = d.clone();
                let relay = relay.clone();
                set.spawn(async move { sync_one(&ctx, &ep, &d, relay.as_deref()).await });
            }
            while set.join_next().await.is_some() {}
            ctx.mesh.presence.lock().unwrap().retain(|k, _| ids.contains(k));
        }
        tokio::select! {
            _ = tokio::time::sleep(SYNC_EVERY) => {}
            _ = ctx.mesh.wake.notified() => {}
        }
        if ep.is_closed() {
            return;
        }
    }
}

/// On the network key's device: take a member out. Signs the next roster, saves it, tells everyone it
/// can reach right away. Members that are off learn it the next time they meet one that knows.
pub fn remove_member(home: &Home, id: &PublicKey) -> Result<(String, u64)> {
    anyhow::ensure!(home.has_owner_key(), "only the device that holds the network key can remove a device");
    let key = home.owner_key()?;
    let mut r = home.roster()?.context("no roster")?;
    anyhow::ensure!(id != &home.device_key()?.public(), "this device holds the network key and cannot remove itself");
    let name = r.device(id).context("that device is not in the network")?.name.clone();
    r.remove(id);
    let s = home.save_roster(&r.sign_next(&key)?)?;
    Ok((name, s.version))
}

/// On the network key's device: set the relay every member uses, or none.
pub fn set_relay(home: &Home, url: Option<String>) -> Result<u64> {
    anyhow::ensure!(home.has_owner_key(), "only the device that holds the network key can set the relay");
    if let Some(u) = &url {
        endpoint::parse_relay(u)?;
    }
    let key = home.owner_key()?;
    let mut r = home.roster()?.context("no roster")?;
    r.relay = url;
    Ok(home.save_roster(&r.sign_next(&key)?)?.version)
}

/// On the network key's device: change what a member may do when it controls a host.
pub fn set_member_perms(home: &Home, id: &PublicKey, perms: rd_core::Perms) -> Result<u64> {
    anyhow::ensure!(home.has_owner_key(), "only the device that holds the network key can change what a device may do");
    let key = home.owner_key()?;
    let mut r = home.roster()?.context("no roster")?;
    let mut d = r.device(id).context("that device is not in the network")?.clone();
    d.perms = perms;
    r.upsert(d)?;
    Ok(home.save_roster(&r.sign_next(&key)?)?.version)
}
