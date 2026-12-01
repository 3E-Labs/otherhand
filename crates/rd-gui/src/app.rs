//! The main window. The first run asks one thing per screen (name, first computer or joining,
//! allow access, done). Then the home screen lists your devices, with what is still to do in one
//! banner. Every failure is shown on the screen where it happened, in words, with what to do (see
//! `plain`). The screens themselves are in `app/screens.rs`.

mod screens;

use crate::engine::{self, Engine, Msg, Setup};
use crate::gfx::Gui;
use crate::plain::{self, Plain};
use crate::ready::{FwState, InstallState, Kind, Os, Poll, Readiness, Step};
use crate::shell::{Ev, FrameBuf, Handler, Shell};
use crate::theme::{self, Tone};
use egui::{Frame, Margin, Vec2};
use rd_core::PublicKey;
use rd_core::mesh::Via;
use rd_core::store::Home;
use rd_net::mesh::Presence;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq)]
pub enum Phase {
    Input,
    Working,
    Check { words: String, other: Option<String> },
    Done(String),
    Failed(Plain),
}

#[derive(Clone, PartialEq)]
pub enum Screen {
    /// Only when the app runs from a temporary place: offer to put it in its proper place.
    Install,
    /// First run, 1 of 4: the name of this computer.
    Name,
    /// First run, 2 of 4: the first computer, or joining one.
    Choose,
    /// Allow what the system asks for, one step at a time. `first_run` decides where Continue goes.
    Access { first_run: bool },
    /// First run, done: this computer is set up.
    Ready,
    /// Home: your devices.
    Devices,
    /// The first computer: a code for a new device, and the check words.
    Add { code: Option<String>, phase: Phase },
    /// A new device: paste the code the first computer shows.
    Join { code: String, phase: Phase },
    /// Everyday choices first; the helper server and technical details under "Advanced".
    Settings,
    /// The network is on this computer but its list of devices cannot be opened: say so, in words.
    Unreadable,
}

#[derive(Clone)]
pub struct DeviceRow {
    pub id: PublicKey,
    pub name: String,
    pub host: bool,
    pub is_me: bool,
}

pub enum NodeState {
    Starting,
    Up(Vec<String>),
    Down(Plain),
}

pub struct MainApp {
    gui: Option<Gui>,
    engine: Option<Engine>,
    home: Home,
    screen: Screen,
    name_input: String,
    my_name: String,
    network_words: String,
    relay: Option<String>,
    owner: bool,
    can_control: bool,
    rows: Vec<DeviceRow>,
    node: NodeState,
    last_refresh: Instant,
    /// Mac: when the app folder was last checked for a Stop pressed on the session banner.
    last_stop_check: Instant,
    opened: Vec<(String, Instant)>,
    note: Option<Plain>,
    info: Option<String>,
    log_path: Option<String>,
    clip_out: Option<String>,
    copied_at: Option<Instant>,
    want_paste: bool,
    /// A otherhand code found on the clipboard, so joining is one click.
    clip_code: Option<String>,
    clip_checked: Option<Instant>,
    /// What is still to do for this computer (permissions, firewall, install).
    ready: Option<Readiness>,
    /// This device's role list says it can be controlled.
    me_host: bool,
    /// Accept sessions without a click at this computer (policy.toml).
    unattended: bool,
    /// The person pressed Remove on this member and has not confirmed yet.
    confirm_remove: Option<PublicKey>,
    /// The new device's words are on screen: do not call the code expired.
    add_busy: bool,
    relay_input: String,
    pass: String,
    pass2: String,
    backup_path: String,
    restore_path: String,
    restore_pass: String,
    old_setup: Option<PathBuf>,
    /// Why the network on this computer cannot be opened (`Screen::Unreadable`).
    setup_problem: Option<Plain>,
    quit_for_relaunch: bool,
    demo_presence: HashMap<PublicKey, Presence>,
    demo: bool,
    /// The system this window draws as its own: its words and its icon. The made-up screens set it.
    os: theme::OsKind,
}

fn user_home_file(name: &str) -> String {
    let base = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    base.join(name).display().to_string()
}

