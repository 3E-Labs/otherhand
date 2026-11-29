//! The command line app. The window app (Tauri) comes later; every action it
//! will offer exists here first.

#[cfg(windows)]
mod winsvc;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use rd_core::names::APP_NAME;
use rd_core::proto::{Button, C2H, H2C};
use rd_core::roster::Roles;
use rd_core::store::{DeviceInfo, Home};
use rd_core::{Perms, audit};
use rd_net::ctrl::{self, ConnectOptions, Session};
use rd_net::host::{self, HostOptions};
use rd_net::join::{self, JoinCode};
use rd_net::{NetOptions, endpoint};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(name = APP_NAME, version, about = "Reach and control your own devices over a private network of your own.")]
struct Cli {
    /// Config folder (default: OTHERHAND_HOME, or the OS config folder).
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// Windows: use the computer-wide config the service runs from
    /// (%ProgramData%\otherhand). Run from a terminal opened as administrator.
    #[arg(long, global = true, conflicts_with = "home")]
    system: bool,
    /// Write the log to this file instead of the terminal.
    #[arg(long, global = true, hide = true)]
    log_file: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone, Default)]
struct Net {
    /// Relay to use (overrides the one in the roster).
    #[arg(long)]
    relay: Option<String>,
    /// Use the relay only, no direct path.
    #[arg(long)]
    relay_only: bool,
}

impl Net {
    fn options(&self) -> NetOptions {
        NetOptions { relay: self.relay.clone(), relay_only: self.relay_only, ..NetOptions::default() }
    }
}

