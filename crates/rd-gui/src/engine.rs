//! The work behind the screens: this device's folder, the network node (it keeps the member list
//! and addresses up to date, takes joins and, on Mac and Windows, accepts sessions), the join and
//! invite flows, and the live session. Everything that waits on the network runs on a small tokio
//! runtime; the screens only read what it reports.

use crate::plain::{self, Plain, Where};
use anyhow::{Context, Result};
use rd_core::Perms;
use rd_core::PublicKey;
use rd_core::proto::{C2H, H2C};
use rd_core::roster::Roles;
use rd_core::store::{DeviceInfo, Home};
use rd_net::ctrl::{self, ConnectOptions};
use rd_net::host::{self, HostOptions};
use rd_net::join::{self, JoinCode};
use rd_net::mesh::{self, Mesh, NodeEvent, Presence};
use rd_net::{NetOptions, endpoint};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc as amp, watch};

/// Where the window app keeps its device key and the network's roster: its own folder, so it never
/// touches the one the command line app made. `OTHERHAND_HOME` overrides.
pub fn app_home() -> Result<Home> {
    if let Some(d) = std::env::var_os(rd_core::names::HOME_ENV) {
        return Ok(Home { dir: PathBuf::from(d) });
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    app_home_in(&base.context("cannot find a config folder; set OTHERHAND_HOME")?)
}

/// The app's folder inside a config folder. Up to 0.2.0-dev the app was called farhand and kept
/// its device and network in `farhand-app`: when `otherhand-app` does not exist yet, that folder is
/// copied (the old one stays), so the same device and network carry on without joining again.
pub fn app_home_in(base: &Path) -> Result<Home> {
    let dir = base.join("otherhand-app");
    let legacy = base.join(format!("{}-app", rd_core::names::LEGACY_NAME));
    set_aside_folder_without_network(&dir, &legacy);
    match rd_core::store::adopt_legacy_dir(&dir, &legacy) {
        Ok(rd_core::store::Adopted::Copied) => {
            tracing::info!("carried {} over to {}", legacy.display(), dir.display());
            // An old farhand running in the background would hold the port: ask it to end, and do
            // not let it start again with Windows.
            let _ = crate::instance::request_stop(&legacy);
            crate::sysos::forget_old_startup_entry();
        }
        Ok(rd_core::store::Adopted::NothingToDo) => {}
        Err(e) => tracing::warn!("could not carry {} over: {e:#}", legacy.display()),
    }
    Ok(Home { dir })
}

/// The new folder exists but holds no network (a first run left half way, or a folder something
/// made by opening the app once), while the old farhand folder holds one: the network must not
/// stay out of reach because of that. The new folder is moved aside (renamed, never deleted, so
/// the half-made device is kept too) and the old network is carried over in its place. A new
/// folder that holds a network of its own, or one another otherhand is running in, is left alone.
fn set_aside_folder_without_network(dir: &Path, legacy: &Path) {
    let mine = Home { dir: dir.to_path_buf() };
    let old = Home { dir: legacy.to_path_buf() };
    let old_has_network = old.is_initialised() && old.is_mesh() && old.path("roster.bin").is_file();
    if !dir.is_dir() || mine.path("roster.bin").exists() || !old_has_network {
        return;
    }
    if !crate::instance::wait_free(dir, Duration::ZERO) {
        return;
    }
    match mine.retire() {
        Ok(to) => tracing::info!("{} held no network; moved aside to {}", dir.display(), to.display()),
        Err(e) => tracing::warn!("could not move {} aside: {e:#}", dir.display()),
    }
}

/// What this computer's app folder holds, for choosing the first screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setup {
    /// Nothing yet: the first run.
    Fresh,
    /// A device key but no network: an earlier first run was left half way.
    Unfinished,
    /// A network whose list of devices opens: the home screen.
    Network,
    /// A network is here but its list of devices cannot be opened (the reason, for details).
    Unreadable(String),
}

pub fn setup_of(home: &Home) -> Setup {
    if !home.is_initialised() {
        return Setup::Fresh;
    }
    match home.roster() {
        Ok(Some(_)) => Setup::Network,
        Ok(None) => Setup::Unfinished,
        Err(e) => Setup::Unreadable(format!("{e:#}")),
    }
}

/// What to tell the person when the list of devices is there but cannot be opened.
pub fn unreadable_message(reason: &str, folder: &Path) -> Plain {
    let low = reason.to_lowercase();
    let what = if low.contains("signature") || low.contains("owner") {
        "Your network is on this computer, but otherhand could not check its list of devices."
    } else {
        "Your network is on this computer, but otherhand could not read its list of devices."
    };
    Plain::new(
        what,
        format!("Nothing was changed or deleted: your devices and your network key are exactly as they were. Press Try again. If this stays, send the file app.log from {} to the person who gave you this app, and do not start a new network.", folder.display()),
    )
    .with_detail(reason.to_string())
}

/// A computer that was set up but is not in a network yet (`Setup::Unfinished`): carry on from the
/// choice. It keeps its device key; a changed name is saved; starting a network makes the owner
/// key and the first list here. A computer that has a network is refused, never overwritten.
pub fn resume_device(home: &Home, name: &str, owner: bool) -> Result<()> {
    anyhow::ensure!(setup_of(home) == Setup::Unfinished, "this computer is already in a network");
    let info = DeviceInfo { name: clean_name(name), roles: roles_for_this_os() };
    home.save_info(&info)?;
    if owner {
        home.become_owner()?;
    }
    Ok(())
}

/// An earlier build paired devices one by one and made this folder. The network works differently,
/// so that folder is moved aside (renamed, never deleted) and the app starts fresh. Returns where
/// the old one went.
pub fn retire_old_setup(home: &Home) -> Result<Option<PathBuf>> {
    if home.is_initialised() && !home.is_mesh() {
        return Ok(Some(home.retire()?));
    }
    Ok(None)
}

/// A name this computer calls itself, cleaned for the roster.
pub fn default_device_name() -> String {
    let raw = if cfg!(windows) {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    } else {
        let scutil = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output().ok();
        let from_scutil = scutil.and_then(|o| String::from_utf8(o.stdout).ok()).unwrap_or_default();
        if from_scutil.trim().is_empty() {
            std::process::Command::new("hostname").output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).unwrap_or_default()
        } else {
            from_scutil
        }
    };
    clean_name(&raw)
}

