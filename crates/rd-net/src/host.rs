//! Host side: accept sessions from roster controllers and carry them out,
//! within the granted permissions only.

use crate::endpoint::{self, NetOptions};
use crate::mesh::{self, Ctx, Mesh};
use anyhow::{Context, Result, bail};
use iroh::endpoint::{Connection, IncomingAddr, RecvStream, SendStream};
use rd_core::audit::{AuditLog, Event};
use rd_core::files::{self, Incoming};
use rd_core::frame::Encoder;
use rd_core::gate::{self, Gate};
use rd_core::names::{ALPN_JOIN, ALPN_MESH, ALPN_SESSION};
use rd_core::proto::{C2H, H2C, Monitor};
use rd_core::roster::{self, Update};
use rd_core::store::Home;
use rd_core::wire::{MAX_CONTROL, MAX_PRE_AUTH, read_msg, write_msg};
use rd_core::{Perms, PublicKey};
use rd_platform::Platform;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// Makes a fresh platform for each session.
pub type PlatformFactory = Arc<dyn Fn() -> Result<Platform> + Send + Sync>;

/// Asked when the host is in attended mode: may this controller connect?
pub type Approver = Arc<dyn Fn(&str, Perms) -> bool + Send + Sync>;

pub struct HostOptions {
    pub net: NetOptions,
    /// How to open the screen and input. `None` means this device is a network member that cannot be
    /// controlled (a relay, or a computer without a screen backend): it still keeps the network up to
    /// date and takes joins.
    pub platform: Option<PlatformFactory>,
    pub approver: Option<Approver>,
    /// Shared state of the network (who is online, the open invitation). The window app keeps a handle.
    pub mesh: Arc<Mesh>,
}

impl HostOptions {
    pub fn new(net: NetOptions, platform: PlatformFactory, approver: Option<Approver>) -> HostOptions {
        HostOptions { net, platform: Some(platform), approver, mesh: Mesh::new() }
    }
}

pub struct Running {
    pub endpoint: iroh::Endpoint,
    pub addrs: Vec<String>,
    pub task: tokio::task::JoinHandle<()>,
    pub mesh: Arc<Mesh>,
    /// The relay this endpoint was started with (the roster's, unless one was given).
    pub relay: Option<String>,
    sync: tokio::task::JoinHandle<()>,
}

impl Running {
    /// Stop listening and stop keeping the network up to date.
    pub async fn stop(self) {
        self.task.abort();
        self.sync.abort();
        self.endpoint.close().await;
    }
}

struct Shared {
    ctx: Arc<Ctx>,
    me: PublicKey,
    opts: HostOptions,
}

impl Shared {
    fn log(&self, e: Event) {
        self.ctx.log(e);
    }
    fn home(&self) -> &Home {
        &self.ctx.home
    }
}