#[derive(clap::Args, Clone)]
struct Target {
    /// Device name (or the start of its id).
    device: String,
    /// Address to dial instead of the saved ones (repeatable), e.g. 100.64.0.2:47110.
    #[arg(long = "addr")]
    addrs: Vec<String>,
    #[command(flatten)]
    net: Net,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up this device. With --owner it starts a new network and this device is its first member.
    Init {
        #[arg(long)]
        name: String,
        /// host, controller, or host,controller
        #[arg(long, default_value = "host,controller")]
        roles: String,
        /// Start a new network with this device as the first member (it holds the network key).
        #[arg(long, alias = "start-network")]
        owner: bool,
    },
    /// Show this device.
    Id,
    /// Join a network with the invitation code the first device shows.
    Join {
        /// The code (otherhand-join-1:...).
        code: String,
        #[command(flatten)]
        net: Net,
        /// Accept the check words without asking (for scripted tests only).
        #[arg(long)]
        yes: bool,
    },
    /// List the members of the network, with where each was last reached.
    #[command(alias = "devices")]
    Members,
    /// Move a folder made by an older otherhand (one-by-one pairing) aside, so this device can start or join a network.
    RetireOld,
    /// The network key: back it up with a passphrase, or restore it on another member.
    Key {
        #[command(subcommand)]
        action: KeyCmd,
    },
    /// Remove a member (needs the network key). Members learn it from each other.
    Remove { device: String },
    /// Change what a member may do when it controls another (needs the network key).
    SetPerms { device: String, perms: String },
    /// Set the network's relay for every member, or `none` (needs the network key).
    SetRelay { url: String },
    /// Show or change this host's own rules.
    Policy {
        #[arg(long)]
        unattended: Option<bool>,
        #[arg(long)]
        max_perms: Option<String>,
        #[arg(long)]
        inbox: Option<PathBuf>,
        #[arg(long)]
        outbox: Option<PathBuf>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        tailnet_only: Option<bool>,
        #[arg(long)]
        fps: Option<u32>,
    },
    /// Run this device on the network: keep the member list and addresses up to date, show who is
    /// online, and accept sessions from members. Ctrl-C stops it.
    #[command(alias = "host")]
    Node {
        /// auto, x11, windows, mac, test, or none (a member that cannot be controlled)
        #[arg(long, default_value = "auto")]
        platform: String,
        /// Open an invitation now and print its code (needs the network key on this device).
        #[arg(long)]
        invite: bool,
        /// Accept a joining device's check words without asking (for scripted tests only).
        #[arg(long)]
        yes: bool,
        /// Say 127.0.0.1 in this device's address records (tests on one machine only).
        #[arg(long, hide = true)]
        advertise_loopback: bool,
        /// Listen only on these addresses.
        #[arg(long)]
        bind: Vec<String>,
        #[command(flatten)]
        net: Net,
        /// Started by the Windows service in the user's session: ask in a window.
        #[arg(long, hide = true)]
        session_helper: bool,
    },
    /// Open a window on a host's screen and control it.
    View {
        #[command(flatten)]
        target: Target,
        #[arg(long, default_value = "all")]
        perms: String,
        /// Monitor to show first.
        #[arg(long)]
        monitor: Option<u32>,
        /// Close after this many seconds (for tests).
        #[arg(long)]
        seconds: Option<u64>,
    },
    /// Save a picture of a host's screen (.bmp, or PPM for any other name).
    Snapshot {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        monitor: Option<u32>,
        /// After the first picture, wait this long and save the newest one (for tests).
        #[arg(long, hide = true, default_value_t = 0)]
        settle_ms: u64,
    },
    /// Send scripted input: move X Y | click [left|middle|right] | key NAME | type TEXT | scroll DY
    Input {
        #[command(flatten)]
        target: Target,
        #[arg(required = true, num_args = 1..)]
        action: Vec<String>,
    },
    /// Read or set the host's clipboard text: get | set TEXT
    Clip {
        #[command(flatten)]
        target: Target,
        #[arg(required = true, num_args = 1..)]
        action: Vec<String>,
    },
    /// Send a file into the host's inbox.
    Send {
        #[command(flatten)]
        target: Target,
        file: PathBuf,
    },
    /// List the host's outbox.
    Files {
        #[command(flatten)]
        target: Target,
    },
    /// Fetch a file from the host's outbox.
    Fetch {
        #[command(flatten)]
        target: Target,
        name: String,
        #[arg(long, default_value = ".")]
        to: PathBuf,
    },
    /// Show and check this host's session log.
    Audit {
        /// Only check, print the count.
        #[arg(long)]
        verify: bool,
    },
    /// Run the network's relay on a server with a public address. It is a member that cannot be
    /// controlled, so it gets the member list from the network and serves members only.
    Relay {
        /// The invitation code from the first device, the first time (the relay joins as a member).
        #[arg(long)]
        join: Option<String>,
        /// Plain HTTP address (use only on a LAN or tailnet, or behind your own TLS).
        #[arg(long, default_value = "0.0.0.0:80")]
        http: String,
        /// Domain name for a Let's Encrypt certificate (needs port 443 reachable from the internet).
        #[arg(long, conflicts_with_all = ["cert", "key"])]
        domain: Option<String>,
        /// Contact address for Let's Encrypt notices (optional).
        #[arg(long)]
        contact: Option<String>,
        /// Use the real Let's Encrypt (default is its test service).
        #[arg(long)]
        production: bool,
        /// Where to keep the certificate.
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Your own certificate and key (PEM files) instead of Let's Encrypt.
        #[arg(long, requires = "key")]
        cert: Option<PathBuf>,
        #[arg(long, requires = "cert")]
        key: Option<PathBuf>,
        /// HTTPS address.
        #[arg(long, default_value = "0.0.0.0:443")]
        https: String,
        /// UDP address for address discovery (how members learn their public address). Needs TLS.
        #[arg(long, default_value = "0.0.0.0:7842")]
        quic: String,
        /// The member port of this relay (policy port); 0 picks any free one.
        #[arg(long)]
        member_port: Option<u16>,
        /// Name of this relay in the member list.
        #[arg(long, default_value = "relay")]
        name: String,
    },
    /// Check what works on this machine.
    Doctor,
    /// Windows: install | uninstall | start | stop | status the host service,
    /// which reaches the lock screen and UAC prompts. Needs an administrator terminal.
    Service {
        #[arg(value_parser = ["install", "uninstall", "start", "stop", "status", "run"])]
        action: String,
    },
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Write a passphrase-protected backup of the network key (on the device that holds it).
    /// The passphrase comes from OTHERHAND_KEY_PASSPHRASE, or is asked for.
    Backup {
        #[arg(long)]
        out: PathBuf,
    },
    /// Take the network key from a backup, on a device that is already a member.
    Restore {
        file: PathBuf,
    },
}

fn ask(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim(), "y" | "Y" | "yes")
}

/// A folder from the older one-by-one pairing has no network marker.
fn check_not_old(home: &Home) -> Result<()> {
    if home.is_initialised() && !home.is_mesh() {
        bail!("this folder was made by an older otherhand that paired devices one by one. Move it aside (nothing is deleted) with `{APP_NAME} retire-old`, then set up again");
    }
    Ok(())
}