pub fn clean_name(raw: &str) -> String {
    let s: String = raw.trim().trim_end_matches(".local").chars().filter(|c| c.is_alphanumeric() || " _.-".contains(*c)).collect();
    let s = s.trim().chars().take(40).collect::<String>();
    if s.is_empty() { "My computer".into() } else { s }
}

/// What this build of the app can do on this OS.
pub struct Abilities {
    /// This device can be controlled (screen capture and input exist).
    pub host: bool,
}

pub fn abilities() -> Abilities {
    Abilities { host: cfg!(any(windows, target_os = "macos")) }
}

pub fn roles_for_this_os() -> Roles {
    Roles { host: abilities().host, controller: true }
}

pub fn init_device(home: &Home, name: &str, owner: bool) -> Result<()> {
    let info = DeviceInfo { name: clean_name(name), roles: roles_for_this_os() };
    if owner {
        home.init_owner(&info)?;
    } else {
        home.init(&info)?;
    }
    Ok(())
}

/// What a background task tells the screen.
pub enum Msg {
    NodeUp { addrs: Vec<String> },
    NodeDown(Plain),
    /// A join code is open on this device (the first device shows it).
    InviteReady { code: String },
    /// Both sides show these four words and ask the person.
    CheckWords { words: String, other_name: Option<String> },
    /// This device joined a network.
    JoinDone(String),
    JoinFailed(Plain),
    /// On the first device: someone joined.
    MemberJoined(String),
    /// The member list changed (someone joined, was removed, the relay changed).
    RosterChanged,
    Info(String),
    Failed(Plain),
}

pub struct Engine {
    pub rt: Runtime,
    pub home_dir: PathBuf,
    pub tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    answer: Arc<Mutex<Option<Sender<bool>>>>,
    pub mesh: Arc<Mesh>,
    node: Arc<tokio::sync::Mutex<Option<host::Running>>>,
    /// How this device uses the network (tests change it; the app leaves it alone).
    pub net: NetOptions,
    join_task: Option<tokio::task::JoinHandle<()>>,
}

/// Show the four words and wait for the person's answer (a click on this side).
fn ask_person(answer: &Arc<Mutex<Option<Sender<bool>>>>, tx: &Sender<Msg>, words: &str, other: Option<&str>) -> bool {
    let (atx, arx) = channel();
    *answer.lock().unwrap() = Some(atx);
    let _ = tx.send(Msg::CheckWords { words: words.to_string(), other_name: other.map(str::to_string) });
    arx.recv_timeout(Duration::from_secs(300)).unwrap_or(false)
}