/// Start listening. Returns once the endpoint is up.
///
/// One endpoint serves everything: remote sessions (when this device can be controlled), joins (when
/// an invitation is open) and the members keeping each other up to date.
pub async fn start(home: Home, mut opts: HostOptions) -> Result<Running> {
    let key = home.device_key()?;
    let me = key.public();
    let info = home.info()?;
    if opts.platform.is_some() && !info.roles.host {
        bail!("this device is not set up as a host (roles: {})", info.roles.describe());
    }
    let policy = home.policy()?;
    if opts.net.bind.is_empty() && !opts.net.relay_only {
        if policy.tailnet_only {
            let ip = endpoint::tailscale_ipv4().context("tailnet-only is set but no Tailscale address was found")?;
            opts.net.bind.push((ip, policy.port).into());
        } else {
            opts.net.bind.push((std::net::Ipv4Addr::UNSPECIFIED, policy.port).into());
            opts.net.bind.push((std::net::Ipv6Addr::UNSPECIFIED, policy.port).into());
        }
    }
    if opts.net.relay.is_none()
        && let Some(r) = home.roster()?.and_then(|r| r.relay)
    {
        opts.net.relay = Some(r);
    }
    let audit = AuditLog::open(&home.audit_path(), key.clone())?;
    let mut alpns = vec![ALPN_MESH.to_vec(), ALPN_JOIN.to_vec()];
    if opts.platform.is_some() {
        alpns.push(ALPN_SESSION.to_vec());
    }
    let ep = endpoint::bind(key, alpns, &opts.net).await?;
    let addrs = endpoint::direct_addrs(&ep).await;
    let relay = opts.net.relay.clone();
    let ctx = Arc::new(Ctx { home, audit: Mutex::new(audit), me, mesh: opts.mesh.clone(), net: opts.net.clone() });
    let mesh_handle = opts.mesh.clone();
    let shared = Arc::new(Shared { ctx: ctx.clone(), me, opts });
    shared.log(Event::HostStarted { name: info.name, listen: addrs.clone() });
    let sync = tokio::spawn(mesh::run(ctx.clone(), ep.clone(), relay.clone()));
    let ep2 = ep.clone();
    let task = tokio::spawn(async move {
        while let Some(incoming) = ep2.accept().await {
            let shared = shared.clone();
            tokio::spawn(async move {
                let addr = match incoming.remote_addr() {
                    IncomingAddr::Ip(a) => a.to_string(),
                    IncomingAddr::Relay { url, .. } => format!("relay {url}"),
                    other => format!("{other:?}"),
                };
                let conn = match incoming.await {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::debug!("handshake failed from {addr}: {e}");
                        return;
                    }
                };
                let alpn = conn.alpn().to_vec();
                let r = if alpn == ALPN_MESH {
                    mesh::handle_mesh(&shared.ctx, conn).await
                } else if alpn == ALPN_JOIN {
                    crate::join::serve(&shared.ctx, conn).await
                } else {
                    session(&shared, conn, &addr).await
                };
                if let Err(e) = r {
                    tracing::info!("connection from {addr} ended: {e:#}");
                }
            });
        }
    });
    Ok(Running { endpoint: ep, addrs, task, mesh: mesh_handle, relay, sync })
}

struct VideoState {
    monitor: AtomicU32,
    keyframe: AtomicBool,
    stop: AtomicBool,
}

