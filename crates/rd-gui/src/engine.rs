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
        let (name, v) = mesh::remove_member(&self.home(), id)?;
        self.mesh.poke();
        Ok(format!("Removed {name} (member list version {v}). Your other devices learn it from each other; one that is off learns when it is next on."))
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
                Ok(()) => Msg::Info(format!("Backup saved to {}. Keep the file and the passphrase apart.", path.display())),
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
                Ok(()) => Msg::Info("This device now holds the network key. Use it from one device at a time.".into()),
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
}