impl Engine {
    pub fn new(home: &Home) -> Result<Engine> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().thread_name("otherhand-net").build()?;
        let (tx, rx) = channel();
        let mesh = Mesh::new();
        let answer: Arc<Mutex<Option<Sender<bool>>>> = Arc::new(Mutex::new(None));
        // What happens on the network, as messages for the screen.
        let (etx, erx) = channel();
        mesh.set_events(etx);
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = erx.recv() {
                let m = match ev {
                    NodeEvent::RosterChanged => Msg::RosterChanged,
                    NodeEvent::MemberJoined(n) => Msg::MemberJoined(n),
                    NodeEvent::JoinFailed(w) => Msg::JoinFailed(plain::explain(&w, Where::Invite, None)),
                };
                if tx2.send(m).is_err() {
                    break;
                }
            }
        });
        // When someone joins through this device, ask the person here too.
        let (a2, tx3) = (answer.clone(), tx.clone());
        mesh.set_join_confirm(Arc::new(move |words, name, _roles| ask_person(&a2, &tx3, words, Some(name))));
        Ok(Engine { rt, home_dir: home.dir.clone(), tx, rx, answer, mesh, node: Arc::new(tokio::sync::Mutex::new(None)), net: NetOptions::default(), join_task: None })
    }

    fn home(&self) -> Home {
        Home { dir: self.home_dir.clone() }
    }

    /// Go on the network: keep the member list up to date, take joins, and (Mac, Windows) accept
    /// sessions from members. The host's rules (permissions, approval, the banner) are the host's own.
    pub fn start_node(&self) {
        #[cfg(any(windows, target_os = "macos"))]
        let platform: Option<host::PlatformFactory> = {
            let f: host::PlatformFactory = Arc::new(|| rd_platform::open(rd_platform::Kind::Auto));
            Some(f)
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let platform: Option<host::PlatformFactory> = None;
        self.start_node_with(platform, self.net.clone());
    }

    pub fn start_node_with(&self, platform: Option<host::PlatformFactory>, net: NetOptions) {
        let (home, tx, mesh, slot) = (self.home(), self.tx.clone(), self.mesh.clone(), self.node.clone());
        self.rt.spawn(async move {
            if let Err(e) = start_node_inner(home, tx.clone(), mesh, slot, platform, net).await {
                let _ = tx.send(Msg::NodeDown(plain::explain(&format!("{e:#}"), Where::Network, None)));
            }
        });
    }

    /// Stop the node and start it again (after the network's relay changed).
    pub fn restart_node(&self) {
        let slot = self.node.clone();
        let (home, tx, mesh, net) = (self.home(), self.tx.clone(), self.mesh.clone(), self.net.clone());
        self.rt.spawn(async move {
            let old = slot.lock().await.take();
            let had_platform = match &old {
                Some(_) => cfg!(any(windows, target_os = "macos")),
                None => return,
            };
            if let Some(r) = old {
                r.stop().await;
            }
            #[cfg(any(windows, target_os = "macos"))]
            let platform: Option<host::PlatformFactory> = if had_platform {
                let f: host::PlatformFactory = Arc::new(|| rd_platform::open(rd_platform::Kind::Auto));
                Some(f)
            } else {
                None
            };
            #[cfg(not(any(windows, target_os = "macos")))]
            let platform: Option<host::PlatformFactory> = {
                let _ = had_platform;
                None
            };
            if let Err(e) = start_node_inner(home, tx.clone(), mesh, slot, platform, net).await {
                let _ = tx.send(Msg::NodeDown(plain::explain(&format!("{e:#}"), Where::Network, None)));
            }
        });
    }

    pub fn stop_node(&self) {
        let slot = self.node.clone();
        self.rt.block_on(async move {
            if let Some(r) = slot.lock().await.take() {
                r.stop().await;
            }
        });
    }

    /// Who is online right now, as this device last found out.
    pub fn presence(&self) -> HashMap<PublicKey, Presence> {
        self.mesh.snapshot()
    }

    pub fn answer_check(&self, matches: bool) {
        if let Some(a) = self.answer.lock().unwrap().take() {
            let _ = a.send(matches);
        }
    }

    pub fn cancel_join(&mut self) {
        self.answer_check(false);
        if let Some(t) = self.join_task.take() {
            t.abort();
        }
    }

    /// Open an invitation on this device (it holds the network key): one code, ten minutes.
    pub fn open_invite(&self) {
        let (home, tx, mesh, slot, net) = (self.home(), self.tx.clone(), self.mesh.clone(), self.node.clone(), self.net.clone());
        self.rt.spawn(async move {
            let r: Result<String> = async {
                let guard = slot.lock().await;
                let running = guard.as_ref().context("this device is not on the network yet; wait a moment and try again")?;
                let addrs = endpoint::local_addrs(&running.endpoint, &net).await;
                let id = home.device_key()?.public();
                Ok(mesh.open_invite(&home, id, &addrs, running.relay.clone())?.encode())
            }
            .await;
            let _ = tx.send(match r {
                Ok(code) => Msg::InviteReady { code },
                Err(e) => Msg::Failed(plain::explain(&format!("{e:#}"), Where::Invite, None)),
            });
        });
    }

    pub fn close_invite(&self) {
        self.mesh.close_invite();
    }

    /// New device: join the network the code names. The first device and this one both show four
    /// words; the person compares them and clicks on each.
    pub fn join(&mut self, code_text: String) {
        self.cancel_join();
        let (home, tx, mesh, slot, answer, net) = (self.home(), self.tx.clone(), self.mesh.clone(), self.node.clone(), self.answer.clone(), self.net.clone());
        self.join_task = Some(self.rt.spawn(async move {
            let r = async {
                let code = JoinCode::decode(code_text.trim())?;
                let (a2, tx2) = (answer.clone(), tx.clone());
                join::join(&home, &net, &code, move |check| ask_person(&a2, &tx2, check, None)).await
            }
            .await;
            match r {
                Ok(j) => {
                    let _ = tx.send(Msg::JoinDone(format!("Joined {} ({}). Added by {}.", rd_core::mesh::network_words(&j.owner), j.name, j.inviter_name)));
                    #[cfg(any(windows, target_os = "macos"))]
                    let platform: Option<host::PlatformFactory> = {
                        let f: host::PlatformFactory = Arc::new(|| rd_platform::open(rd_platform::Kind::Auto));
                        Some(f)
                    };
                    #[cfg(not(any(windows, target_os = "macos")))]
                    let platform: Option<host::PlatformFactory> = None;
                    if let Err(e) = start_node_inner(home, tx.clone(), mesh, slot, platform, net).await {
                        let _ = tx.send(Msg::NodeDown(plain::explain(&format!("{e:#}"), Where::Network, None)));
                    }
                }
                Err(e) => {
                    let _ = tx.send(Msg::JoinFailed(plain::explain(&format!("{e:#}"), Where::Join, None)));
                }
            }
        }));
    }

    /// Remove a member (this device holds the network key). The others learn it from each other.
    pub fn remove_member(&self, id: &PublicKey) -> Result<String> {
        let (name, _v) = mesh::remove_member(&self.home(), id)?;
        self.mesh.poke();
        Ok(format!("Removed {name}. Your other devices learn about it from each other; one that is off learns when it is next on."))
    }

    /// Set (or clear) the network's relay, then pick it up here. Other members get it by syncing.
    pub fn set_relay(&self, url: Option<String>) -> Result<()> {
        if let Some(u) = &url {
            endpoint::parse_relay(u)?;
        }
        mesh::set_relay(&self.home(), url)?;
        self.mesh.poke();
        self.restart_node();
        Ok(())
    }

    /// Write a passphrase-protected backup of the network key (takes a moment: the passphrase is
    /// stretched on purpose).
    pub fn key_backup(&self, path: PathBuf, passphrase: String) {
        let (home, tx) = (self.home(), self.tx.clone());
        std::thread::spawn(move || {
            let r = (|| -> Result<()> {
                let key = home.owner_key()?;
                let text = rd_core::keybackup::seal(&key, &passphrase)?;
                std::fs::write(&path, format!("{text}\n")).with_context(|| format!("writing {}", path.display()))?;
                Ok(())
            })();
            let _ = tx.send(match r {
                Ok(()) => Msg::Info(format!("Backup saved to {}. Keep the file and its password in different places.", path.display())),
                Err(e) => Msg::Failed(plain::explain(&format!("{e:#}"), Where::Other, None)),
            });
        });
    }

    /// Take the network key from a backup file, on a device that is already a member.
    pub fn key_restore(&self, path: PathBuf, passphrase: String) {
        let (home, tx) = (self.home(), self.tx.clone());
        std::thread::spawn(move || {
            let r = (|| -> Result<()> {
                let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
                let key = rd_core::keybackup::open(&text, &passphrase)?;
                home.restore_owner_key(&key)
            })();
            let _ = tx.send(match r {
                Ok(()) => Msg::Info("This computer now approves new devices. Use the network from one computer at a time.".into()),
                Err(e) => Msg::Failed(plain::explain(&format!("{e:#}"), Where::Other, None)),
            });
        });
    }
}

