//! The main window: this computer, the network it belongs to, who is online, the short list of
//! things the system must be told, and adding devices. Every failure is shown on the screen where
//! it happened, in words, with what to do (see `plain`).

use crate::engine::{self, Engine, Msg};
use crate::gfx::Gui;
use crate::plain::{self, Plain};
use crate::ready::{FwState, InstallState, Kind, Os, Poll, Readiness, Step, StepState, StepView};
use crate::shell::{Ev, FrameBuf, Handler, Shell};
use crate::theme::{self, Tone, card, chip, danger, dot, eyebrow, muted, notice, primary, secondary, small, strong, title};
use egui::{Align, Color32, Frame, Layout, Margin, RichText, Vec2};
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
    Setup,
    Devices,
    /// The first device: show a code for a new device.
    Add { code: Option<String>, phase: Phase },
    /// A new device: paste the code the first device shows.
    Join { code: String, phase: Phase },
    /// The relay, the key backup, how connections are accepted.
    Network,
}

#[derive(Clone)]
pub struct DeviceRow {
    pub id: PublicKey,
    pub name: String,
    pub host: bool,
    pub controller: bool,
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
    /// Get-this-computer-ready list (permissions, firewall, install).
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
    quit_for_relaunch: bool,
    demo_presence: HashMap<PublicKey, Presence>,
    demo: bool,
}

fn user_home_file(name: &str) -> String {
    let base = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    base.join(name).display().to_string()
}

fn presence_line(p: Option<&Presence>) -> (String, Option<Color32>, String) {
    match p {
        None => ("Looking…".into(), None, String::new()),
        Some(p) if p.online => {
            let how = match p.via {
                Via::Unknown => String::new(),
                v => format!(" · {}", v.label()),
            };
            (format!("On{how}"), Some(theme::SIGNAL), String::new())
        }
        Some(p) if p.refused => ("Refuses this device".into(), Some(theme::ERROR), "It may have removed this device from the network.".into()),
        Some(p) => ("Not reachable right now".into(), None, p.note.clone()),
    }
}

/// Show an error where it happened: what, what to do, and the raw text in small print.
pub fn show_plain(ui: &mut egui::Ui, p: &Plain, tone: Tone) {
    notice(ui, tone, |ui| {
        ui.label(strong(p.what.clone()));
        if !p.fix.is_empty() {
            ui.label(muted(p.fix.clone()));
        }
        if !p.detail.is_empty() && p.detail != p.what {
            ui.label(small(format!("Details: {}", p.detail)));
        }
    });
}