async fn session(sh: &Arc<Shared>, conn: Connection, addr: &str) -> Result<()> {
    let peer = conn.remote_id();
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi())
        .await
        .context("no hello in time")??;
    let hello = read_msg::<_, C2H>(&mut recv, MAX_PRE_AUTH).await?.context("closed before hello")?;
    let C2H::Hello { client_name, request, roster: offered } = hello else {
        sh.log(Event::SessionRejected { peer: peer.to_string(), addr: addr.into(), reason: "first message was not hello".into() });
        bail!("first message was not hello");
    };

    let reject = |reason: String| {
        sh.log(Event::SessionRejected { peer: peer.to_string(), addr: addr.into(), reason: reason.clone() });
        reason
    };

    // Roster first: a controller may bring a newer one (for example one that
    // removes a lost device). It must be signed by our pinned owner.
    let Some(mut current) = sh.home().roster()? else {
        let r = reject("this host has no roster yet".into());
        refuse(&mut send, &conn, r.clone()).await;
        bail!(r);
    };
    let mut offered_version = 0;
    if let Some(off) = &offered {
        match roster::consider(&current, off) {
            Ok(Update::Newer(r)) => {
                sh.home().save_roster(off)?;
                sh.log(Event::RosterUpdated { version: r.version, from: peer.to_string() });
                offered_version = r.version;
                current = r;
            }
            Ok(Update::NotNewer) => {
                offered_version = off.open().map(|r| r.version).unwrap_or(0);
            }
            Err(e) => {
                let r = reject(format!("roster refused: {e}"));
                refuse(&mut send, &conn, r.clone()).await;
                bail!(r);
            }
        }
    }
    let Some(dev) = current.device(&peer).filter(|d| d.roles.controller).cloned() else {
        let r = reject("device is not a controller in this host's roster".into());
        refuse(&mut send, &conn, "not allowed").await;
        bail!(r);
    };
    let policy = sh.home().policy()?;
    let granted = gate::grant(request, dev.perms, policy.max_perms);
    if !policy.unattended {
        let ok = match &sh.opts.approver {
            Some(a) => {
                let a = a.clone();
                let name = dev.name.clone();
                tokio::task::spawn_blocking(move || a(&name, granted)).await.unwrap_or(false)
            }
            None => false,
        };
        if !ok {
            let r = reject(format!("{} was not approved at the host", dev.name));
            refuse(&mut send, &conn, "not approved at the host").await;
            bail!(r);
        }
    }

    // If the screen or input cannot be opened (on a Mac: no Screen Recording yet), say so to the controller
    // in the host's own words, instead of dropping the connection with no reason.
    let opened = match sh.opts.platform.as_ref() {
        None => Err(anyhow::anyhow!("this device cannot be controlled")),
        Some(open) => open().and_then(|mut p| {
            let m = p.screen.monitors()?;
            Ok((p, m))
        }),
    };
    let (mut platform, monitors) = match opened {
        Ok(x) => x,
        Err(e) => {
            let text = format!("{e:#}");
            let r = reject(format!("could not open the screen and input: {text}"));
            refuse(&mut send, &conn, text).await;
            bail!(r);
        }
    };
    let session_id = u64::from_le_bytes(rd_core::random_bytes::<8>());
    let roster_back = if current.version > offered_version { sh.home().signed_roster()? } else { None };
    let host_name = sh.home().info()?.name;
    write_msg(
        &mut send,
        &H2C::Welcome { session_id, host_name, granted, monitors: monitors.clone(), roster: roster_back },
    )
    .await?;
    sh.log(Event::session_started(session_id, &peer, &dev.name, addr, request, granted));
    platform.indicator.show(&format!("{} session: {} ({})", rd_core::names::APP_NAME, dev.name, granted.describe()));
    tracing::info!("session {session_id:x} from {} ({client_name}) granted {}", dev.name, granted.describe());

    let video = Arc::new(VideoState {
        monitor: AtomicU32::new(monitors.iter().position(|m| m.primary).unwrap_or(0) as u32),
        keyframe: AtomicBool::new(true),
        stop: AtomicBool::new(false),
    });
    let gate = Gate::new(granted);
    // A member removed from the network loses a session that is already open, not only new ones.
    let watcher = {
        let sh = sh.clone();
        let conn = conn.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let still = sh.home().roster().ok().flatten().is_some_and(|r| r.device(&peer).is_some_and(|d| d.roles.controller));
                if !still {
                    sh.log(Event::SessionRejected { peer: peer.to_string(), addr: "open session".into(), reason: "removed from the network".into() });
                    conn.close(2u32.into(), b"removed from the network");
                    return;
                }
            }
        })
    };
    let screen = std::mem::replace(&mut platform.screen, Box::new(NoScreen));
    let video_task = if granted.contains(Perms::VIEW) {
        let uni = conn.open_uni().await?;
        Some(tokio::spawn(video_loop(uni, screen, monitors.clone(), video.clone(), policy.max_fps.clamp(1, 60))))
    } else {
        None
    };

    let reason = control_loop(sh, session_id, &gate, &mut platform, &monitors, &video, &mut send, &mut recv, &policy)
        .await
        .unwrap_or_else(|e| format!("error: {e:#}"));
    video.stop.store(true, Ordering::Relaxed);
    watcher.abort();
    if let Some(t) = video_task {
        t.abort();
    }
    platform.indicator.hide();
    sh.log(Event::SessionEnded { session: session_id, reason: reason.clone() });
    // Let the last message arrive before closing.
    let _ = send.finish();
    let _ = tokio::time::timeout(Duration::from_secs(1), conn.closed()).await;
    conn.close(0u32.into(), reason.as_bytes());
    let _ = sh.me;
    Ok(())
}