async fn start_node_inner(
    home: Home,
    tx: Sender<Msg>,
    mesh: Arc<Mesh>,
    slot: Arc<tokio::sync::Mutex<Option<host::Running>>>,
    platform: Option<host::PlatformFactory>,
    net: NetOptions,
) -> Result<()> {
    let mut guard = slot.lock().await;
    if guard.is_some() {
        return Ok(());
    }
    // A device that cannot be controlled (no host role) still keeps the network up to date.
    let platform = platform.filter(|_| home.info().map(|i| i.roles.host).unwrap_or(false));
    let approver: Option<host::Approver> = Some(Arc::new(|name, perms| {
        let text = format!("Allow {name} to connect to this computer with: {}?", perms.describe());
        #[cfg(windows)]
        {
            rd_platform::win::ask_dialog("otherhand: someone wants to connect", &text)
        }
        #[cfg(target_os = "macos")]
        {
            rd_platform::mac::ask_dialog("otherhand: someone wants to connect", &text)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (name, perms, text);
            false
        }
    }));
    let running = host::start(home, HostOptions { net, platform, approver, mesh }).await?;
    let _ = tx.send(Msg::NodeUp { addrs: running.addrs.clone() });
    *guard = Some(running);
    Ok(())
}

// ---------------------------------------------------------------------------
// The live session

/// What the viewer window asks the session to do.
pub enum Cmd {
    Send(C2H),
    /// Ask for the remote clipboard text after a short wait (after a copy).
    FetchClipboardSoon,
    Close,
}

/// What the session tells the viewer window.
pub enum Note {
    Connected {
        host_name: String,
        granted: Perms,
        monitors: Vec<rd_core::proto::Monitor>,
        canvas: Arc<Mutex<rd_core::frame::Canvas>>,
        frames: watch::Receiver<u64>,
    },
    RemoteClipboard(String),
    /// A request failed but the session goes on.
    Warn(String),
    Ended(Plain),
}

pub struct Live {
    pub cmds: amp::UnboundedSender<Cmd>,
    pub notes: Receiver<Note>,
}

pub fn connect(rt: &Runtime, home_dir: PathBuf, device: String) -> Live {
    connect_with(rt, home_dir, device, None)
}

/// `addrs` overrides where to dial (tests); `None` uses what the members told each other.
pub fn connect_with(rt: &Runtime, home_dir: PathBuf, device: String, addrs: Option<Vec<String>>) -> Live {
    let (ntx, nrx) = channel();
    let (ctx, mut crx) = amp::unbounded_channel::<Cmd>();
    rt.spawn(async move {
        let home = Home { dir: home_dir };
        let addrs = addrs.unwrap_or_default();
        let opts = ConnectOptions::new(NetOptions::default(), addrs, Perms::VIEW | Perms::INPUT | Perms::CLIPBOARD_TEXT);
        let session = match ctrl::connect(&home, &device, opts).await {
            Ok(s) => s,
            Err(e) => {
                let _ = ntx.send(Note::Ended(plain::explain(&format!("{e:#}"), Where::Connect, Some(&device))));
                return;
            }
        };
        let _ = ntx.send(Note::Connected {
            host_name: session.host_name.clone(),
            granted: session.granted,
            monitors: session.monitors.clone(),
            canvas: session.canvas.clone(),
            frames: session.frames.clone(),
        });
        let reason = run_session(&session, &mut crx, &ntx, &device).await;
        let _ = ntx.send(Note::Ended(reason));
        session.close().await;
    });
    Live { cmds: ctx, notes: nrx }
}