impl MainApp {
    pub fn new(home: Home, log_path: Option<String>, old_setup: Option<PathBuf>) -> anyhow::Result<MainApp> {
        let engine = Engine::new(&home)?;
        let mut app = MainApp::blank(home, Some(engine), Screen::Setup);
        app.log_path = log_path;
        app.old_setup = old_setup;
        app.name_input = engine::default_device_name();
        app.reload();
        if app.home.is_initialised() {
            if app.home.roster().ok().flatten().is_some() {
                app.screen = Screen::Devices;
                app.node = NodeState::Starting;
                if let Some(e) = &app.engine {
                    e.start_node();
                }
            } else {
                // Set up, but never joined (the app was closed in between).
                app.screen = Screen::Join { code: String::new(), phase: Phase::Input };
            }
        }
        app.make_ready();
        Ok(app)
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
            quit_for_relaunch: false,
            demo_presence: HashMap::new(),
            demo: false,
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
                    .map(|d| DeviceRow { id: d.id, name: d.name.clone(), host: d.roles.host, controller: d.roles.controller, is_me: Some(d.id) == me })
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
                Screen::Setup => self.ui_setup(ui),
                Screen::Devices => self.ui_devices(ui),
                Screen::Add { .. } => self.ui_add(ui),
                Screen::Join { .. } => self.ui_join(ui),
                Screen::Network => self.ui_network(ui),
            }
        });
    }

    fn scroll(ui: &mut egui::Ui, reserve: f32, add: impl FnOnce(&mut egui::Ui)) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - reserve).max(120.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
            add(ui);
        });
    }

    fn start_choice(&mut self, owner: bool, code: Option<String>) {
        let name = self.name_input.clone();
        match engine::init_device(&self.home, &name, owner) {
            Ok(()) => {
                self.old_setup = None;
                self.reload();
                self.make_ready();
                if owner {
                    self.screen = Screen::Devices;
                    self.node = NodeState::Starting;
                    if let Some(e) = &self.engine {
                        e.start_node();
                    }
                    self.info = Some("Your network is started. Next: back up its key (Network settings) before you add devices.".into());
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

    fn ui_setup(&mut self, ui: &mut egui::Ui) {
        theme::header(ui, |_| {});
        let mut chosen: Option<(bool, Option<String>)> = None;
        let mut install: Option<bool> = None;
        Self::scroll(ui, 0.0, |ui| {
            ui.add_space(6.0);
            ui.label(eyebrow("Welcome"));
            ui.label(title("Set up this computer", 30.0));
            ui.label(muted("otherhand joins your own computers into one private network, so you can see and control one from another. Nothing goes through an account or a server of ours: it is encrypted from device to device."));
            if let Some(old) = &self.old_setup {
                ui.label(small(format!("An earlier version's setup was moved aside, not deleted: {}", old.display())));
            }
            if let Some(r) = &self.ready {
                for s in r.steps().iter().filter(|s| s.step == Step::Install) {
                    let (a, b) = Self::step_row(ui, r, s);
                    if a {
                        install = Some(true);
                    }
                    if b {
                        install = Some(false);
                    }
                }
            }
            if let Some(code) = self.clip_code.clone() {
                notice(ui, Tone::Info, |ui| {
                    ui.label(strong("A otherhand code is on your clipboard"));
                    ui.label(muted("Someone sent you a code to join their network. Check the name below, then join. Both screens will show the same four words to compare."));
                    if ui.add(primary("Join that network")).clicked() {
                        chosen = Some((false, Some(code.clone())));
                    }
                });
            }
            card(ui, |ui| {
                ui.label(strong("Name this computer"));
                ui.add(egui::TextEdit::singleline(&mut self.name_input).desired_width(320.0));
                ui.label(small("This is how it appears on your other devices."));
            });
            card(ui, |ui| {
                ui.label(eyebrow("First computer"));
                ui.label(strong("Start my network"));
                ui.label(muted("Use this on the first computer you set up. It starts the network and later shows a code for each other computer to join with. It approves new devices, so it must be on when you add or remove one."));
                if ui.add(primary("Start my network")).clicked() {
                    chosen = Some((true, None));
                }
            });
            card(ui, |ui| {
                ui.label(eyebrow("Another computer"));
                ui.label(strong("Join a network"));
                ui.label(muted("Use this when your network already exists. On the first computer press Add a device, copy the code it shows, send it here, then press Join."));
                if ui.add(secondary("Join a network")).clicked() {
                    chosen = Some((false, None));
                }
            });
            if let Some(n) = &self.note {
                show_plain(ui, n, Tone::Error);
            }
        });
        self.apply_install(install);
        if let Some((owner, code)) = chosen {
            self.start_choice(owner, code);
        }
    }

    /// One row of the "get ready" list. Returns (main button pressed, second button pressed).
    fn step_row(ui: &mut egui::Ui, r: &Readiness, s: &StepView) -> (bool, bool) {
        let (mut a, mut b) = (false, false);
        let tone = match s.state {
            StepState::Done => Tone::Ok,
            StepState::Stale | StepState::Revoked => Tone::Todo,
            _ => Tone::Todo,
        };
        if s.state == StepState::Done {
            ui.horizontal(|ui| {
                theme::tick(ui);
                ui.label(strong(s.title));
                if let Some(btn) = &s.button
                    && ui.add(secondary(btn).min_size(Vec2::new(0.0, 28.0))).clicked()
                {
                    a = true;
                }
            });
            return (a, b);
        }
        notice(ui, tone, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width() - 190.0);
                    ui.horizontal(|ui| {
                        ui.label(strong(s.title));
                        match s.state {
                            StepState::Waiting => chip(ui, "waiting", theme::SIGNAL_INK),
                            StepState::Stale => chip(ui, "needs redoing", theme::SIGNAL_INK),
                            StepState::Revoked => chip(ui, "was on", theme::SIGNAL_INK),
                            _ => chip(ui, "to do", theme::SIGNAL_INK),
                        }
                    });
                    ui.label(muted(s.what.clone()));
                    if !s.help.is_empty() {
                        ui.label(RichText::new(s.help.clone()).small().color(theme::SIGNAL_INK));
                    }
                    if let Some(e) = r.error(s.step) {
                        ui.label(RichText::new(e.to_string()).small().color(theme::ERROR));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(170.0);
                        if let Some(btn) = &s.button
                            && ui.add_sized([170.0, 38.0], primary(btn)).clicked()
                        {
                            a = true;
                        }
                        if let Some(btn) = &s.second
                            && ui.add_sized([170.0, 32.0], secondary(btn).min_size(Vec2::new(0.0, 30.0))).clicked()
                        {
                            b = true;
                        }
                    });
                });
            });
        });
        (a, b)
    }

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

    /// "Get this computer ready": only the things that are still to do, then a tick line when done.
    fn ui_ready(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.ready else { return };
        if !self.me_host {
            return;
        }
        let steps: Vec<StepView> = r.steps().into_iter().filter(|s| s.step != Step::Install).collect();
        if steps.is_empty() {
            return;
        }
        let mac = steps.iter().any(|s| matches!(s.step, Step::ScreenRecording | Step::Accessibility));
        let all_done = steps.iter().all(|s| s.state == StepState::Done);
        let note = r.note().map(str::to_string);
        let mut pressed: Vec<(Step, bool)> = vec![];
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(eyebrow(if mac { "Get this Mac ready" } else { "Get this PC ready" }));
                if all_done {
                    chip(ui, "ready", theme::ACCENT);
                }
            });
            if all_done {
                ui.label(strong(if mac { "This Mac is ready to be controlled." } else { "This PC is ready to be controlled." }));
            } else {
                ui.label(muted(if mac {
                    "A few switches, each one click. macOS lets only you turn them on. otherhand opens the right page and notices by itself when you do."
                } else {
                    "Two quick things so your other devices can reach this PC. otherhand notices each one by itself."
                }));
            }
            for s in steps.iter().filter(|_| !all_done) {
                let (a, b) = Self::step_row(ui, r, s);
                if a {
                    pressed.push((s.step, true));
                }
                if b {
                    pressed.push((s.step, false));
                }
            }
            if let Some(n) = &note {
                ui.label(RichText::new(n.clone()).color(theme::ACCENT).family(theme::semibold_family()));
            }
            if mac && !all_done {
                ui.label(small("otherhand needs only its own switches. Leave the switches of other apps (RustDesk, Zoom, TeamViewer and so on) exactly as they are: turning those off does not help otherhand and can lock you out of them."));
            }
        });
        for (step, main) in pressed {
            self.apply_poll(|r| if main { r.press(step) } else { r.press_second(step) });
        }
    }

    fn ui_devices(&mut self, ui: &mut egui::Ui) {
        let my_name = self.my_name.clone();
        theme::header(ui, |ui| {
            ui.label(muted(my_name.clone()));
        });
        // A copy that still has to be installed shows that first.
        let mut install: Option<bool> = None;
        if let Some(r) = &self.ready {
            for s in r.steps().iter().filter(|s| s.step == Step::Install) {
                let (a, b) = Self::step_row(ui, r, s);
                if a {
                    install = Some(true);
                }
                if b {
                    install = Some(false);
                }
            }
        }
        self.apply_install(install);

        let pres = self.presence();
        let others: Vec<DeviceRow> = self.rows.iter().filter(|r| !r.is_me).cloned().collect();
        let can_control = self.can_control;
        let owner = self.owner;
        let mut connect_to: Option<String> = None;
        let mut ask_remove: Option<PublicKey> = None;
        let mut do_remove: Option<PublicKey> = None;
        let mut cancel_remove = false;
        let mut set_unattended: Option<bool> = None;
        let confirming = self.confirm_remove;
        let mut add = false;
        let mut settings = false;

        // Bottom bar first, so the list scrolls above it.
        egui::Panel::bottom("actions").exact_size(62.0).frame(Frame::new().fill(theme::PAPER)).show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if self.owner && ui.add(primary("Add a device")).clicked() {
                    add = true;
                }
                if ui.add(secondary("Network settings")).clicked() {
                    settings = true;
                }
                if let Some(p) = &self.log_path {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(small(format!("Log: {p}")));
                    });
                }
            });
        });

        Self::scroll(ui, 0.0, |ui| {
            // Problems first, where the person is looking.
            if let NodeState::Down(p) = &self.node {
                show_plain(ui, p, Tone::Error);
            }
            if let Some(n) = &self.note {
                show_plain(ui, n, Tone::Error);
            }
            if let Some(n) = &self.info {
                notice(ui, Tone::Info, |ui| {
                    ui.label(strong(n.clone()));
                });
            }

            self.ui_ready(ui);

            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(eyebrow("This computer"));
                    if self.owner {
                        chip(ui, "first device", theme::ACCENT);
                    }
                });
                ui.label(title(self.my_name.clone(), 22.0));
                ui.horizontal(|ui| match &self.node {
                    NodeState::Starting => {
                        ui.spinner();
                        ui.label(muted("Getting on the network…"));
                    }
                    NodeState::Up(addrs) => {
                        dot(ui, theme::SIGNAL, true);
                        ui.label(strong("On the network"));
                        ui.label(small(format!("listening on {}", addrs.first().cloned().unwrap_or_default())));
                    }
                    NodeState::Down(_) => {
                        dot(ui, theme::ERROR, true);
                        ui.label(strong("Not on the network"));
                    }
                });
                if !self.network_words.is_empty() {
                    ui.label(small(format!("Network name: {} (every device shows these three words)", self.network_words)));
                }
                if self.me_host {
                    ui.label(small(if cfg!(windows) {
                        "Your other devices can connect to this PC while otherhand runs: with the window open, or in the background if you switched that on above."
                    } else {
                        "Your other devices can connect to this Mac while otherhand is open. Keep its window open (you can minimise it)."
                    }));
                    ui.add_space(2.0);
                    ui.label(strong("When one of your devices connects here"));
                    ui.horizontal(|ui| {
                        let a = if self.unattended { primary("Connect straight away") } else { secondary("Connect straight away") };
                        let b = if self.unattended { secondary("Ask me first") } else { primary("Ask me first") };
                        if ui.add(a).clicked() && !self.unattended {
                            set_unattended = Some(true);
                        }
                        if ui.add(b).clicked() && self.unattended {
                            set_unattended = Some(false);
                        }
                    });
                    ui.label(small(if self.unattended {
                        "Now: any device in your network can connect without anyone here clicking. This is what lets you reach this computer when you are not in front of it. Only devices you added can connect, and everything is encrypted."
                    } else {
                        "Now: a box appears on this computer each time a device connects, and nothing happens until someone here clicks Allow. Nobody can reach this computer while you are away."
                    }));
                } else {
                    ui.label(small("This device keeps the network up to date; it cannot be controlled."));
                }
                if !others.is_empty() && self.relay.is_none() {
                    ui.label(RichText::new("No relay is set. Devices reach each other on the same network, over Tailscale, or at a public address. From two different places behind home routers they can only meet if one is directly reachable. A relay on a server you control (Network settings) fixes that.").small().color(theme::SIGNAL_INK));
                }
            });

            // Every other member refuses this device: say what that may mean.
            if !self.owner && !others.is_empty() && others.iter().all(|d| pres.get(&d.id).is_some_and(|p| p.refused)) {
                show_plain(
                    ui,
                    &Plain::new("Every other device refuses this one.", "This device was probably removed from the network. Ask whoever runs the first device. To start over, join again with a new code."),
                    Tone::Error,
                );
            }

            ui.add_space(2.0);
            ui.label(eyebrow("Your network"));
            if others.is_empty() {
                card(ui, |ui| {
                    ui.label(strong("No other devices yet."));
                    if self.owner {
                        ui.label(muted("Press Add a device. It shows a code: copy it, send it to the other computer, and open otherhand there."));
                    } else {
                        ui.label(muted("Nothing to show yet. The other devices appear here after the first device has added them."));
                    }
                });
            }
            for d in &others {
                let (line, color, small_note) = presence_line(pres.get(&d.id));
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(title(d.name.clone(), 19.0));
                            ui.horizontal(|ui| {
                                match color {
                                    Some(c) if c == theme::SIGNAL => dot(ui, c, true),
                                    Some(c) => dot(ui, c, true),
                                    None => dot(ui, theme::INK_SOFT, false),
                                }
                                ui.label(RichText::new(line).color(color.map(|c| if c == theme::SIGNAL { theme::SIGNAL_INK } else { c }).unwrap_or(theme::INK_SOFT)));
                            });
                            let what = match (d.host, d.controller) {
                                (true, true) => "Can be controlled, and can control",
                                (true, false) => "Can be controlled",
                                (false, true) => "Controls other devices (cannot be controlled)",
                                _ => "Keeps the network up to date (a relay, for instance)",
                            };
                            ui.label(small(what));
                            if !small_note.is_empty() {
                                ui.label(small(small_note));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if confirming == Some(d.id) {
                                if ui.add(danger("Yes, remove")).clicked() {
                                    do_remove = Some(d.id);
                                }
                                if ui.add(secondary("Keep")).clicked() {
                                    cancel_remove = true;
                                }
                                return;
                            }
                            let recent = self.opened.iter().any(|(n, t)| n == &d.name && t.elapsed() < Duration::from_secs(3));
                            if owner && ui.add(secondary("Remove")).clicked() {
                                ask_remove = Some(d.id);
                            }
                            if d.host && can_control {
                                let label = if recent { "Opening…" } else { "Connect" };
                                if ui.add_enabled(!recent, primary(label)).clicked() {
                                    connect_to = Some(d.name.clone());
                                }
                            }
                        });
                    });
                });
            }
            ui.label(small(if self.owner {
                "This is the first device: it approves new devices and removals, so it must be on when you add or remove one."
            } else {
                "New devices and removals are approved on the first device, which must be on."
            }));
        });

        if let Some(v) = set_unattended {
            self.set_unattended(v);
        }
        if add {
            self.screen = Screen::Add { code: None, phase: Phase::Working };
            self.add_busy = false;
            self.copied_at = None;
            if let Some(e) = &self.engine {
                e.open_invite();
            }
        }
        if settings {
            self.relay_input = self.relay.clone().unwrap_or_default();
            self.screen = Screen::Network;
            self.note = None;
            self.info = None;
        }
        if let Some(n) = connect_to {
            self.open_viewer(&n);
        }
        if let Some(id) = ask_remove {
            self.confirm_remove = Some(id);
        }
        if cancel_remove {
            self.confirm_remove = None;
        }
        if let Some(id) = do_remove {
            self.confirm_remove = None;
            if let Some(e) = &self.engine {
                match e.remove_member(&id) {
                    Ok(t) => {
                        self.info = Some(t);
                        self.note = None;
                    }
                    Err(e) => self.note = Some(plain::explain(&format!("{e:#}"), plain::Where::Other, None)),
                }
            }
            self.reload();
        }
    }

    fn check_card(&mut self, ui: &mut egui::Ui, words: &str, other: &Option<String>, first_side: bool) -> Option<bool> {
        let mut answer = None;
        card(ui, |ui| {
            ui.label(eyebrow("Check"));
            ui.label(title("The four words must match", 24.0));
            ui.label(muted(if first_side {
                format!("{} shows four words too. They must be exactly these. Look at both screens, then answer on each.", other.clone().unwrap_or_else(|| "The new device".into()))
            } else {
                "The first device shows four words too. They must be exactly these. Look at both screens, then answer on each.".to_string()
            }));
            Frame::new().fill(theme::COBALT_50).stroke(egui::Stroke::new(1.0, theme::COBALT_100)).corner_radius(8).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(words.to_string()).size(30.0).family(egui::FontFamily::Monospace).color(theme::ACCENT));
            });
            ui.label(small("If the words differ, someone may be in the middle. Press No."));
            ui.horizontal(|ui| {
                if ui.add(primary("Yes, they match")).clicked() {
                    answer = Some(true);
                }
                if ui.add(secondary("No, they differ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        answer
    }

    fn ui_add(&mut self, ui: &mut egui::Ui) {
        let Screen::Add { code, phase } = self.screen.clone() else { return };
        theme::header(ui, |_| {});
        ui.label(eyebrow("Add a device"));
        let mut next: Option<Screen> = None;
        let mut answer: Option<bool> = None;
        let mut cancel = false;
        let mut again = false;
        let mut copy: Option<String> = None;
        Self::scroll(ui, 44.0, |ui| match &phase {
            Phase::Input | Phase::Working => match &code {
                None => {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Getting a code ready…");
                        });
                    });
                }
                Some(c) => {
                    let left = self.engine.as_ref().and_then(|e| e.mesh.invite_left());
                    ui.label(title("Copy this code to the other computer", 24.0));
                    card(ui, |ui| {
                        Frame::new().fill(theme::PAPER_3).corner_radius(6).inner_margin(Margin::same(10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let mut shown = c.as_str();
                            ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace).desired_rows(4).desired_width(ui.available_width()).frame(egui::Frame::NONE));
                        });
                        ui.horizontal(|ui| {
                            if ui.add(primary("Copy code")).clicked() {
                                copy = Some(c.clone());
                            }
                            if self.copied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(6)) {
                                ui.label(RichText::new("Copied. Now send it to the other computer.").color(theme::ACCENT));
                            }
                        });
                    });
                    ui.label(strong("What happens next"));
                    ui.label(muted("1. Send the code to the other computer by any private way: a message, an email to yourself, AirDrop, a USB stick."));
                    ui.label(muted("2. On that computer open otherhand and copy the code there. otherhand recognises it and offers to join: one click."));
                    ui.label(muted("3. Both screens show the same four words. Check they match and press Yes on each."));
                    ui.label(small("The code works once and for ten minutes. The four words checked next stop anyone else from using it. Do not post it anywhere public."));
                    if self.engine.is_some() && left.is_none() && !self.add_busy {
                        notice(ui, Tone::Todo, |ui| {
                            ui.label(strong("This code was used up or has expired."));
                            if ui.add(primary("New code")).clicked() {
                                again = true;
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            let t = left.map(|d| format!(" ({} min left)", d.as_secs().div_ceil(60))).unwrap_or_default();
                            ui.label(muted(format!("Waiting for the new device…{t} Keep this device on and this window open.")));
                        });
                    }
                }
            },
            Phase::Check { words, other } => {
                answer = self.check_card(ui, words, other, true);
            }
            Phase::Done(t) => {
                notice(ui, Tone::Ok, |ui| {
                    ui.label(title(t.clone(), 20.0));
                    ui.label(muted("It appears in your list. Open otherhand on it and you can connect both ways."));
                });
                if ui.add(primary("Done")).clicked() {
                    next = Some(Screen::Devices);
                }
            }
            Phase::Failed(e) => {
                show_plain(ui, e, Tone::Error);
                if ui.add(primary("New code")).clicked() {
                    again = true;
                }
            }
        });
        if !matches!(phase, Phase::Done(_)) && ui.add(secondary("Back")).clicked() {
            cancel = true;
        }
        if let Some(t) = copy {
            self.clip_out = Some(t);
            self.copied_at = Some(Instant::now());
        }
        if let Some(a) = answer {
            if let Some(e) = &self.engine {
                e.answer_check(a);
            }
            if let Screen::Add { phase, .. } = &mut self.screen {
                *phase = Phase::Working;
            }
        }
        if again {
            self.screen = Screen::Add { code: None, phase: Phase::Working };
            self.add_busy = false;
            self.copied_at = None;
            if let Some(e) = &self.engine {
                e.open_invite();
            }
        }
        if cancel {
            if let Some(e) = &self.engine {
                e.answer_check(false);
                e.close_invite();
            }
            next = Some(Screen::Devices);
        }
        if let Some(n) = next {
            self.screen = n;
            self.add_busy = false;
            self.reload();
        }
    }

    fn ui_join(&mut self, ui: &mut egui::Ui) {
        let Screen::Join { mut code, phase } = self.screen.clone() else { return };
        theme::header(ui, |_| {});
        ui.label(eyebrow("Join a network"));
        let mut next: Option<Screen> = None;
        let mut answer: Option<bool> = None;
        let mut go = false;
        let mut cancel = false;
        let mut retry = false;
        let mut paste = false;
        let valid = plain::extract_code(&code);
        match &phase {
            Phase::Input => {
                Self::scroll(ui, 0.0, |ui| {
                    ui.label(title("Paste the code from the first device", 24.0));
                    ui.label(muted("On the first device press Add a device, then Copy code, and send the code here. If you copied it, otherhand has already picked it up."));
                    if self.clip_code.is_some() && code.trim().is_empty() {
                        ui.label(RichText::new("A code was found on your clipboard.").color(theme::ACCENT));
                    }
                    card(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut code).font(egui::TextStyle::Monospace).desired_rows(4).desired_width(ui.available_width()).hint_text("otherhand-join-1:…"));
                        ui.horizontal(|ui| {
                            if ui.add(secondary("Paste")).clicked() {
                                paste = true;
                            }
                            if ui.add_enabled(valid.is_some(), primary("Join")).clicked() {
                                go = true;
                            }
                            if !code.trim().is_empty() && valid.is_none() {
                                ui.label(RichText::new("This is not a whole otherhand code yet.").small().color(theme::SIGNAL_INK));
                            }
                        });
                    });
                    if let Some(n) = &self.note {
                        show_plain(ui, n, Tone::Error);
                    }
                    ui.label(small("The first device must be on, with otherhand open, and reachable from here: the same network, Tailscale, or a public address. A new device cannot join through a relay."));
                });
            }
            Phase::Working => {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Connecting to the first device…");
                    });
                });
            }
            Phase::Check { words, other } => {
                answer = self.check_card(ui, words, other, false);
            }
            Phase::Done(t) => {
                notice(ui, Tone::Ok, |ui| {
                    ui.label(title(t.clone(), 20.0));
                    ui.label(muted("This device is on the network now."));
                });
                if ui.add(primary("Done")).clicked() {
                    next = Some(Screen::Devices);
                }
            }
            Phase::Failed(e) => {
                show_plain(ui, e, Tone::Error);
                if ui.add(primary("Try again")).clicked() {
                    retry = true;
                }
            }
        }
        if matches!(phase, Phase::Working | Phase::Check { .. }) && ui.add(secondary("Cancel")).clicked() {
            cancel = true;
        }
        self.screen = Screen::Join { code: code.clone(), phase };
        if paste {
            self.paste_hint();
        }
        if go && let Some(c) = valid {
            if let Screen::Join { phase, .. } = &mut self.screen {
                *phase = Phase::Working;
            }
            self.note = None;
            if let Some(e) = &mut self.engine {
                e.join(c);
            }
        }
        if let Some(a) = answer {
            if let Some(e) = &self.engine {
                e.answer_check(a);
            }
            if let Screen::Join { phase, .. } = &mut self.screen {
                *phase = Phase::Working;
            }
        }
        if retry {
            self.screen = Screen::Join { code: String::new(), phase: Phase::Input };
        }
        if cancel {
            if let Some(e) = &mut self.engine {
                e.cancel_join();
            }
            self.screen = Screen::Join { code: String::new(), phase: Phase::Input };
        }
        if let Some(n) = next {
            self.screen = n;
            self.reload();
        }
    }

    fn ui_network(&mut self, ui: &mut egui::Ui) {
        theme::header(ui, |_| {});
        ui.label(eyebrow("Network settings"));
        let mut back = false;
        let mut save_relay: Option<Option<String>> = None;
        let mut backup = false;
        let mut restore = false;
        let mut set_unattended: Option<bool> = None;
        Self::scroll(ui, 50.0, |ui| {
            card(ui, |ui| {
                ui.label(strong("Your network"));
                ui.label(muted(format!("Name: {}", self.network_words)));
                ui.label(muted(format!("{} devices. {}", self.rows.len(), if self.owner { "This device holds the network key: it approves new devices and removals." } else { "The network key is on the first device, which approves new devices and removals." })));
            });
            if self.me_host {
                card(ui, |ui| {
                    ui.label(strong("When one of your devices connects to this computer"));
                    ui.horizontal(|ui| {
                        let a = if self.unattended { primary("Connect straight away") } else { secondary("Connect straight away") };
                        let b = if self.unattended { secondary("Ask me first") } else { primary("Ask me first") };
                        if ui.add(a).clicked() && !self.unattended {
                            set_unattended = Some(true);
                        }
                        if ui.add(b).clicked() && self.unattended {
                            set_unattended = Some(false);
                        }
                    });
                    ui.label(small("\"Connect straight away\" lets your devices reach this computer when nobody is in front of it. \"Ask me first\" shows a box here each time and waits for Allow. Only devices in your network can ever connect."));
                });
            }
            card(ui, |ui| {
                ui.label(strong("Relay"));
                ui.label(small("A relay is a small server you run, with a public address. It is the meeting point that lets two devices in different places, both behind home routers, find each other and connect. It passes encrypted bytes and cannot read sessions or add devices. It does see which devices connect, from which address, when, and how much data moves. Without a relay, devices still reach each other on the same network, over Tailscale, or at a public address."));
                if self.owner {
                    ui.add(egui::TextEdit::singleline(&mut self.relay_input).desired_width(ui.available_width()).hint_text("https://relay.example.com"));
                    ui.horizontal(|ui| {
                        if ui.add(primary("Save relay")).clicked() {
                            save_relay = Some(Some(self.relay_input.trim().to_string()));
                        }
                        if self.relay.is_some() && ui.add(secondary("Remove relay")).clicked() {
                            save_relay = Some(None);
                        }
                    });
                    ui.label(small("Other devices pick it up when they next meet this one, and use it after they restart otherhand."));
                } else {
                    ui.label(muted(match &self.relay {
                        Some(u) => format!("Relay: {u}. It is set from the first device."),
                        None => "No relay is set. It is set from the first device.".to_string(),
                    }));
                }
            });
            if self.owner {
                card(ui, |ui| {
                    ui.label(strong("Back up the network key"));
                    ui.label(small("The key lives only on this device. It lets a device approve new members. Save an encrypted copy somewhere safe: if this device is lost, a backup restored on another of your devices lets you carry on. With no backup, losing this device means starting a new network. Use the key on one device at a time."));
                    ui.add(egui::TextEdit::singleline(&mut self.pass).password(true).desired_width(320.0).hint_text("Passphrase (at least 12 characters)"));
                    ui.add(egui::TextEdit::singleline(&mut self.pass2).password(true).desired_width(320.0).hint_text("Passphrase again"));
                    ui.add(egui::TextEdit::singleline(&mut self.backup_path).desired_width(ui.available_width()));
                    let ok = self.pass.chars().count() >= 12 && self.pass == self.pass2;
                    if ui.add_enabled(ok, primary("Save the backup")).clicked() {
                        backup = true;
                    }
                    if !ok && !self.pass.is_empty() {
                        ui.label(RichText::new("The passphrase needs at least 12 characters, typed twice the same.").small().color(theme::SIGNAL_INK));
                    }
                });
            } else {
                card(ui, |ui| {
                    ui.label(strong("Take over the network key"));
                    ui.label(small("Only if the first device is lost: choose the backup file the first device made, and enter its passphrase. This device then approves new devices. Afterwards remove the lost device from the list. Use the key on one device at a time."));
                    ui.add(egui::TextEdit::singleline(&mut self.restore_path).desired_width(ui.available_width()));
                    ui.add(egui::TextEdit::singleline(&mut self.restore_pass).password(true).desired_width(320.0).hint_text("Passphrase of the backup"));
                    if ui.add_enabled(!self.restore_pass.is_empty(), primary("Restore the key")).clicked() {
                        restore = true;
                    }
                });
            }
            if let Some(n) = &self.note {
                show_plain(ui, n, Tone::Error);
            }
            if let Some(n) = &self.info {
                notice(ui, Tone::Info, |ui| {
                    ui.label(strong(n.clone()));
                });
            }
        });
        if ui.add(secondary("Back")).clicked() {
            back = true;
        }
        if let Some(v) = set_unattended {
            self.set_unattended(v);
        }
        if let Some(r) = save_relay {
            if let Some(e) = &self.engine {
                let url = r.filter(|u| !u.is_empty());
                match e.set_relay(url.clone()) {
                    Ok(()) => {
                        self.info = Some(match url {
                            Some(u) => format!("Relay set to {u}."),
                            None => "Relay removed.".into(),
                        });
                        self.note = None;
                        self.node = NodeState::Starting;
                    }
                    Err(err) => self.note = Some(Plain::new("That relay address does not work.", "Use the full address, for example https://relay.example.com").with_detail(format!("{err:#}"))),
                }
                self.reload();
            }
        }
        if backup {
            if let Some(e) = &self.engine {
                e.key_backup(PathBuf::from(self.backup_path.trim()), self.pass.clone());
                self.info = Some("Saving…".into());
                self.note = None;
            }
            self.pass.clear();
            self.pass2.clear();
        }
        if restore {
            if let Some(e) = &self.engine {
                e.key_restore(PathBuf::from(self.restore_path.trim()), self.restore_pass.clone());
                self.info = Some("Restoring…".into());
                self.note = None;
            }
            self.restore_pass.clear();
        }
        if back {
            self.screen = Screen::Devices;
            self.info = None;
            self.reload();
        }
    }

    /// The clipboard is read by the shell in `tick`; the Paste button only asks.
    fn paste_hint(&mut self) -> Option<String> {
        self.want_paste = true;
        None
    }

    /// Look at the clipboard about once a second for a otherhand code, on the screens that take one.
    fn watch_clipboard(&mut self, sh: &mut dyn Shell) {
        let wants = matches!(self.screen, Screen::Setup | Screen::Join { phase: Phase::Input, .. });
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

/// Made-up screens for `--screenshot`.
pub fn demo_screen(which: &str) -> Box<dyn Handler> {
    let key = || rd_core::SecretKey::generate().public();
    let me = DeviceRow { id: key(), name: "Studio Mac".into(), host: true, controller: true, is_me: true };
    let pc = DeviceRow { id: key(), name: "3E PC".into(), host: true, controller: true, is_me: false };
    let laptop = DeviceRow { id: key(), name: "Laptop".into(), host: true, controller: true, is_me: false };
    let mut presence = HashMap::new();
    presence.insert(pc.id, Presence { online: true, last_seen_ms: 0, via: Via::Tailscale, note: String::new(), refused: false });
    presence.insert(laptop.id, Presence { online: false, last_seen_ms: 0, via: Via::Unknown, note: "no answer".into(), refused: false });
    let rows = vec![me.clone(), pc, laptop];
    let code = "otherhand-join-1:abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwxyz234567".to_string();
    let devices = |kind: &str, rows: Vec<DeviceRow>, presence: HashMap<PublicKey, Presence>, relay: Option<String>| -> Box<dyn Handler> {
        Box::new(MainApp::demo(Screen::Devices, rows, presence, relay, Some(demo_ready(kind))))
    };
    let screen = match which {
        "setup" => Screen::Setup,
        "setup-code" => {
            let mut a = MainApp::demo(Screen::Setup, rows, presence, None, Some(demo_ready("mac-ready")));
            a.clip_code = Some(code);
            return Box::new(a);
        }
        "setup-install" => return Box::new(MainApp::demo(Screen::Setup, rows, presence, None, Some(demo_ready("mac-install")))),
        "add" => Screen::Add { code: Some(code), phase: Phase::Working },
        "add-failed" => Screen::Add {
            code: None,
            phase: Phase::Failed(plain::explain("a device tried to join with the wrong code", plain::Where::Invite, None)),
        },
        "check" => Screen::Add { code: None, phase: Phase::Check { words: "maple tiger anchor velvet".into(), other: Some("3E PC".into()) } },
        "check-join" => Screen::Join { code: code.clone(), phase: Phase::Check { words: "maple tiger anchor velvet".into(), other: None } },
        "join" => Screen::Join { code: code.clone(), phase: Phase::Input },
        "join-failed" => Screen::Join {
            code: code.clone(),
            phase: Phase::Failed(plain::explain("could not reach the first device (is it open, and is the code still valid?)", plain::Where::Join, None)),
        },
        "network" => Screen::Network,
        "empty" => return Box::new(MainApp::demo(Screen::Devices, vec![me], HashMap::new(), None, Some(demo_ready("mac-ready")))),
        "relay" => return devices("mac-ready", rows, presence, Some("https://relay.example.com".into())),
        "mac-ready" | "mac-stale" | "mac-waiting" | "mac-install" | "win-todo" | "win-install" | "win-ready" => return devices(which, rows, presence, None),
        "devices-error" => {
            let mut a = MainApp::demo(Screen::Devices, rows, presence, None, Some(demo_ready("mac-ready")));
            a.node = NodeState::Down(plain::explain("bind 0.0.0.0:47110: address already in use", plain::Where::Network, None));
            return Box::new(a);
        }
        _ => return devices("mac-todo", rows, presence, None),
    };
    Box::new(MainApp::demo(screen, rows, presence, None, Some(demo_ready("mac-ready"))))
}