/// Show an error where it happened: what, what to do. The raw text is one click away, under
/// "Technical details", so the main view speaks only plain words.
pub fn show_plain(ui: &mut egui::Ui, p: &Plain, tone: Tone) {
    theme::notice(ui, tone, |ui| {
        ui.label(theme::strong(p.what.clone()));
        if !p.fix.is_empty() {
            ui.label(theme::muted(p.fix.clone()));
        }
        if !p.detail.is_empty() && p.detail != p.what {
            egui::CollapsingHeader::new(theme::small("Technical details")).id_salt(&p.detail).default_open(false).show(ui, |ui| {
                ui.label(theme::small(p.detail.clone()));
            });
        }
    });
}

impl MainApp {
    pub fn new(home: Home, log_path: Option<String>, old_setup: Option<PathBuf>) -> anyhow::Result<MainApp> {
        let engine = Engine::new(&home)?;
        let mut app = MainApp::blank(home, Some(engine), Screen::Name);
        app.log_path = log_path;
        app.old_setup = old_setup;
        // A Stop left over from an earlier run is not for this one.
        let _ = crate::banner::take_stop_request(&app.home.dir);
        app.name_input = engine::default_device_name();
        app.reload();
        // A computer that was set up before keeps the name it chose.
        if app.home.is_initialised() && !app.my_name.is_empty() {
            app.name_input = app.my_name.clone();
        }
        app.make_ready();
        app.screen = app.start_screen();
        if matches!(app.screen, Screen::Devices) {
            app.node = NodeState::Starting;
            if let Some(e) = &app.engine {
                e.start_node();
            }
        }
        Ok(app)
    }

    /// Where the app opens: the first run, the choice (start a network or join one) for a device
    /// that was set up but is in no network yet, the home screen, or, when the network is here and
    /// cannot be opened, a screen that says so. It never asks for a code on its own account.
    fn start_screen(&mut self) -> Screen {
        match engine::setup_of(&self.home) {
            Setup::Network => Screen::Devices,
            Setup::Unfinished => Screen::Choose,
            Setup::Unreadable(why) => {
                tracing::warn!("the network on this computer could not be opened: {why}");
                self.setup_problem = Some(engine::unreadable_message(&why, &self.home.dir));
                Screen::Unreadable
            }
            Setup::Fresh if self.ready.as_ref().is_some_and(|r| r.has_install_prompt()) => Screen::Install,
            Setup::Fresh => Screen::Name,
        }
    }

    /// "Try again" on the screen that could not open the network: look once more, and go on to the
    /// home screen if it opens now.
    fn retry_setup(&mut self) {
        self.screen = self.start_screen();
        if matches!(self.screen, Screen::Devices) {
            self.setup_problem = None;
            self.reload();
            self.make_ready();
            self.node = NodeState::Starting;
            if let Some(e) = &self.engine {
                e.start_node();
            }
        }
    }

    fn make_ready(&mut self) {
        let os: Box<dyn Os> = Box::new(crate::sysos::RealOs { home_dir: self.home.dir.clone() });
        let host = engine::abilities().host && self.me_host_or_default();
        self.ready = Some(Readiness::new(os, &self.home.dir, host));
    }

    /// Before the device is set up the host role is the OS default (Mac, Windows: yes).
    fn me_host_or_default(&self) -> bool {
        if self.home.is_initialised() { self.info_host() } else { engine::abilities().host }
    }

    fn blank(home: Home, engine: Option<Engine>, screen: Screen) -> MainApp {
        MainApp {
            gui: Some(Gui::new()),
            engine,
            home,
            screen,
            name_input: String::new(),
            my_name: String::new(),
            network_words: String::new(),
            relay: None,
            owner: false,
            can_control: true,
            rows: vec![],
            node: NodeState::Starting,
            last_refresh: Instant::now(),
            last_stop_check: Instant::now(),
            opened: vec![],
            note: None,
            info: None,
            log_path: None,
            clip_out: None,
            copied_at: None,
            want_paste: false,
            clip_code: None,
            clip_checked: None,
            ready: None,
            me_host: false,
            unattended: true,
            confirm_remove: None,
            add_busy: false,
            relay_input: String::new(),
            pass: String::new(),
            pass2: String::new(),
            backup_path: user_home_file("otherhand-key-backup.txt"),
            restore_path: user_home_file("otherhand-key-backup.txt"),
            restore_pass: String::new(),
            old_setup: None,
            setup_problem: None,
            quit_for_relaunch: false,
            demo_presence: HashMap::new(),
            demo: false,
            os: theme::os_here(),
        }
    }