/// The passphrase for a key backup: from OTHERHAND_KEY_PASSPHRASE, or asked for on the terminal.
fn passphrase(prompt: &str) -> Result<String> {
    if let Ok(p) = std::env::var("OTHERHAND_KEY_PASSPHRASE") {
        return Ok(p);
    }
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn short(id: &rd_core::PublicKey) -> String {
    let s = id.to_string();
    format!("{}…{}", &s[..8], &s[s.len() - 4..])
}

async fn open(home: &Home, t: &Target, perms: Perms) -> Result<Session> {
    ctrl::connect(home, &t.device, ConnectOptions::new(t.net.options(), t.addrs.clone(), perms)).await
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = || tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rd_net=info".into());
    match &cli.log_file {
        Some(p) => {
            let f = std::fs::OpenOptions::new().create(true).append(true).open(p).with_context(|| format!("opening {}", p.display()))?;
            tracing_subscriber::fmt().with_env_filter(filter()).with_ansi(false).with_writer(std::sync::Mutex::new(f)).init();
        }
        None => tracing_subscriber::fmt().with_env_filter(filter()).with_writer(std::io::stderr).init(),
    }
    let home = if cli.system { system_home()? } else { Home::locate(cli.home.clone())? };
    match cli.cmd {
        Cmd::Init { name, roles, owner } => {
            let info = DeviceInfo { name, roles: Roles::parse(&roles)? };
            // Lock the system folder before any key is written into it.
            #[cfg(windows)]
            if cli.system {
                winsvc::lock_down(&home.dir)?;
            }
            if owner {
                home.init_owner(&info)?;
                let r = home.roster()?.context("no roster")?;
                println!("Started a new network. {} is its first member and holds the network key.", info.name);
                println!("Network words (every member shows these): {}", rd_core::mesh::network_words(&r.owner));
                println!("Back up the network key now: {APP_NAME} key backup --out <file>");
                println!("Add a device: run `{APP_NAME} node --invite` here, then `{APP_NAME} join <code>` on the new device.");
                println!("While you add or remove members, this first device must be on.");
            } else {
                home.init(&info)?;
                let sys = if cli.system { " --system" } else { "" };
                println!("Set up {}. Next: `{APP_NAME}{sys} join <code>` with a code from a device that is already in the network.", info.name);
            }
            println!("Device id: {}", home.device_key()?.public());
            println!("Config folder: {}", home.dir.display());
        }
        Cmd::Id => {
            let info = home.info()?;
            println!("name:    {}", info.name);
            println!("roles:   {}", info.roles.describe());
            println!("id:      {}", home.device_key()?.public());
            println!("network key here: {}", if home.has_owner_key() { "yes (this device approves joins and removals)" } else { "no" });
            match home.roster()? {
                Some(r) => {
                    println!("network: {} (version {}, {} members)", rd_core::mesh::network_words(&r.owner), r.version, r.devices.len());
                    if let Some(u) = &r.relay {
                        println!("relay:   {u}");
                    }
                }
                None => println!("network: none yet (start one with init --owner, or join one)"),
            }
            println!("folder:  {}", home.dir.display());
        }
        Cmd::Join { code, net, yes } => {
            check_not_old(&home)?;
            let code = JoinCode::decode(&code)?;
            let j = join::join(&home, &net.options(), &code, |check| {
                println!("Check words: {check}");
                println!("The first device shows the same four words now. Compare the two screens.");
                yes || ask("Do these words match the ones on the first device?")
            })
            .await?;
            println!(
                "Joined the network {} as {}. Added by {}. Roster version {}.",
                rd_core::mesh::network_words(&j.owner),
                j.name,
                j.inviter_name,
                j.roster_version
            );
            println!("Run `{APP_NAME} node` to be reachable, and `{APP_NAME} members` to see the others.");
        }
        Cmd::Members => {
            let r = home.roster()?.context("no network yet: start one with init --owner or join one")?;
            println!(
                "Network {} (roster version {}){}",
                rd_core::mesh::network_words(&r.owner),
                r.version,
                r.relay.as_ref().map(|u| format!(", relay {u}")).unwrap_or_default()
            );
            let me = home.device_key()?.public();
            let records = home.records();
            for d in &r.devices {
                let rec = records.iter().find(|x| x.id == d.id);
                let known = match rec {
                    Some(x) => {
                        let tail = x.addrs.iter().filter(|a| a.parse::<std::net::SocketAddr>().is_ok_and(|s| rd_core::mesh::is_tailscale(&s.ip()))).count();
                        format!("{} addresses known ({} Tailscale)", x.addrs.len(), tail)
                    }
                    None => "no address known yet".into(),
                };
                println!(
                    "  {:<16} {:<16} {}  may: {}  [{}]{}",
                    d.name,
                    d.roles.describe(),
                    short(&d.id),
                    d.perms.describe(),
                    known,
                    if d.id == me { "  (this device)" } else { "" }
                );
            }
            println!("Who is online right now is shown by `{APP_NAME} node` (and by the app).");
        }
        Cmd::Key { action } => match action {
            KeyCmd::Backup { out } => {
                ensure!(home.has_owner_key(), "this device does not hold the network key");
                let pass = passphrase("Passphrase for the backup (at least 12 characters): ")?;
                let text = rd_core::keybackup::seal(&home.owner_key()?, &pass)?;
                std::fs::write(&out, format!("{text}\n")).with_context(|| format!("writing {}", out.display()))?;
                println!("Wrote the backup to {}.", out.display());
                println!("Keep the file and the passphrase apart, and offline. Anyone with both can approve devices into your network.");
            }
            KeyCmd::Restore { file } => {
                let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
                let pass = passphrase("Passphrase of the backup: ")?;
                let key = rd_core::keybackup::open(&text, &pass)?;
                home.restore_owner_key(&key)?;
                println!("This device now holds the network key. Use it from one device at a time.");
                println!("If the old key holder is lost, remove it: {APP_NAME} remove <name>");
            }
        },
        Cmd::RetireOld => {
            ensure!(home.is_initialised(), "nothing here");
            ensure!(!home.is_mesh(), "this folder is already made for the network");
            let to = home.retire()?;
            println!("Moved the old folder to {} (not deleted). Set up again with `{APP_NAME} init`.", to.display());
        }
        Cmd::Remove { device } => {
            ensure!(home.has_owner_key(), "only the device that holds the network key can remove members");
            let r = home.roster()?.context("no roster")?;
            let id = r.find(&device).context("no such member")?.id;
            ensure!(id != home.device_key()?.public(), "this device holds the network key and cannot remove itself");
            let (name, v) = rd_net::mesh::remove_member(&home, &id)?;
            println!("Removed {name}. Roster version {v}. The other members learn it from each other as soon as they meet; a member that is offline learns when it is next online.");
        }
        Cmd::SetPerms { device, perms } => {
            ensure!(home.has_owner_key(), "only the device that holds the network key can change this");
            let r = home.roster()?.context("no roster")?;
            let d = r.find(&device).context("no such member")?.clone();
            let p = Perms::parse_list(&perms)?;
            let v = rd_net::mesh::set_member_perms(&home, &d.id, p)?;
            println!("{} may now: {}. Roster version {v}.", d.name, p.describe());
        }
        Cmd::SetRelay { url } => {
            ensure!(home.has_owner_key(), "only the device that holds the network key can change the relay");
            let u = if url == "none" {
                None
            } else {
                endpoint::parse_relay(&url)?;
                Some(url)
            };
            let v = rd_net::mesh::set_relay(&home, u.clone())?;
            println!("Relay set to {u:?}. Roster version {v}. Members pick it up the next time they sync and restart their node.");
        }
        Cmd::Policy { unattended, max_perms, inbox, outbox, port, tailnet_only, fps } => {
            let mut p = home.policy()?;
            let mut changed = false;
            if let Some(v) = unattended { p.unattended = v; changed = true; }
            if let Some(v) = max_perms { p.max_perms = Perms::parse_list(&v)?; changed = true; }
            if let Some(v) = inbox { std::fs::create_dir_all(&v)?; p.inbox = v; changed = true; }
            if let Some(v) = outbox { std::fs::create_dir_all(&v)?; p.outbox = v; changed = true; }
            if let Some(v) = port { p.port = v; changed = true; }
            if let Some(v) = tailnet_only { p.tailnet_only = v; changed = true; }
            if let Some(v) = fps { p.max_fps = v.clamp(1, 60); changed = true; }
            if changed {
                home.save_policy(&p)?;
            }
            println!("unattended:   {}", p.unattended);
            println!("max perms:    {}", p.max_perms.describe());
            println!("inbox:        {}", p.inbox.display());
            println!("outbox:       {}", p.outbox.display());
            println!("port:         {}", p.port);
            println!("tailnet only: {}", p.tailnet_only);
            println!("max fps:      {}", p.max_fps);
        }
        Cmd::Node { platform, invite, yes, advertise_loopback, bind, net, session_helper } => {
            check_not_old(&home)?;
            let factory: Option<host::PlatformFactory> = if platform == "none" {
                println!("Screen: none (this member keeps the network up and takes joins, but cannot be controlled)");
                None
            } else {
                let kind: rd_platform::Kind = platform.parse()?;
                // Open once now so problems show at start, not at the first session.
                let probe = rd_platform::open(kind)?;
                println!("Screen: {}", probe.description);
                drop(probe);
                let f: host::PlatformFactory = Arc::new(move || rd_platform::open(kind));
                Some(f)
            };
            let mut opts = net.options();
            opts.advertise_loopback = advertise_loopback;
            for b in bind {
                opts.bind.push(b.parse().with_context(|| format!("bad --bind {b}"))?);
            }
            let approver: host::Approver = if session_helper {
                helper_approver()?
            } else {
                Arc::new(|name, perms| ask(&format!("Allow {name} to connect with {}?", perms.describe())))
            };
            let mesh = rd_net::mesh::Mesh::new();
            let (tx, rx) = std::sync::mpsc::channel();
            mesh.set_events(tx);
            mesh.set_join_confirm(Arc::new(move |check, name, roles| {
                println!("\nA device wants to join: {name} ({}).", roles.describe());
                println!("Check words: {check}");
                println!("The new device shows the same four words now. Compare the two screens.");
                yes || ask("Do these words match the ones on the new device?")
            }));
            std::thread::spawn(move || {
                while let Ok(ev) = rx.recv() {
                    match ev {
                        rd_net::mesh::NodeEvent::RosterChanged => println!("The member list changed."),
                        rd_net::mesh::NodeEvent::MemberJoined(n) => println!("{n} joined the network."),
                        rd_net::mesh::NodeEvent::JoinFailed(why) => println!("A join did not work: {why}"),
                    }
                }
            });
            let mut running = host::start(
                Home { dir: home.dir.clone() },
                HostOptions { net: opts.clone(), platform: factory, approver: Some(approver), mesh: mesh.clone() },
            )
            .await?;
            let me = home.device_key()?.public();
            println!("On the network as {} ({}).", home.info()?.name, short(&me));
            println!("Listening on: {}", running.addrs.join(", "));
            println!("Audit log: {}", home.audit_path().display());
            // With --invite a code is always open: when one is used up or expires, the next one is
            // printed. (One at a time; each works once, for ten minutes.)
            let inviter = invite.then(|| {
                let (home2, mesh2, ep, net2, relay) = (Home { dir: home.dir.clone() }, mesh.clone(), running.endpoint.clone(), opts.clone(), running.relay.clone());
                tokio::spawn(async move {
                    loop {
                        if mesh2.invite_left().is_none() {
                            let addrs = endpoint::local_addrs(&ep, &net2).await;
                            match mesh2.open_invite(&home2, me, &addrs, relay.clone()) {
                                Ok(code) => {
                                    println!("\nInvitation code (one use, 10 minutes; read it from this screen, send it only to the person adding the device):\n\n{}\n", code.encode());
                                    println!("On the new device: {APP_NAME} join <code>");
                                }
                                Err(e) => {
                                    println!("Cannot invite from this device: {e:#}");
                                    return;
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                })
            });
            // Show who is online as it changes.
            let watch_home = Home { dir: home.dir.clone() };
            let watch_mesh = mesh.clone();
            let watcher = tokio::spawn(async move {
                let mut last: std::collections::HashMap<rd_core::PublicKey, String> = Default::default();
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let Ok(Some(r)) = watch_home.roster() else { continue };
                    for d in &r.devices {
                        let Some(p) = watch_mesh.presence(&d.id) else { continue };
                        let now = if p.online {
                            format!("online via {}", p.via.label())
                        } else if p.refused {
                            "refuses us (maybe removed from the network)".to_string()
                        } else {
                            format!("offline ({})", p.note)
                        };
                        if last.get(&d.id) != Some(&now) {
                            println!("  {}: {now}", d.name);
                            last.insert(d.id, now);
                        }
                    }
                }
            });
            tokio::select! {
                _ = tokio::signal::ctrl_c() => println!("Stopping."),
                _ = &mut running.task => {}
            }
            watcher.abort();
            if let Some(t) = inviter {
                t.abort();
            }
            running.stop().await;
        }
        Cmd::View { target, perms, monitor, seconds } => view(&home, &target, Perms::parse_list(&perms)?, monitor, seconds).await?,
        Cmd::Snapshot { target, out, monitor, settle_ms } => {
            let mut s = open(&home, &target, Perms::VIEW).await?;
            let r = async {
                if let Some(m) = monitor {
                    s.send(&C2H::SelectMonitor { index: m }).await?;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    s.canvas.lock().unwrap().ready = false;
                }
                let mut pic = s.wait_for_picture(Duration::from_secs(15)).await?;
                if settle_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(settle_ms)).await;
                    pic = s.canvas.lock().unwrap().clone();
                }
                let bmp = out.extension().is_some_and(|e| e.eq_ignore_ascii_case("bmp"));
                std::fs::write(&out, if bmp { pic.to_bmp() } else { pic.to_ppm() })?;
                println!("Saved {}x{} picture of {} to {}", pic.width, pic.height, s.host_name, out.display());
                anyhow::Ok(())
            }
            .await;
            s.close().await;
            r?;
        }
        Cmd::Input { target, action } => {
            let s = open(&home, &target, Perms::INPUT).await?;
            let r = async {
                ensure!(s.granted.contains(Perms::INPUT), "this session may not send input");
                let a: Vec<&str> = action.iter().map(String::as_str).collect();
                let msgs: Vec<C2H> = match a.as_slice() {
                    ["move", x, y] => vec![C2H::PointerMove { x: x.parse()?, y: y.parse()? }],
                    ["click"] | ["click", "left"] => click(Button::Left),
                    ["click", "middle"] => click(Button::Middle),
                    ["click", "right"] => click(Button::Right),
                    ["key", name] => {
                        let k = rd_platform::keys::named(name).with_context(|| format!("unknown key {name}"))?;
                        vec![C2H::Key { keysym: k, down: true }, C2H::Key { keysym: k, down: false }]
                    }
                    ["type", rest @ ..] => vec![C2H::TypeText { text: rest.join(" ") }],
                    ["scroll", dy] => vec![C2H::Scroll { dx: 0, dy: dy.parse()? }],
                    _ => bail!("actions: move X Y | click [left|middle|right] | key NAME | type TEXT | scroll DY"),
                };
                for m in &msgs {
                    s.send(m).await?;
                }
                // Wait briefly so a refusal or error can come back.
                if let Ok(ev) = s.next_event(Duration::from_millis(500)).await {
                    match ev {
                        H2C::Failed { what, reason } => bail!("{what}: {reason}"),
                        H2C::Closing { reason } => bail!("{reason}"),
                        _ => {}
                    }
                }
                println!("Sent {} input event(s) to {}.", msgs.len(), s.host_name);
                anyhow::Ok(())
            }
            .await;
            s.close().await;
            r?;
        }
        Cmd::Clip { target, action } => {
            let s = open(&home, &target, Perms::CLIPBOARD_TEXT).await?;
            let r = async {
                match action.first().map(String::as_str) {
                    Some("get") => println!("{}", s.clipboard_get().await?),
                    Some("set") => {
                        s.send(&C2H::ClipboardSet { text: action[1..].join(" ") }).await?;
                        // Read it back to confirm.
                        let now = s.clipboard_get().await?;
                        println!("Clipboard on {} set ({} characters).", s.host_name, now.chars().count());
                    }
                    _ => bail!("use: clip DEVICE get | clip DEVICE set TEXT"),
                }
                anyhow::Ok(())
            }
            .await;
            s.close().await;
            r?;
        }
        Cmd::Send { target, file } => {
            let s = open(&home, &target, Perms::FILES_TO_HOST).await?;
            let r = s.send_file(&file).await;
            if let Ok((name, size)) = &r {
                println!("Sent {} bytes; stored on {} as {name}.", size, s.host_name);
            }
            s.close().await;
            r?;
        }
        Cmd::Files { target } => {
            let s = open(&home, &target, Perms::FILES_FROM_HOST).await?;
            let r = s.list_files().await;
            for (n, size) in r.iter().flatten() {
                println!("{size:>12}  {n}");
            }
            s.close().await;
            r?;
        }
        Cmd::Fetch { target, name, to } => {
            let s = open(&home, &target, Perms::FILES_FROM_HOST).await?;
            let r = s.get_file(&name, &to).await;
            if let Ok(p) = &r {
                println!("Saved {}", p.display());
            }
            s.close().await;
            r?;
        }
        Cmd::Audit { verify } => {
            let id = home.device_key()?.public();
            if !home.audit_path().exists() {
                println!("No audit log on this device yet: a device writes one when it hosts a session or waits to be paired.");
                return Ok(());
            }
            let entries = audit::verify(&home.audit_path(), &id)?;
            if verify {
                println!("Audit log OK: {} entries, chain and signatures verified.", entries.len());
            } else {
                for e in &entries {
                    println!("{:>5} {} {}", e.seq, e.ts_ms, serde_json_line(&e.event));
                }
                println!("({} entries, verified)", entries.len());
            }
        }
        Cmd::Relay { join, http, domain, contact, production, cache, cert, key, https, quic, member_port, name } => {
            if !home.is_initialised() {
                home.init(&DeviceInfo { name, roles: Roles { host: false, controller: false } })?;
            }
            if home.roster()?.is_none() {
                let code = join.context("this relay is not in a network yet: give --join <code> from the first device (run `node --invite` there)")?;
                let code = JoinCode::decode(&code)?;
                let j = join::join(&home, &NetOptions::default(), &code, |check| {
                    println!("Check words: {check}");
                    println!("The first device shows the same four words now. Compare the two screens.");
                    ask("Do these words match the ones on the first device?")
                })
                .await?;
                println!("This relay joined the network {} (added by {}).", rd_core::mesh::network_words(&j.owner), j.inviter_name);
            }
            if let Some(p) = member_port {
                let mut pol = home.policy()?;
                pol.port = p;
                home.save_policy(&pol)?;
            }
            let tls = match (&domain, &cert, &key) {
                (Some(d), _, _) => rd_net::relay::Tls::LetsEncrypt {
                    domain: d.clone(),
                    contact,
                    production,
                    cache: cache.unwrap_or_else(|| home.dir.join("acme")),
                    https_bind: https.parse().context("bad --https")?,
                },
                (None, Some(c), Some(k)) => rd_net::relay::Tls::Files { cert: c.clone(), key: k.clone(), https_bind: https.parse().context("bad --https")? },
                _ => rd_net::relay::Tls::None,
            };
            let quic_bind = if matches!(tls, rd_net::relay::Tls::None) { None } else { Some(quic.parse().context("bad --quic")?) };
            // The relay is a member of the network that cannot be controlled.
            let node = host::start(
                Home { dir: home.dir.clone() },
                HostOptions { net: NetOptions::default(), platform: None, approver: None, mesh: rd_net::mesh::Mesh::new() },
            )
            .await?;
            let r = rd_net::relay::start_with(&home, rd_net::relay::RelayOptions { http_bind: http.parse().context("bad --http")?, tls, quic_bind }).await?;
            println!("Relay running at {} for the members of this network. It is a member itself (it cannot be controlled).", r.url);
            println!("Member port (UDP): {}", node.addrs.join(", "));
            println!("Now, on the first device: {APP_NAME} set-relay {}", r.url);
            tokio::signal::ctrl_c().await?;
            r.server.shutdown().await.ok();
            node.stop().await;
        }
        Cmd::Doctor => doctor(),
        Cmd::Service { action } => service(&action)?,
    }
    Ok(())
}

#[cfg(windows)]
fn system_home() -> Result<Home> {
    Ok(Home { dir: winsvc::system_home() })
}

#[cfg(not(windows))]
fn system_home() -> Result<Home> {
    bail!("--system is for Windows; on Linux run the host as your own user (see README)")
}

#[cfg(windows)]
fn helper_approver() -> Result<host::Approver> {
    Ok(Arc::new(|name, perms| {
        rd_platform::win::ask_dialog(
            &format!("{APP_NAME}: someone wants to connect"),
            &format!("Allow {name} to connect to this computer with: {}?", perms.describe()),
        )
    }))
}

#[cfg(not(windows))]
fn helper_approver() -> Result<host::Approver> {
    bail!("--session-helper is started by the Windows service only")
}

#[cfg(windows)]
fn service(action: &str) -> Result<()> {
    match action {
        "install" => winsvc::install(),
        "uninstall" => winsvc::uninstall(),
        "run" => winsvc::run_dispatcher(),
        a => winsvc::control(a),
    }
}

#[cfg(not(windows))]
fn service(_action: &str) -> Result<()> {
    bail!("the service is for Windows; on Linux start `{APP_NAME} host` from your session (see README)")
}

fn serde_json_line(e: &audit::Event) -> String {
    format!("{e:?}")
}

fn click(b: Button) -> Vec<C2H> {
    vec![C2H::PointerButton { button: b, down: true }, C2H::PointerButton { button: b, down: false }]
}

fn doctor() {
    println!("{APP_NAME} {} (milestone 2)", env!("CARGO_PKG_VERSION"));
    match rd_platform::open(rd_platform::Kind::Auto) {
        Ok(p) => println!("screen and input: ok ({})", p.description),
        Err(e) => println!("screen and input: not available: {e:#}"),
    }
    match rd_platform::pointer_position() {
        Ok((x, y)) => println!("pointer: {x} {y}"),
        Err(e) => println!("pointer: unknown ({e:#})"),
    }
    match endpoint::tailscale_ipv4() {
        Some(ip) => println!("tailscale: {ip}"),
        None => println!("tailscale: not found"),
    }
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
async fn view(home: &Home, t: &Target, perms: Perms, monitor: Option<u32>, seconds: Option<u64>) -> Result<()> {
    let mut s = open(home, t, perms | Perms::VIEW).await?;
    let r = view_loop(&mut s, monitor, seconds).await;
    s.close().await;
    r
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
async fn view_loop(s: &mut Session, monitor: Option<u32>, seconds: Option<u64>) -> Result<()> {
    use rd_platform::ViewerEvent;
    use rd_platform::viewer::Viewer;
    if let Some(m) = monitor {
        s.send(&C2H::SelectMonitor { index: m }).await?;
    }
    let first = s.wait_for_picture(Duration::from_secs(15)).await?;
    let mut viewer = Viewer::open(&format!("{} - {APP_NAME}", s.host_name), first.width, first.height)?;
    println!("Viewing {} ({}). Close the window to end the session.", s.host_name, s.granted.describe());
    let can_input = s.granted.contains(Perms::INPUT);
    let deadline = seconds.map(|x| tokio::time::Instant::now() + Duration::from_secs(x));
    let mut shown = 0u64;
    'outer: loop {
        let seq = *s.frames.borrow();
        if seq != shown {
            let c = s.canvas.lock().unwrap().clone();
            viewer.present(c.width, c.height, &c.bgra)?;
            shown = seq;
        }
        let mut last_motion = None;
        for ev in viewer.poll()? {
            let msg = match ev {
                ViewerEvent::Close => break 'outer,
                ViewerEvent::Motion(x, y) => {
                    last_motion = Some((x, y));
                    continue;
                }
                ViewerEvent::Button(b, down) => C2H::PointerButton { button: b, down },
                ViewerEvent::Scroll(dx, dy) => C2H::Scroll { dx, dy },
                ViewerEvent::Key(k, down) => C2H::Key { keysym: k, down },
            };
            if can_input {
                if let Some((x, y)) = last_motion.take() {
                    s.send(&C2H::PointerMove { x, y }).await?;
                }
                s.send(&msg).await?;
            }
        }
        if can_input && let Some((x, y)) = last_motion {
            s.send(&C2H::PointerMove { x, y }).await?;
        }
        if let Ok(ev) = s.next_event(Duration::from_millis(1)).await {
            match ev {
                H2C::Closing { reason } => bail!("host ended the session: {reason}"),
                H2C::Failed { what, reason } => eprintln!("{what}: {reason}"),
                _ => {}
            }
        }
        if s.conn.close_reason().is_some() {
            println!("The connection closed.");
            break;
        }
        if deadline.is_some_and(|d| tokio::time::Instant::now() >= d) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    Ok(())
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
async fn view(_home: &Home, _t: &Target, _perms: Perms, _monitor: Option<u32>, _seconds: Option<u64>) -> Result<()> {
    if cfg!(target_os = "macos") {
        bail!("view is not on macOS yet (milestone 3): the viewer window is built for Linux (X11) and Windows. On this Mac use `snapshot`, `input`, `clip`, `send` and `fetch`")
    }
    bail!("the viewer window is built for Linux (X11) and Windows so far; use `snapshot` here")
}