/// Tell the controller why, and give the message time to arrive before closing.
async fn refuse(send: &mut SendStream, conn: &Connection, reason: impl Into<String>) {
    let _ = write_msg(send, &H2C::Denied { reason: reason.into() }).await;
    let _ = send.finish();
    let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
}

struct NoScreen;
impl rd_platform::Screen for NoScreen {
    fn monitors(&mut self) -> Result<Vec<Monitor>> {
        Ok(vec![])
    }
    fn capture(&mut self, _m: &Monitor) -> Result<rd_platform::Image> {
        bail!("no screen")
    }
}

async fn video_loop(
    mut uni: SendStream,
    mut screen: Box<dyn rd_platform::Screen>,
    monitors: Vec<Monitor>,
    st: Arc<VideoState>,
    fps: u32,
) -> Result<()> {
    let (tx, mut rx) = mpsc::channel::<rd_core::frame::Frame>(2);
    let st2 = st.clone();
    let producer = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut enc = Encoder::default();
        let period = Duration::from_millis(1000 / fps as u64);
        while !st2.stop.load(Ordering::Relaxed) {
            let started = std::time::Instant::now();
            let idx = st2.monitor.load(Ordering::Relaxed) as usize;
            let m = monitors.get(idx).or(monitors.first()).context("no monitor")?;
            let img = screen.capture(m)?;
            let force = st2.keyframe.swap(false, Ordering::Relaxed);
            if let Some(f) = enc.encode(&img.bgra, img.width, img.height, force)?
                && tx.blocking_send(f).is_err()
            {
                break;
            }
            if let Some(rest) = period.checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        Ok(())
    });
    while let Some(f) = rx.recv().await {
        if write_msg(&mut uni, &f).await.is_err() {
            break;
        }
    }
    st.stop.store(true, Ordering::Relaxed);
    let _ = producer.await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn control_loop(
    sh: &Arc<Shared>,
    session: u64,
    gate: &Gate,
    platform: &mut Platform,
    monitors: &[Monitor],
    video: &Arc<VideoState>,
    send: &mut SendStream,
    recv: &mut RecvStream,
    policy: &rd_core::store::Policy,
) -> Result<String> {
    let mut incoming: Option<Incoming> = None;
    loop {
        let Some(msg) = read_msg::<_, C2H>(recv, MAX_CONTROL).await? else {
            return Ok("controller closed the session".into());
        };
        if let Err(v) = gate.check(&msg) {
            sh.log(Event::PermissionDenied { session, kind: v.kind.into(), reason: v.reason.clone() });
            let reason = format!("{} refused: {}", v.kind, v.reason);
            let _ = write_msg(send, &H2C::Closing { reason: reason.clone() }).await;
            return Ok(reason);
        }
        let monitor = || monitors.get(video.monitor.load(Ordering::Relaxed) as usize).or(monitors.first());
        let fail = |what: &str, e: anyhow::Error| H2C::Failed { what: what.into(), reason: format!("{e:#}") };
        let reply: Option<H2C> = match msg {
            C2H::Hello { .. } => unreachable!("gate refuses a second hello"),
            C2H::Bye => return Ok("controller said bye".into()),
            C2H::PointerMove { x, y } => {
                if let Some(m) = monitor() {
                    let x = x.clamp(0, m.width as i32 - 1) + m.x;
                    let y = y.clamp(0, m.height as i32 - 1) + m.y;
                    platform.input.pointer_move(x, y).err().map(|e| fail("pointer", e))
                } else {
                    None
                }
            }
            C2H::PointerButton { button, down } => platform.input.button(button, down).err().map(|e| fail("button", e)),
            C2H::Scroll { dx, dy } => platform.input.scroll(dx, dy).err().map(|e| fail("scroll", e)),
            C2H::Key { keysym, down } => platform.input.key(keysym, down).err().map(|e| fail("key", e)),
            C2H::TypeText { text } => {
                if text.chars().count() > 10_000 {
                    Some(fail("type", anyhow::anyhow!("more than 10000 characters")))
                } else {
                    platform.input.type_text(&text).err().map(|e| fail("type", e))
                }
            }
            C2H::ClipboardSet { text } => {
                if text.len() > 1024 * 1024 {
                    Some(fail("clipboard", anyhow::anyhow!("text over 1 MB")))
                } else {
                    match platform.clipboard.set_text(&text) {
                        Ok(()) => {
                            sh.log(Event::ClipboardSet { session, chars: text.chars().count() });
                            None
                        }
                        Err(e) => Some(fail("clipboard", e)),
                    }
                }
            }
            C2H::ClipboardGet => match platform.clipboard.get_text() {
                Ok(text) => {
                    sh.log(Event::ClipboardRead { session });
                    Some(H2C::ClipboardText { text })
                }
                Err(e) => Some(fail("clipboard", e)),
            },
            C2H::SelectMonitor { index } => {
                if (index as usize) < monitors.len() {
                    video.monitor.store(index, Ordering::Relaxed);
                    video.keyframe.store(true, Ordering::Relaxed);
                    None
                } else {
                    Some(fail("monitor", anyhow::anyhow!("no monitor {index}")))
                }
            }
            C2H::RequestKeyframe => {
                video.keyframe.store(true, Ordering::Relaxed);
                None
            }
            C2H::FileOffer { name, size } => {
                if let Some(mut old) = incoming.take() {
                    old.abort();
                }
                match Incoming::start(&policy.inbox, &name, size) {
                    Ok(i) => {
                        incoming = Some(i);
                        None
                    }
                    Err(e) => Some(fail("file", e)),
                }
            }
            C2H::FileChunk { data } => match incoming.as_mut() {
                Some(i) => match i.write(&data) {
                    Ok(()) => None,
                    Err(e) => {
                        incoming = None;
                        Some(fail("file", e))
                    }
                },
                None => Some(fail("file", anyhow::anyhow!("no file was offered"))),
            },
            C2H::FileEnd { sha256 } => match incoming.take() {
                Some(i) => match i.finish(sha256) {
                    Ok((path, size, sha)) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        sh.log(Event::FileReceived { session, name: name.clone(), size, sha256: hex::encode(sha) });
                        Some(H2C::FileStored { name, size })
                    }
                    Err(e) => Some(fail("file", e)),
                },
                None => Some(fail("file", anyhow::anyhow!("no file was offered"))),
            },
            C2H::FileList => match files::list_outbox(&policy.outbox) {
                Ok(files) => Some(H2C::FileListing { files }),
                Err(e) => Some(fail("file", e)),
            },
            C2H::FileGet { name } => match send_file(send, &policy.outbox, &name).await {
                Ok((size, sha)) => {
                    sh.log(Event::FileSent { session, name, size, sha256: hex::encode(sha) });
                    None
                }
                Err(e) => Some(fail("file", e)),
            },
        };
        if let Some(r) = reply {
            write_msg(send, &r).await?;
        }
    }
}

async fn send_file(send: &mut SendStream, outbox: &std::path::Path, name: &str) -> Result<(u64, [u8; 32])> {
    let (mut f, size) = files::open_outbox(outbox, name)?;
    write_msg(send, &H2C::FileStart { name: name.into(), size }).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; files::CHUNK];
    let mut sent = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sent += n as u64;
        h.update(&buf[..n]);
        write_msg(send, &H2C::FileChunk { data: buf[..n].to_vec() }).await?;
    }
    let sha: [u8; 32] = h.finalize().into();
    write_msg(send, &H2C::FileEnd { sha256: sha }).await?;
    Ok((sent, sha))
}