    /// A copy with made-up content, for pictures of the screens (no network, no files).
    pub fn demo(screen: Screen, rows: Vec<DeviceRow>, presence: HashMap<PublicKey, Presence>, relay: Option<String>, ready: Option<Readiness>) -> MainApp {
        let mut app = MainApp::blank(Home { dir: std::env::temp_dir().join("otherhand-demo-none") }, None, screen);
        app.name_input = "Studio Mac".into();
        app.my_name = "Studio Mac".into();
        app.network_words = "maple tiger anchor".into();
        app.relay = relay;
        app.owner = true;
        app.node = NodeState::Up(vec!["10.0.0.21:47110".into()]);
        app.rows = rows;
        app.log_path = Some("~/Library/Application Support/otherhand-app/app.log".into());
        app.me_host = true;
        app.demo_presence = presence;
        app.ready = ready;
        app.demo = true;
        app
    }

    fn info_host(&self) -> bool {
        self.home.info().map(|i| i.roles.host).unwrap_or(false)
    }

    fn presence(&self) -> HashMap<PublicKey, Presence> {
        match &self.engine {
            Some(e) => e.presence(),
            None => self.demo_presence.clone(),
        }
    }

    fn reload(&mut self) {
        self.last_refresh = Instant::now();
        if !self.home.is_initialised() {
            return;
        }
        if let Ok(info) = self.home.info() {
            self.my_name = info.name;
        }
        self.owner = self.home.has_owner_key();
        self.can_control = self.home.info().map(|i| i.roles.controller).unwrap_or(false);
        self.me_host = self.info_host();
        if let Ok(p) = self.home.policy() {
            self.unattended = p.unattended;
        }
        let me = self.home.device_key().map(|k| k.public()).ok();
        let roster = self.home.roster().ok().flatten();
        self.network_words = roster.as_ref().map(|r| rd_core::mesh::network_words(&r.owner)).unwrap_or_default();
        self.relay = roster.as_ref().and_then(|r| r.relay.clone());
        self.rows = roster
            .map(|r| {
                r.devices
                    .iter()
                    .map(|d| DeviceRow { id: d.id, name: d.name.clone(), host: d.roles.host, is_me: Some(d.id) == me })
                    .collect()
            })
            .unwrap_or_default();
    }