async fn run_session(s: &ctrl::Session, crx: &mut amp::UnboundedReceiver<Cmd>, ntx: &Sender<Note>, device: &str) -> Plain {
    let mut fetch_at: Option<tokio::time::Instant> = None;
    loop {
        let wait_fetch = async {
            match fetch_at {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            cmd = crx.recv() => match cmd {
                Some(Cmd::Send(m)) => {
                    if let Err(e) = s.send(&m).await {
                        return plain::explain(&format!("closed by peer: {e:#}"), Where::Connect, Some(device));
                    }
                }
                Some(Cmd::FetchClipboardSoon) => fetch_at = Some(tokio::time::Instant::now() + Duration::from_millis(300)),
                Some(Cmd::Close) | None => return Plain::new("Disconnected.", ""),
            },
            _ = wait_fetch => {
                fetch_at = None;
                if s.send(&C2H::ClipboardGet).await.is_err() {
                    return plain::explain("closed by peer", Where::Connect, Some(device));
                }
            }
            ev = s.next_event(Duration::from_secs(3600)) => match ev {
                Ok(H2C::ClipboardText { text }) => { let _ = ntx.send(Note::RemoteClipboard(text)); }
                Ok(H2C::Closing { reason }) => return closing(&reason, device),
                Ok(H2C::Failed { what, reason }) => { let _ = ntx.send(Note::Warn(format!("{what}: {reason}"))); }
                Ok(_) => {}
                Err(e) => {
                    if s.conn.close_reason().is_some() {
                        return plain::explain("closed by peer", Where::Connect, Some(device));
                    }
                    if !format!("{e:#}").contains("no reply") {
                        return plain::explain(&format!("{e:#}"), Where::Connect, Some(device));
                    }
                }
            },
            _ = s.conn.closed() => return plain::explain("closed by peer", Where::Connect, Some(device)),
        }
    }
}

/// The other computer ended the session itself: say it plainly.
fn closing(reason: &str, device: &str) -> Plain {
    let r = reason.to_lowercase();
    if r.contains("removed from the network") {
        return Plain::new(format!("{device} removed this device from the network."), "Join again with a new code from the first device.").with_detail(reason);
    }
    if r.contains("disconnect") || r.contains("ended by") || r.contains("bye") || reason.is_empty() {
        return Plain::new(format!("{device} ended the session."), "Press Connect again whenever you like.").with_detail(reason);
    }
    Plain::new(format!("{device} ended the session: {reason}."), "Press Connect again if you want to carry on.").with_detail(reason)
}

/// The address-free way to ask whether a device is on: nothing here yet; the list shows saved state only.
#[allow(dead_code)]
pub fn tailscale_hint() -> Option<std::net::Ipv4Addr> {
    endpoint::tailscale_ipv4()
}

/// Real folders made by the farhand command-line app from before the rename (see
/// `tests/fixtures/farhand-era/make-fixtures.sh`): an owner and a member of one network. The
/// carry-over is tested against these, not against folders today's code made itself.
#[cfg(test)]
pub(crate) mod farhand_era {
    use std::path::{Path, PathBuf};

    pub const BACKUP_PASSPHRASE: &str = "correct horse battery staple";
    /// The three words farhand's own `members` command printed for this network.
    pub const NETWORK_WORDS: &str = "basin blimp jam";

    pub fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/farhand-era").join(name)
    }

    /// Put one fixture where the old app kept it: `<base>/farhand-app`, as an old app left it
    /// (owner-only files, its own folder written into policy.toml).
    pub fn install(base: &Path, who: &str) -> PathBuf {
        let dest = base.join("farhand-app");
        copy(&fixture(who), &dest);
        let policy = std::fs::read_to_string(dest.join("policy.toml")).unwrap();
        std::fs::write(dest.join("policy.toml"), policy.replace("@FARHAND_APP@", &dest.display().to_string())).unwrap();
        std::fs::create_dir_all(dest.join("inbox")).unwrap();
        std::fs::create_dir_all(dest.join("outbox")).unwrap();
        dest
    }

    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let target = to.join(e.file_name());
            std::fs::copy(e.path(), &target).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
    }

    /// Is the old folder as farhand left it? Every file it had is there with the same bytes. The
    /// one thing that may have been added is `stop.request`, the empty hand-over note that asks a
    /// farhand still running in the background to leave (it removes the note itself).
    pub fn untouched(dir: &Path, before: &[(String, Vec<u8>)]) -> bool {
        let mut after = snapshot(dir);
        after.retain(|(name, _)| name != "stop.request");
        after == before
    }

    /// Every file under a folder, with its bytes, to show a folder was not touched.
    pub fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    out.push((format!("{}/", p.strip_prefix(root).unwrap().display()), vec![]));
                    walk(root, &p, out);
                } else {
                    out.push((p.strip_prefix(root).unwrap().display().to_string(), std::fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = vec![];
        walk(dir, dir, &mut out);
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rd_core::proto::Button;
    use rd_net::host;
    use rd_platform::test_backend::{self, Recorded, TestHandle};

    fn wait<T>(rx: &Receiver<Msg>, f: impl Fn(&Msg) -> Option<T>) -> T {
        for _ in 0..400 {
            if let Ok(m) = rx.recv_timeout(Duration::from_millis(50))
                && let Some(t) = f(&m)
            {
                return t;
            }
        }
        panic!("timed out waiting for a message");
    }

    fn note_wait<T>(rx: &Receiver<Note>, f: impl Fn(&Note) -> Option<T>) -> T {
        for _ in 0..400 {
            if let Ok(n) = rx.recv_timeout(Duration::from_millis(50))
                && let Some(t) = f(&n)
            {
                return t;
            }
        }
        panic!("timed out waiting for a note");
    }

    #[test]
    fn a_folder_from_the_old_pairing_is_moved_aside_not_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let old = Home { dir: tmp.path().join("otherhand-app") };
        old.init(&DeviceInfo { name: "Old".into(), roles: Roles { host: false, controller: true } }).unwrap();
        std::fs::remove_file(old.dir.join("mesh.toml")).unwrap();
        let moved = retire_old_setup(&old).unwrap().expect("moved");
        assert!(moved.join("device.key").exists(), "nothing deleted");
        assert!(!old.is_initialised(), "the app folder is free for a fresh start");
        let fresh = Home { dir: tmp.path().join("otherhand-app") };
        fresh.init(&DeviceInfo { name: "New".into(), roles: Roles { host: true, controller: true } }).unwrap();
        assert!(retire_old_setup(&fresh).unwrap().is_none(), "a network folder is left alone");
    }

    /// Two computers already run a network from the days the app was called farhand:
    /// the first start of otherhand must pick that network up, not make a new device.
    #[test]
    fn the_network_of_the_old_farhand_app_carries_over_to_otherhand() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let old = Home { dir: base.join("farhand-app") };
        let owner_key = old.init_owner(&DeviceInfo { name: "Mac".into(), roles: Roles { host: true, controller: true } }).unwrap();
        let device_before = old.device_key().unwrap().public();
        let roster_before = old.roster().unwrap().expect("a network");
        assert!(old.is_mesh());

        let home = app_home_in(base).unwrap();
        assert_eq!(home.dir, base.join("otherhand-app"));
        assert!(home.is_initialised() && home.is_mesh(), "the new folder is the same network");
        assert_eq!(home.device_key().unwrap().public(), device_before, "same device, same key: nobody joins again");
        assert_eq!(home.owner_key().unwrap().public(), owner_key.public(), "the owner key came along too");
        assert_eq!(home.info().unwrap().name, "Mac");
        assert_eq!(home.roster().unwrap().expect("roster"), roster_before, "the signed roster is carried over byte for byte");
        assert!(retire_old_setup(&home).unwrap().is_none(), "a network folder is not set aside");
        assert!(old.is_initialised(), "the old folder is left in place as a way back");

        // a clean computer, or one that has already moved over, just gets its own folder
        let clean = tempfile::tempdir().unwrap();
        let fresh = app_home_in(clean.path()).unwrap();
        assert!(!fresh.is_initialised());
    }

    /// The whole story the window drives: start a network, join it with one code (four check words,
    /// a click on each side), connect from the second device with no address typed in, move the
    /// mouse, press keys, copy text both ways, disconnect.
    #[test]
    fn start_a_network_join_with_a_code_then_control_the_other_device() {
        let tmp = tempfile::tempdir().unwrap();
        let mac = Home { dir: tmp.path().join("mac") };
        let pc = Home { dir: tmp.path().join("pc") };
        mac.init_owner(&DeviceInfo { name: "Mac".into(), roles: Roles { host: true, controller: true } }).unwrap();
        pc.init(&DeviceInfo { name: "PC".into(), roles: Roles { host: false, controller: true } }).unwrap();
        for h in [&mac, &pc] {
            let mut policy = h.policy().unwrap();
            policy.port = 0;
            h.save_policy(&policy).unwrap();
        }
        let mut mac_e = Engine::new(&mac).unwrap();
        let mut pc_e = Engine::new(&pc).unwrap();
        mac_e.net.advertise_loopback = true;
        pc_e.net.advertise_loopback = true;

        // The first device goes on the network and opens a code.
        let handle = TestHandle::default();
        let h2 = handle.clone();
        let factory: host::PlatformFactory = Arc::new(move || Ok(test_backend::platform(h2.clone())));
        mac_e.start_node_with(Some(factory), mac_e.net.clone());
        wait(&mac_e.rx, |m| matches!(m, Msg::NodeUp { .. }).then_some(()));
        mac_e.open_invite();
        let code = wait(&mac_e.rx, |m| match m {
            Msg::InviteReady { code } => Some(code.clone()),
            _ => None,
        });
        assert!(code.starts_with("otherhand-join-1:"));
        assert!(code.len() < 300, "one short code: {}", code.len());

        // The new device pastes it; both show the same four words.
        pc_e.join(code);
        let w_mac = wait(&mac_e.rx, |m| match m {
            Msg::CheckWords { words, other_name } => Some((words.clone(), other_name.clone())),
            _ => None,
        });
        let w_pc = wait(&pc_e.rx, |m| match m {
            Msg::CheckWords { words, .. } => Some(words.clone()),
            _ => None,
        });
        assert_eq!(w_mac.0, w_pc, "both sides show the same four words");
        assert_eq!(w_mac.0.split_whitespace().count(), 4);
        assert_eq!(w_mac.1.as_deref(), Some("PC"), "the first device is told who is joining");
        mac_e.answer_check(true);
        pc_e.answer_check(true);
        wait(&pc_e.rx, |m| matches!(m, Msg::JoinDone(_)).then_some(()));
        wait(&mac_e.rx, |m| matches!(m, Msg::MemberJoined(_)).then_some(()));
        wait(&pc_e.rx, |m| matches!(m, Msg::NodeUp { .. }).then_some(()));
        assert!(pc.is_mesh() && pc.roster().unwrap().unwrap().device(&mac.device_key().unwrap().public()).is_some());

        // The PC is online as far as the Mac can tell, and the other way round.
        let pc_id = pc.device_key().unwrap().public();
        let mac_id = mac.device_key().unwrap().public();
        for _ in 0..150 {
            if mac_e.presence().get(&pc_id).is_some_and(|p| p.online) && pc_e.presence().get(&mac_id).is_some_and(|p| p.online) {
                break;
            }
            mac_e.mesh.poke();
            pc_e.mesh.poke();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(mac_e.presence().get(&pc_id).is_some_and(|p| p.online), "the Mac sees the PC online");
        assert!(pc_e.presence().get(&mac_id).is_some_and(|p| p.online), "the PC sees the Mac online");

        // Connect from the PC with no address typed: the members told each other.
        let live = connect_with(&pc_e.rt, pc.dir.clone(), "Mac".into(), None);
        let (host_name, granted, canvas) = note_wait(&live.notes, |n| match n {
            Note::Connected { host_name, granted, canvas, .. } => Some((host_name.clone(), *granted, canvas.clone())),
            Note::Ended(why) => panic!("could not connect: {}", why.line()),
            _ => None,
        });
        assert_eq!(host_name, "Mac");
        assert!(granted.contains(Perms::VIEW | Perms::INPUT | Perms::CLIPBOARD_TEXT));
        for _ in 0..200 {
            if canvas.lock().unwrap().ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        {
            let c = canvas.lock().unwrap();
            assert!(c.ready, "the picture of the Mac arrived");
            assert_eq!((c.width, c.height), (test_backend::WIDTH, test_backend::HEIGHT));
        }

        // Mouse, scroll, keys.
        for m in [
            C2H::PointerMove { x: 10, y: 20 },
            C2H::PointerButton { button: Button::Left, down: true },
            C2H::PointerButton { button: Button::Left, down: false },
            C2H::Scroll { dx: 0, dy: -3 },
            C2H::Key { keysym: 0x61, down: true },
            C2H::Key { keysym: 0x61, down: false },
        ] {
            live.cmds.send(Cmd::Send(m)).unwrap();
        }
        let mut got = vec![];
        for _ in 0..100 {
            got = handle.input.lock().unwrap().clone();
            if got.len() >= 6 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            got,
            vec![
                Recorded::Move(10, 20),
                Recorded::Button(Button::Left, true),
                Recorded::Button(Button::Left, false),
                Recorded::Scroll(0, -3),
                Recorded::Key(0x61, true),
                Recorded::Key(0x61, false),
            ]
        );

        // Clipboard text, this side to the Mac and back.
        live.cmds.send(Cmd::Send(C2H::ClipboardSet { text: "from the pc".into() })).unwrap();
        for _ in 0..100 {
            if *handle.clipboard.lock().unwrap() == "from the pc" {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(*handle.clipboard.lock().unwrap(), "from the pc");
        *handle.clipboard.lock().unwrap() = "from the mac".into();
        live.cmds.send(Cmd::FetchClipboardSoon).unwrap();
        let back = note_wait(&live.notes, |n| match n {
            Note::RemoteClipboard(t) => Some(t.clone()),
            _ => None,
        });
        assert_eq!(back, "from the mac");

        // Disconnect.
        live.cmds.send(Cmd::Close).unwrap();
        note_wait(&live.notes, |n| matches!(n, Note::Ended(_)).then_some(()));

        // The key holder removes the PC: the PC is refused from then on.
        mac_e.remove_member(&pc_id).unwrap();
        let live = connect_with(&pc_e.rt, pc.dir.clone(), "Mac".into(), None);
        let why = note_wait(&live.notes, |n| match n {
            Note::Ended(why) => Some(why.line()),
            Note::Connected { .. } => panic!("a removed device got in"),
            _ => None,
        });
        assert!(why.contains("does not accept") || why.contains("removed"), "a removed device is told so in words: {why}");
        mac_e.stop_node();
        pc_e.stop_node();
    }

    /// Backup of the network key from the app, restored on another member.
    #[test]
    fn the_key_backup_works_from_the_engine() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Home { dir: tmp.path().join("a") };
        let b = Home { dir: tmp.path().join("b") };
        a.init_owner(&DeviceInfo { name: "A".into(), roles: Roles { host: true, controller: true } }).unwrap();
        // B is a member that does not hold the key: copy the roster, as a join would.
        b.init(&DeviceInfo { name: "B".into(), roles: Roles { host: true, controller: true } }).unwrap();
        let mut r = a.roster().unwrap().unwrap();
        r.upsert(rd_core::roster::RosterDevice {
            id: b.device_key().unwrap().public(),
            name: "B".into(),
            roles: Roles { host: true, controller: true },
            perms: Perms::all(),
        })
        .unwrap();
        let signed = r.sign_next(&a.owner_key().unwrap()).unwrap();
        a.save_roster(&signed).unwrap();
        b.save_roster(&signed).unwrap();
        let ea = Engine::new(&a).unwrap();
        let eb = Engine::new(&b).unwrap();
        let file = tmp.path().join("key.backup");
        ea.key_backup(file.clone(), "short".into());
        let m = wait(&ea.rx, |m| match m {
            Msg::Failed(w) => Some(w.line()),
            Msg::Info(_) => Some(String::new()),
            _ => None,
        });
        assert!(m.contains("12"), "a short passphrase is refused: {m}");
        ea.key_backup(file.clone(), "a long enough passphrase".into());
        wait(&ea.rx, |m| matches!(m, Msg::Info(_)).then_some(()));
        eb.key_restore(file.clone(), "the wrong passphrase!!".into());
        wait(&eb.rx, |m| matches!(m, Msg::Failed(_)).then_some(()));
        assert!(!b.has_owner_key());
        eb.key_restore(file, "a long enough passphrase".into());
        wait(&eb.rx, |m| matches!(m, Msg::Info(_)).then_some(()));
        assert!(b.has_owner_key());
    }

    // ---- a network made by farhand, carried over to otherhand ------------------------------------

    use super::farhand_era::{self, BACKUP_PASSPHRASE, NETWORK_WORDS};

    fn names_in(h: &Home) -> Vec<String> {
        let mut n: Vec<String> = h.roster().unwrap().unwrap().devices.iter().map(|d| d.name.clone()).collect();
        n.sort();
        n
    }

    /// The owner's computer (the PC in the field): a folder farhand made, first start of otherhand.
    /// It must open on the home screen with the same network, the same network key and the same
    /// members, with no code and no joining, and the old folder must not change by a byte.
    #[test]
    fn the_owners_farhand_folder_opens_on_the_devices_with_its_network_key_and_members() {
        let tmp = tempfile::tempdir().unwrap();
        let old = farhand_era::install(tmp.path(), "owner");
        let before = farhand_era::snapshot(&old);
        let owner_key_before = std::fs::read(old.join("owner.key")).unwrap();
        let device_before = std::fs::read(old.join("device.key")).unwrap();
        let roster_before = std::fs::read(old.join("roster.bin")).unwrap();

        // Today's code reading the old roster as it is: this is the line that used to fail
        // ("roster signature does not verify"), which sent the app to the join screen.
        let as_it_was = Home { dir: old.clone() };
        assert!(as_it_was.roster().unwrap().is_some(), "a roster farhand signed opens");

        let home = app_home_in(tmp.path()).unwrap();
        assert_eq!(home.dir, tmp.path().join("otherhand-app"));
        assert_eq!(setup_of(&home), Setup::Network, "the first screen is the home screen, not the join screen");
        assert_eq!(std::fs::read(home.path("owner.key")).unwrap(), owner_key_before, "the network key came along, byte for byte");
        assert_eq!(std::fs::read(home.path("device.key")).unwrap(), device_before, "same device, same key");
        assert_eq!(std::fs::read(home.path("roster.bin")).unwrap(), roster_before, "the signed list is carried over as it is");
        assert!(home.has_owner_key() && home.owner_key().is_ok());
        assert_eq!(names_in(&home), vec!["Studio Mac".to_string(), "Studio PC".to_string()], "its members");
        assert_eq!(home.info().unwrap().name, "Studio PC");
        assert_eq!(rd_core::mesh::network_words(&home.roster().unwrap().unwrap().owner), NETWORK_WORDS, "the network shows the words farhand showed");

        // What farhand wrote beside the list works too.
        assert!(!home.records().is_empty() && home.records().len() == home.signed_records().len(), "its address records still verify");
        let key = home.device_key().unwrap();
        let entries = rd_core::audit::verify(&home.audit_path(), &key.public()).unwrap();
        assert!(entries.len() >= 3, "its audit log still checks");
        let _ = rd_core::audit::AuditLog::open(&home.audit_path(), key).unwrap();
        let set_aside = std::fs::read_dir(&home.dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains("failed-check"));
        assert!(!set_aside, "the audit log was not set aside as damaged");
        let policy = home.policy().unwrap();
        assert_eq!(policy.inbox, home.dir.join("inbox"), "the inbox moved with the folder");

        // The old folder is exactly as farhand left it, and a second start changes nothing.
        assert!(farhand_era::untouched(&old, &before), "the old folder was not changed");
        let again = app_home_in(tmp.path()).unwrap();
        assert_eq!(setup_of(&again), Setup::Network);
        assert!(farhand_era::untouched(&old, &before));
        assert!(retire_old_setup(&home).unwrap().is_none(), "a network folder is not set aside");
    }

    /// The Mac (a member that joined by a code): the same, without a network key.
    #[test]
    fn a_members_farhand_folder_opens_on_the_devices_too() {
        let tmp = tempfile::tempdir().unwrap();
        let old = farhand_era::install(tmp.path(), "member");
        let before = farhand_era::snapshot(&old);
        let home = app_home_in(tmp.path()).unwrap();
        assert_eq!(setup_of(&home), Setup::Network);
        assert!(!home.has_owner_key(), "a member never holds the network key");
        assert_eq!(names_in(&home), vec!["Studio Mac".to_string(), "Studio PC".to_string()]);
        assert_eq!(home.info().unwrap().name, "Studio Mac");
        assert_eq!(rd_core::mesh::network_words(&home.roster().unwrap().unwrap().owner), NETWORK_WORDS);
        assert!(farhand_era::untouched(&old, &before));
    }

    /// A key backup farhand wrote still opens, and gives back the very key the PC carries.
    #[test]
    fn a_key_backup_made_by_farhand_still_restores_the_network_key() {
        let tmp = tempfile::tempdir().unwrap();
        farhand_era::install(tmp.path(), "owner");
        let home = app_home_in(tmp.path()).unwrap();
        let text = std::fs::read_to_string(farhand_era::fixture("key.backup")).unwrap();
        assert!(text.starts_with("farhand-key-backup-1:"), "a real farhand backup");
        let key = rd_core::keybackup::open(&text, BACKUP_PASSPHRASE).unwrap();
        assert_eq!(key.public(), home.owner_key().unwrap().public());
    }

    /// The other way the PC could have got here: otherhand had already made its own folder and
    /// left it half way (a name was typed, nothing started or joined). The network must not stay
    /// out of reach because of that; the half-made folder is kept, set aside, not deleted.
    #[test]
    fn a_half_made_otherhand_folder_does_not_keep_the_farhand_network_out() {
        let tmp = tempfile::tempdir().unwrap();
        let old = farhand_era::install(tmp.path(), "owner");
        let before = farhand_era::snapshot(&old);
        let half = Home { dir: tmp.path().join("otherhand-app") };
        half.init(&DeviceInfo { name: "Half".into(), roles: Roles { host: true, controller: true } }).unwrap();
        assert_eq!(setup_of(&half), Setup::Unfinished);
        let half_key = std::fs::read(half.path("device.key")).unwrap();

        let home = app_home_in(tmp.path()).unwrap();
        assert_eq!(setup_of(&home), Setup::Network, "opens on the farhand network");
        assert_eq!(home.info().unwrap().name, "Studio PC");
        let aside: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("otherhand-app-before-")).collect();
        assert_eq!(aside.len(), 1, "the half-made folder was moved aside");
        assert_eq!(std::fs::read(aside[0].join("device.key")).unwrap(), half_key, "and kept, not deleted");
        assert!(farhand_era::untouched(&old, &before));
    }

    /// A computer that already has a network of its own in the new folder is never replaced.
    #[test]
    fn an_otherhand_folder_with_a_network_is_never_replaced_by_the_farhand_one() {
        let tmp = tempfile::tempdir().unwrap();
        farhand_era::install(tmp.path(), "owner");
        let mine = Home { dir: tmp.path().join("otherhand-app") };
        mine.init_owner(&DeviceInfo { name: "Mine".into(), roles: Roles { host: true, controller: true } }).unwrap();
        let roster = std::fs::read(mine.path("roster.bin")).unwrap();
        let home = app_home_in(tmp.path()).unwrap();
        assert_eq!(setup_of(&home), Setup::Network);
        assert_eq!(std::fs::read(home.path("roster.bin")).unwrap(), roster);
        assert_eq!(home.info().unwrap().name, "Mine");
        let aside = std::fs::read_dir(tmp.path()).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains("-before-"));
        assert!(!aside, "nothing was moved aside");
    }

    /// Another otherhand running in the new folder: leave it alone, whatever the old folder holds.
    #[test]
    fn a_folder_another_otherhand_is_running_in_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        farhand_era::install(tmp.path(), "owner");
        let half = Home { dir: tmp.path().join("otherhand-app") };
        half.init(&DeviceInfo { name: "Half".into(), roles: Roles { host: true, controller: true } }).unwrap();
        let _running = crate::instance::acquire(&half.dir, crate::instance::Role::Window, Duration::ZERO).unwrap();
        let home = app_home_in(tmp.path()).unwrap();
        assert_eq!(setup_of(&home), Setup::Unfinished, "not moved while it runs");
        assert!(half.is_initialised());
    }

    /// A network that is here but cannot be opened is said so in words, never turned into a join.
    #[test]
    fn a_network_that_cannot_be_opened_is_told_in_plain_words() {
        let tmp = tempfile::tempdir().unwrap();
        farhand_era::install(tmp.path(), "owner");
        let home = app_home_in(tmp.path()).unwrap();
        let good = std::fs::read(home.path("roster.bin")).unwrap();
        // Damaged bytes in the list.
        let mut bad = good.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        std::fs::write(home.path("roster.bin"), &bad).unwrap();
        let Setup::Unreadable(why) = setup_of(&home) else { panic!("a damaged list must not look like a computer with no network") };
        let msg = unreadable_message(&why, &home.dir);
        assert!(msg.what.contains("could not"), "{}", msg.what);
        assert!(msg.fix.contains("Nothing was changed or deleted"));
        assert!(msg.fix.contains("do not start a new network"));
        for developer_word in ["roster", "signature", "owner", "QUIC", "endpoint"] {
            assert!(!msg.what.to_lowercase().contains(&developer_word.to_lowercase()) && !msg.fix.to_lowercase().contains(&developer_word.to_lowercase()), "{developer_word}");
        }
        assert!(msg.detail.contains("roster") || msg.detail.contains("signature") || msg.detail.contains("parse"), "the raw reason is kept for the details");
        // Put the list back: it opens again.
        std::fs::write(home.path("roster.bin"), &good).unwrap();
        assert_eq!(setup_of(&home), Setup::Network);
    }

    /// A computer set up and left before it joined: the choice comes back, and it can start a
    /// network in place with the device it already has; a computer with a network cannot.
    #[test]
    fn an_unfinished_computer_goes_back_to_the_choice_and_can_start_a_network() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home { dir: tmp.path().join("otherhand-app") };
        assert_eq!(setup_of(&home), Setup::Fresh);
        init_device(&home, "Desk", false).unwrap();
        assert_eq!(setup_of(&home), Setup::Unfinished);
        let device = std::fs::read(home.path("device.key")).unwrap();
        resume_device(&home, "Desk renamed", true).unwrap();
        assert_eq!(setup_of(&home), Setup::Network);
        assert_eq!(std::fs::read(home.path("device.key")).unwrap(), device, "it keeps its device key");
        assert_eq!(home.info().unwrap().name, "Desk renamed");
        assert!(home.has_owner_key());
        let owner = std::fs::read(home.path("owner.key")).unwrap();
        assert!(resume_device(&home, "Again", true).is_err(), "a computer with a network is never started over");
        assert_eq!(std::fs::read(home.path("owner.key")).unwrap(), owner);

        // Joining instead: nothing to make, the device stays as it is.
        let joiner = Home { dir: tmp.path().join("joiner") };
        init_device(&joiner, "Laptop", false).unwrap();
        resume_device(&joiner, "Laptop", false).unwrap();
        assert_eq!(setup_of(&joiner), Setup::Unfinished);
    }
}