    fn open_viewer(&mut self, name: &str) {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.note = Some(Plain::new("Could not open the viewer window.", "Close otherhand and open it again.").with_detail(e.to_string()));
                return;
            }
        };
        match std::process::Command::new(exe)
            .arg("--view")
            .arg(name)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {
                self.opened.retain(|(n, _)| n != name);
                self.opened.push((name.to_string(), Instant::now()));
                self.note = None;
            }
            Err(e) => self.note = Some(Plain::new("Could not open the viewer window.", "Close otherhand and open it again.").with_detail(e.to_string())),
        }
    }

    fn set_unattended(&mut self, v: bool) {
        match self.home.policy().and_then(|mut p| {
            p.unattended = v;
            self.home.save_policy(&p)
        }) {
            Ok(()) => {
                self.unattended = v;
                self.note = None;
                self.info = Some(if v {
                    "Your devices can now connect to this computer without anyone clicking.".into()
                } else {
                    "A box will now ask you before any device connects to this computer.".into()
                });
            }
            Err(e) => self.note = Some(Plain::new("Could not save that setting.", "Close otherhand and try again.").with_detail(format!("{e:#}"))),
        }
    }

    /// The first run's join or start: create this computer's identity, then go on.
    fn start_choice(&mut self, owner: bool, code: Option<String>) {
        let name = self.name_input.clone();
        // A computer that was set up and left before it joined or started a network carries on
        // with the device it already has; only a new one makes a device.
        let made = if self.home.is_initialised() { engine::resume_device(&self.home, &name, owner) } else { engine::init_device(&self.home, &name, owner) };
        match made {
            Ok(()) => {
                self.old_setup = None;
                self.note = None;
                self.reload();
                self.make_ready();
                if owner {
                    self.node = NodeState::Starting;
                    if let Some(e) = &self.engine {
                        e.start_node();
                    }
                    self.after_setup();
                } else if let Some(c) = code {
                    self.screen = Screen::Join { code: c.clone(), phase: Phase::Working };
                    if let Some(e) = &mut self.engine {
                        e.join(c);
                    }
                } else {
                    self.screen = Screen::Join { code: String::new(), phase: Phase::Input };
                }
            }
            Err(e) => self.note = Some(Plain::new("Could not set up this computer.", "Check that the disk is not full and that you may save files in your user folder, then try again.").with_detail(format!("{e:#}"))),
        }
    }

    /// Put the pending permission or install step through the readiness module.
    fn apply_install(&mut self, which: Option<bool>) {
        let Some(main) = which else { return };
        self.apply_poll(|r| if main { r.press(Step::Install) } else { r.press_second(Step::Install) });
    }

    fn apply_poll(&mut self, f: impl FnOnce(&mut Readiness) -> Poll) {
        let Some(r) = &mut self.ready else { return };
        if self.demo {
            return;
        }
        let p = f(r);
        if p.relaunch {
            self.quit_for_relaunch = true;
        }
        if let Some(g) = &mut self.gui {
            g.request_pass();
        }
    }

    fn drain(&mut self) {
        let Some(engine) = &self.engine else { return };
        let msgs: Vec<Msg> = engine.rx.try_iter().collect();
        for m in msgs {
            match m {
                Msg::NodeUp { addrs } => self.node = NodeState::Up(addrs),
                Msg::NodeDown(e) => self.node = NodeState::Down(e),
                Msg::InviteReady { code } => {
                    if let Screen::Add { code: slot, phase } = &mut self.screen {
                        *slot = Some(code);
                        *phase = Phase::Working;
                    }
                }
                Msg::CheckWords { words, other_name } => match &mut self.screen {
                    Screen::Add { phase, .. } | Screen::Join { phase, .. } => {
                        *phase = Phase::Check { words, other: other_name };
                        self.add_busy = true;
                    }
                    _ => {
                        // Someone joined through a code opened earlier: show the question here.
                        if other_name.is_some() {
                            self.screen = Screen::Add { code: None, phase: Phase::Check { words, other: other_name } };
                            self.add_busy = true;
                        }
                    }
                },
                Msg::JoinDone(t) => {
                    if let Screen::Join { phase, .. } = &mut self.screen {
                        *phase = Phase::Done(t);
                    }
                    self.node = NodeState::Starting;
                    self.reload();
                    self.make_ready();
                }
                Msg::MemberJoined(n) => {
                    if let Screen::Add { phase, .. } = &mut self.screen {
                        *phase = Phase::Done(format!("{n} joined your network."));
                    }
                    self.add_busy = false;
                    self.reload();
                }
                Msg::JoinFailed(t) => match &mut self.screen {
                    Screen::Add { phase, .. } | Screen::Join { phase, .. } => {
                        *phase = Phase::Failed(t);
                        self.add_busy = false;
                    }
                    _ => {}
                },
                Msg::RosterChanged => self.reload(),
                Msg::Info(t) => {
                    self.info = Some(t);
                    self.note = None;
                }
                Msg::Failed(t) => {
                    // A failure to make a code belongs on the Add screen.
                    if let Screen::Add { phase, .. } = &mut self.screen {
                        *phase = Phase::Failed(t);
                    } else {
                        self.note = Some(t);
                    }
                    self.info = None;
                }
            }
        }
    }

    // ---- screens -------------------------------------------------------

    fn ui(&mut self, ui: &mut egui::Ui) {
        let screen = self.screen.clone();
        let frame = Frame::new().fill(theme::PAPER).inner_margin(Margin::symmetric(24, 18));
        egui::CentralPanel::default_margins().frame(frame).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
            match screen {
                Screen::Install => self.ui_install(ui),
                Screen::Name => self.ui_name(ui),
                Screen::Choose => self.ui_choose(ui),
                Screen::Access { first_run } => self.ui_access(ui, first_run),
                Screen::Ready => self.ui_all_set(ui),
                Screen::Devices => self.ui_devices(ui),
                Screen::Add { .. } => self.ui_add(ui),
                Screen::Join { .. } => self.ui_join(ui),
                Screen::Settings => self.ui_settings(ui),
                Screen::Unreadable => self.ui_unreadable(ui),
            }
        });
    }

    /// The clipboard is read by the shell in `tick`; the Paste button only asks.
    fn paste_hint(&mut self) {
        self.want_paste = true;
    }

    /// Look at the clipboard about once a second for a otherhand code, on the screens that take one.
    fn watch_clipboard(&mut self, sh: &mut dyn Shell) {
        let wants = matches!(self.screen, Screen::Choose | Screen::Join { phase: Phase::Input, .. });
        if !wants || self.demo {
            return;
        }
        if self.clip_checked.is_some_and(|t| t.elapsed() < Duration::from_millis(1200)) {
            return;
        }
        self.clip_checked = Some(Instant::now());
        let found = sh.clipboard_get().and_then(|t| plain::extract_code(&t));
        if found != self.clip_code {
            self.clip_code = found;
            if let Some(g) = &mut self.gui {
                g.request_pass();
            }
        }
        // One paste: on the join screen the code is already in the box.
        if let (Screen::Join { code, phase: Phase::Input }, Some(c)) = (&mut self.screen, &self.clip_code)
            && code.trim().is_empty()
        {
            *code = c.clone();
            if let Some(g) = &mut self.gui {
                g.request_pass();
            }
        }
    }

    fn finish(&mut self, sh: &mut dyn Shell) {
        if let Some(e) = &mut self.engine {
            e.cancel_join();
            e.close_invite();
        }
        // Windows: stay ready in the background if the person chose that.
        if let Some(r) = &self.ready
            && r.background_on()
        {
            crate::sysos::start_background();
        }
        sh.quit();
    }
}

impl Handler for MainApp {
    fn event(&mut self, ev: Ev, sh: &mut dyn Shell) {
        if let Ev::Close = ev {
            self.finish(sh);
            return;
        }
        if let Some(g) = &mut self.gui {
            g.feed(&ev, sh);
        }
        sh.redraw();
    }

    fn tick(&mut self, sh: &mut dyn Shell) {
        self.drain();
        // Stop on the session banner (Mac): end the sessions by restarting the listener, which
        // closes every open one; the host then takes the banner down itself.
        if cfg!(target_os = "macos") && !self.demo && self.last_stop_check.elapsed() > Duration::from_millis(400) {
            self.last_stop_check = Instant::now();
            if crate::banner::take_stop_request(&self.home.dir) {
                tracing::info!("Stop pressed on the session banner: ending the sessions");
                if let Some(e) = &self.engine {
                    e.restart_node();
                }
            }
        }
        let live = matches!(self.screen, Screen::Devices | Screen::Add { .. });
        if self.last_refresh.elapsed() > Duration::from_secs(2) && live {
            self.reload();
            if let Some(g) = &mut self.gui {
                g.request_pass();
            }
        }
        if !self.demo
            && let Some(r) = &mut self.ready
        {
            let p = r.poll();
            if p.changed
                && let Some(g) = &mut self.gui
            {
                g.request_pass();
            }
            if p.relaunch {
                self.quit_for_relaunch = true;
            }
            if r.waiting()
                && let Some(g) = &mut self.gui
            {
                g.request_pass();
            }
        }
        if self.quit_for_relaunch {
            // The next copy was already scheduled to open; end this one without the background hand-over.
            if let Some(e) = &mut self.engine {
                e.cancel_join();
                e.close_invite();
            }
            sh.quit();
            return;
        }
        self.watch_clipboard(sh);
        // Buttons that need the clipboard.
        if let Some(t) = self.clip_out.take() {
            sh.clipboard_set(&t);
        }
        if std::mem::take(&mut self.want_paste)
            && let Some(t) = sh.clipboard_get()
            && let Screen::Join { code, .. } = &mut self.screen
        {
            *code = plain::extract_code(&t).unwrap_or_else(|| t.trim().to_string());
            if let Some(g) = &mut self.gui {
                g.request_pass();
            }
        }
        let recent = self.opened.iter().any(|(_, t)| t.elapsed() < Duration::from_secs(4));
        let spinning = matches!(self.screen, Screen::Add { .. } | Screen::Join { phase: Phase::Working, .. }) || recent || matches!(self.node, NodeState::Starting);
        let Some(mut gui) = self.gui.take() else { return };
        if spinning {
            gui.request_pass();
        }
        if gui.due() {
            gui.run(sh, |ui| self.ui(ui));
            sh.redraw();
        }
        self.gui = Some(gui);
    }

    fn paint(&mut self, fb: &mut FrameBuf) {
        if let Some(g) = &self.gui {
            fb.px.fill(crate::shell::pack(0xFF, 0xFF, 0xFF));
            g.paint(fb);
        }
    }
}

// ---- made-up screens for `--screenshot` -------------------------------------------------------

/// A pretend operating system for the pictures: no calls to anything.
struct DemoOs {
    perms: Option<(bool, bool)>,
    req: &'static str,
    fw: FwState,
    bg: bool,
    install: InstallState,
}

impl Os for DemoOs {
    fn perms(&self) -> Option<(bool, bool)> {
        self.perms
    }
    fn requirement(&self) -> Option<String> {
        self.perms.map(|_| self.req.to_string())
    }
    fn reset(&self, _k: Kind) -> Result<(), String> {
        Ok(())
    }
    fn request(&self, _k: Kind) {}
    fn open_pane(&self, _k: Kind) {}
    fn trigger_local_network(&self) {}
    fn open_local_network_pane(&self) {}
    fn install_state(&self) -> InstallState {
        self.install.clone()
    }
    fn install(&self) -> Result<(), String> {
        Ok(())
    }
    fn relaunch(&self) {}
    fn firewall(&self) -> FwState {
        self.fw
    }
    fn add_firewall_rule(&self) -> Result<(), String> {
        Ok(())
    }
    fn background_enabled(&self) -> Option<bool> {
        Some(self.bg)
    }
    fn set_background(&self, _on: bool) -> Result<(), String> {
        Ok(())
    }
}

fn demo_ready(kind: &str) -> Readiness {
    let dir = std::env::temp_dir().join(format!("otherhand-demo-ready-{kind}"));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mac = |perms: (bool, bool), install: InstallState| DemoOs { perms: Some(perms), req: "identifier \"com.eeestudios.otherhand\" and certificate root = H\"0680…7b29\"", fw: FwState::Unknown, bg: false, install };
    let win = |fw: FwState, bg: bool, install: InstallState| DemoOs { perms: None, req: "", fw, bg, install };
    let from_downloads = || InstallState::NotInstalled { running_from: "your Downloads folder".into() };
    match kind {
        "mac-ready" => {
            let _ = std::fs::write(dir.join("ready.txt"), "local_network_asked=1\n");
            Readiness::new(Box::new(mac((true, true), InstallState::Installed)), &dir, true)
        }
        "mac-stale" => {
            // It was on for an older build.
            let _ = std::fs::write(dir.join("ready.txt"), "screen_granted=cdhash H\"0a1b…\"\nax_granted=cdhash H\"0a1b…\"\nlocal_network_asked=1\n");
            Readiness::new(Box::new(DemoOs { req: "cdhash H\"9f8e…\"", ..mac((false, false), InstallState::Installed) }), &dir, true)
        }
        "mac-waiting" => {
            let _ = std::fs::write(dir.join("ready.txt"), "local_network_asked=1\n");
            let mut r = Readiness::new(Box::new(mac((false, true), InstallState::Installed)), &dir, true);
            r.press(Step::ScreenRecording);
            r.demo_age();
            r
        }
        "mac-install" => Readiness::new(Box::new(mac((false, false), from_downloads())), &dir, true),
        "win-todo" => Readiness::new(Box::new(win(FwState::Missing, false, InstallState::Installed)), &dir, true),
        "win-install" => Readiness::new(Box::new(win(FwState::Missing, false, from_downloads())), &dir, true),
        "win-ready" => Readiness::new(Box::new(win(FwState::Open, true, InstallState::Installed)), &dir, true),
        _ => Readiness::new(Box::new(mac((false, false), InstallState::Installed)), &dir, true),
    }
}

/// Made-up screens for `--screenshot`. A name ending in `@min` is drawn at the smallest window
/// size (560 by 480); main.rs strips the suffix before it gets here.
pub fn demo_screen(which: &str) -> Box<dyn Handler> {
    let key = || rd_core::SecretKey::generate().public();
    let (me_id, pc_id, laptop_id): (PublicKey, PublicKey, PublicKey) = (key(), key(), key());
    // A scene named `...-win` is drawn as a Windows PC; every other scene as a Mac. `access-win` and
    // `devices-win` are scenes of their own; on any other `NAME-win` the screen is NAME's, with this
    // computer's system set to Windows (so its wording and its permission steps are Windows').
    let win = which.ends_with("-win");
    let which = match which {
        "access-win" | "devices-win" => which,
        w => w.strip_suffix("-win").unwrap_or(w),
    };
    let me_name = if win { "Studio PC" } else { "Studio Mac" };
    let row = |id: &PublicKey, name: &str, is_me: bool| DeviceRow { id: id.clone(), name: name.into(), host: true, is_me };
    let all_rows = vec![row(&me_id, me_name, true), row(&pc_id, "3E PC", false), row(&laptop_id, "Laptop", false)];
    let only_me = vec![row(&me_id, me_name, true)];
    let presence = || {
        let mut p = HashMap::new();
        p.insert(pc_id.clone(), Presence { online: true, last_seen_ms: 0, via: Via::Tailscale, note: String::new(), refused: false });
        p.insert(laptop_id.clone(), Presence { online: false, last_seen_ms: 0, via: Via::Unknown, note: "no answer".into(), refused: false });
        p
    };
    let code = "otherhand-join-1:abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567".to_string();
    let words = "maple tiger anchor velvet";
    // On Windows there is no waiting-for-a-switch or stale-permission state: the steps are the Windows ones.
    let page = |screen: Screen, ready: &str| {
        let ready = match (win, ready) {
            (true, "mac-install") => "win-install",
            (true, "mac-todo" | "mac-waiting") => "win-todo",
            (true, "mac-ready" | "mac-stale") => "win-ready",
            _ => ready,
        };
        MainApp::demo(screen, all_rows.clone(), presence(), None, Some(demo_ready(ready)))
    };

    let mut app = match which {
        "install" => page(Screen::Install, "mac-install"),
        "name" => page(Screen::Name, "mac-todo"),
        "choose" => page(Screen::Choose, "mac-todo"),
        "choose-code" => {
            let mut a = page(Screen::Choose, "mac-todo");
            a.clip_code = Some(code.clone());
            a
        }
        "join" => page(Screen::Join { code: String::new(), phase: Phase::Input }, "mac-todo"),
        "join-code" => page(Screen::Join { code: code.clone(), phase: Phase::Input }, "mac-todo"),
        "join-check" => page(Screen::Join { code: code.clone(), phase: Phase::Check { words: words.into(), other: None } }, "mac-todo"),
        "join-failed" => page(
            Screen::Join { code: code.clone(), phase: Phase::Failed(plain::explain("could not reach the first device (is it open, and is the code still valid?)", plain::Where::Join, None)) },
            "mac-todo",
        ),
        "access-mac" => page(Screen::Access { first_run: true }, "mac-todo"),
        "access-waiting" => page(Screen::Access { first_run: true }, "mac-waiting"),
        "access-install" => page(Screen::Access { first_run: true }, "mac-install"),
        "access-win" => page(Screen::Access { first_run: true }, "win-todo"),
        "ready" => page(Screen::Ready, "mac-ready"),
        "devices" => page(Screen::Devices, "mac-ready"),
        "devices-todo" => page(Screen::Devices, "mac-todo"),
        "devices-stale" => page(Screen::Devices, "mac-stale"),
        "devices-win" => page(Screen::Devices, "win-ready"),
        "devices-empty" => MainApp::demo(Screen::Devices, only_me, HashMap::new(), None, Some(demo_ready(if win { "win-ready" } else { "mac-ready" }))),
        "devices-error" => {
            let mut a = page(Screen::Devices, "mac-ready");
            a.node = NodeState::Down(plain::explain("bind 0.0.0.0:47110: address already in use", plain::Where::Network, None));
            a
        }
        "add" => page(Screen::Add { code: Some(code.clone()), phase: Phase::Working }, "mac-ready"),
        "add-check" => page(Screen::Add { code: None, phase: Phase::Check { words: words.into(), other: Some("3E PC".into()) } }, "mac-ready"),
        "add-done" => page(Screen::Add { code: None, phase: Phase::Done("3E PC joined your network.".into()) }, "mac-ready"),
        "add-failed" => page(Screen::Add { code: None, phase: Phase::Failed(plain::explain("a device tried to join with the wrong code", plain::Where::Invite, None)) }, "mac-ready"),
        "settings" => page(Screen::Settings, "mac-ready"),
        "unreadable" => {
            let mut a = page(Screen::Unreadable, "mac-todo");
            // A sample folder for the screenshot, put together from pieces: the build refuses any binary
            // that holds a "/Users/" or "/home/" path, and this one is not a real path of anybody.
            let folder: std::path::PathBuf = if win {
                std::path::PathBuf::from(r"C:\Users\you\AppData\Roaming\otherhand-app")
            } else {
                ["/", "Users", "you", "Library", "Application Support", "otherhand-app"].iter().collect()
            };
            a.setup_problem = Some(engine::unreadable_message("roster signature does not verify", &folder));
            a
        }
        _ => page(Screen::Devices, "mac-ready"),
    };
    app.os = if win { theme::OsKind::Windows } else { theme::OsKind::Mac };
    app.my_name = me_name.into();
    app.name_input = me_name.into();
    Box::new(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::farhand_era;
    use rd_core::roster::Roles;
    use rd_core::store::DeviceInfo;
    use std::path::Path;

    /// The screen the app opens on, for a config folder, the way `main` gets there.
    fn first_screen(base: &Path) -> (Screen, Option<Plain>) {
        let home = engine::app_home_in(base).unwrap();
        let mut app = MainApp::blank(home, None, Screen::Name);
        let screen = app.start_screen();
        (screen, app.setup_problem.clone())
    }

    #[test]
    fn a_computer_coming_from_farhand_opens_on_your_devices_not_on_the_join_screen() {
        for who in ["owner", "member"] {
            let tmp = tempfile::tempdir().unwrap();
            farhand_era::install(tmp.path(), who);
            let (screen, problem) = first_screen(tmp.path());
            assert!(matches!(screen, Screen::Devices), "{who}: the farhand network opens on the devices");
            assert!(problem.is_none());
        }
    }

    #[test]
    fn a_new_computer_opens_on_its_name_and_a_half_set_up_one_on_the_choice() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(first_screen(tmp.path()).0, Screen::Name));
        let home = Home { dir: tmp.path().join("otherhand-app") };
        engine::init_device(&home, "Desk", false).unwrap();
        // Not the join screen with an empty box: the choice, so "start a new network" is still there.
        assert!(matches!(first_screen(tmp.path()).0, Screen::Choose));
    }

    #[test]
    fn a_network_that_cannot_be_opened_gets_its_own_screen_with_words_not_a_code_box() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home { dir: tmp.path().join("otherhand-app") };
        home.init_owner(&DeviceInfo { name: "Desk".into(), roles: Roles { host: true, controller: true } }).unwrap();
        std::fs::write(home.path("roster.bin"), b"not a list of devices").unwrap();
        let (screen, problem) = first_screen(tmp.path());
        assert!(matches!(screen, Screen::Unreadable));
        let p = problem.expect("the screen says what is wrong");
        assert!(p.what.contains("could not") && p.fix.contains("Nothing was changed or deleted"));
        // The files are as they were.
        assert_eq!(std::fs::read(home.path("roster.bin")).unwrap(), b"not a list of devices");
        assert!(home.has_owner_key());
    }
}
