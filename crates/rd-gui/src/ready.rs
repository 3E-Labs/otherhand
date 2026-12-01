//! "Get this computer ready": the few things the operating system must be told before this
//! computer can be controlled, as a short list with one button each. The window notices on its own
//! when a step is done, and says on screen what is wrong when it is not.
//!
//! Mac: install in Applications, Local Network, Screen Recording, Accessibility.
//! Windows: install, the firewall rule, staying ready in the background.
//!
//! The decisions live here, with no operating system calls, so they are tested on Linux with a
//! fake [`Os`]. `sysos.rs` has the real one.
//!
//! macOS keeps a Screen Recording or Accessibility switch for one exact code identity. A build that
//! is signed with the same certificate keeps its identity from one update to the next. If the
//! identity changes (an ad-hoc build, a new certificate) the old switch still looks on in System
//! Settings but no longer applies; this module sees that (it remembers what identity was granted),
//! clears its own stale entry with `tccutil`, asks again, opens the exact page and, when the grant
//! shows up, restarts the app because macOS only gives a program real screen pictures after a restart.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Install,
    LocalNetwork,
    ScreenRecording,
    Accessibility,
    Firewall,
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Screen,
    Accessibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwState {
    Unknown,
    Open,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallState {
    /// Nothing to do on this system.
    NotApplicable,
    Installed,
    /// Running from somewhere temporary (Downloads, a zip, a read-only copy macOS made).
    NotInstalled { running_from: String },
}

/// Everything the module asks of the operating system.
pub trait Os {
    /// Mac: (Screen Recording on, Accessibility on). None on other systems.
    fn perms(&self) -> Option<(bool, bool)>;
    /// Mac: this app's designated requirement (its code identity), if it can be read.
    fn requirement(&self) -> Option<String>;
    /// Mac: remove this app's own entry for the permission from macOS's list.
    fn reset(&self, k: Kind) -> Result<(), String>;
    /// Mac: ask macOS to list the app under the permission (the system may show its own prompt).
    fn request(&self, k: Kind);
    /// Open the exact settings page.
    fn open_pane(&self, k: Kind);
    /// Mac: make macOS show its Local Network question now.
    fn trigger_local_network(&self);
    fn open_local_network_pane(&self);
    fn install_state(&self) -> InstallState;
    /// Copy the app to its proper place and start that copy. The caller quits afterwards.
    fn install(&self) -> Result<(), String>;
    /// Start the app again after this one ends.
    fn relaunch(&self);
    /// Windows.
    fn firewall(&self) -> FwState;
    /// Windows: the rule is added with an administrator prompt from Windows. Blocks until it ends.
    fn add_firewall_rule(&self) -> Result<(), String>;
    fn background_enabled(&self) -> Option<bool>;
    fn set_background(&self, on: bool) -> Result<(), String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    /// Needs the person.
    Todo,
    /// The person was sent to a settings page; waiting to see the switch turn on.
    Waiting,
    /// It was on for an earlier build and no longer applies.
    Stale,
    /// Was on, now off.
    Revoked,
}

#[derive(Clone, Debug)]
pub struct StepView {
    pub step: Step,
    pub state: StepState,
    pub title: &'static str,
    /// One or two plain sentences: what this step does, shown on the screen.
    pub short: &'static str,
    pub what: String,
    /// Where it is, in System Settings words, shown while it is not done.
    pub help: String,
    pub button: Option<String>,
    /// A second, quieter button ("Restart otherhand now", "Switch off").
    pub second: Option<String>,
}

/// What the screen has to do after a poll.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Poll {
    pub changed: bool,
    pub relaunch: bool,
}

pub const ASK_WAIT: Duration = Duration::from_secs(20);

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub screen_granted: Option<String>,
    pub ax_granted: Option<String>,
    pub relaunched_for: Option<String>,
    pub local_network_asked: bool,
}

impl Store {
    pub fn parse(text: &str) -> Store {
        let mut s = Store::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "screen_granted" if !v.is_empty() => s.screen_granted = Some(v),
                "ax_granted" if !v.is_empty() => s.ax_granted = Some(v),
                "relaunched_for" if !v.is_empty() => s.relaunched_for = Some(v),
                "local_network_asked" => s.local_network_asked = v == "1",
                _ => {}
            }
        }
        s
    }
    pub fn render(&self) -> String {
        let mut t = String::new();
        let mut put = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                t.push_str(&format!("{k}={}\n", v.replace(['\n', '\r'], " ")));
            }
        };
        put("screen_granted", &self.screen_granted);
        put("ax_granted", &self.ax_granted);
        put("relaunched_for", &self.relaunched_for);
        if self.local_network_asked {
            t.push_str("local_network_asked=1\n");
        }
        t
    }
}

pub struct Readiness {
    os: Box<dyn Os>,
    path: PathBuf,
    store: Store,
    req: Option<String>,
    perms: Option<(bool, bool)>,
    asked: [Option<Instant>; 2],
    fixed: [bool; 2],
    checked: Option<Instant>,
    fw: FwState,
    bg: Option<bool>,
    install: InstallState,
    install_skipped: bool,
    note: Option<(String, Instant)>,
    error: Vec<(Step, String)>,
    relaunch_at: Option<Instant>,
    saw_off: [bool; 2],
    host: bool,
}

fn idx(k: Kind) -> usize {
    match k {
        Kind::Screen => 0,
        Kind::Accessibility => 1,
    }
}

impl Readiness {
    pub fn new(os: Box<dyn Os>, home_dir: &Path, host: bool) -> Readiness {
        let path = home_dir.join("ready.txt");
        let store = std::fs::read_to_string(&path).map(|t| Store::parse(&t)).unwrap_or_default();
        let mut r = Readiness {
            req: os.requirement(),
            perms: os.perms(),
            fw: os.firewall(),
            bg: os.background_enabled(),
            install: os.install_state(),
            os,
            path,
            store,
            asked: [None, None],
            fixed: [false, false],
            checked: None,
            install_skipped: false,
            note: None,
            error: Vec::new(),
            relaunch_at: None,
            saw_off: [false, false],
            host,
        };
        r.record_grants();
        r.saw_off = [r.perms.is_some_and(|p| !p.0), r.perms.is_some_and(|p| !p.1)];
        r
    }

    fn save(&self) {
        let _ = std::fs::write(&self.path, self.store.render());
    }

    /// Remember which identity the switches were on for.
    fn record_grants(&mut self) {
        let (Some((s, a)), Some(req)) = (self.perms, self.req.clone()) else { return };
        let mut dirty = false;
        if s && self.store.screen_granted.as_deref() != Some(&req) {
            self.store.screen_granted = Some(req.clone());
            dirty = true;
        }
        if a && self.store.ax_granted.as_deref() != Some(&req) {
            self.store.ax_granted = Some(req);
            dirty = true;
        }
        if dirty {
            self.save();
        }
    }

    pub fn perm_state(&self, k: Kind) -> StepState {
        let Some((s, a)) = self.perms else { return StepState::Done };
        let on = if k == Kind::Screen { s } else { a };
        if on {
            return StepState::Done;
        }
        let granted = if k == Kind::Screen { &self.store.screen_granted } else { &self.store.ax_granted };
        if let (Some(g), Some(now)) = (granted, &self.req)
            && g != now
        {
            return StepState::Stale;
        }
        if granted.is_some() && self.asked[idx(k)].is_none() {
            return StepState::Revoked;
        }
        if self.asked[idx(k)].is_some() {
            return StepState::Waiting;
        }
        StepState::Todo
    }

    fn waited_long(&self, k: Kind) -> bool {
        self.asked[idx(k)].is_some_and(|t| t.elapsed() >= ASK_WAIT)
    }

    fn restart_text() -> &'static str {
        "Restart otherhand now"
    }

    /// The list for this computer, in the order to do them. Steps that do not exist on this system are left out.
    pub fn steps(&self) -> Vec<StepView> {
        let mut v = Vec::new();
        if let InstallState::NotInstalled { running_from } = &self.install
            && !self.install_skipped
        {
            let mac = self.perms.is_some();
            v.push(StepView {
                step: Step::Install,
                state: StepState::Todo,
                title: if mac { "Put otherhand in Applications" } else { "Put otherhand in its own folder" },
                short: if mac {
                    "Copy otherhand to Applications. macOS then keeps the permissions you give it."
                } else {
                    "Copy otherhand to its own folder. The firewall rule keeps working if you delete the download."
                },
                what: if mac {
                    format!("otherhand is running from {running_from}. macOS runs apps from Downloads in a locked, temporary place, and then forgets what you allowed. One click copies it to Applications and opens it from there.")
                } else {
                    format!("otherhand is running from {running_from}. One click copies it to its own folder and adds it to the Start menu, so the firewall rule and starting with Windows keep working if you delete the download.")
                },
                help: String::new(),
                button: Some(if mac { "Install in Applications".into() } else { "Install".into() }),
                second: Some("Not now".into()),
            });
        }
        if self.perms.is_some() {
            if self.host {
                let ln = self.store.local_network_asked;
                v.push(StepView {
                    step: Step::LocalNetwork,
                    state: if ln { StepState::Done } else { StepState::Todo },
                    title: "Local network",
                    short: "Let otherhand find your other computers on this Wi-Fi. Choose Allow when macOS asks.",
                    what: "macOS asks once whether otherhand may talk to other computers on your Wi-Fi. Choose Allow. Without it this Mac cannot see your other devices at home (over Tailscale it still can).".into(),
                    help: if ln { "If you chose Don't Allow: System Settings > Privacy & Security > Local Network > switch otherhand on.".into() } else { String::new() },
                    button: Some(if ln { "Open Local Network settings".into() } else { "Ask macOS now".into() }),
                    second: None,
                });
                for k in [Kind::Screen, Kind::Accessibility] {
                    v.push(self.perm_view(k));
                }
            }
        } else if self.host {
            let (state, what) = match self.fw {
                FwState::Open => (StepState::Done, "Windows lets other devices reach otherhand on this PC.".to_string()),
                FwState::Missing => (
                    StepState::Todo,
                    "Windows blocks other computers from reaching a new program until you allow it. One click adds a rule for otherhand. Windows then asks \"Do you want to allow this app to make changes?\": choose Yes.".to_string(),
                ),
                FwState::Unknown => (StepState::Todo, "otherhand could not check the Windows Firewall. Press the button to add the rule; Windows asks for permission once.".to_string()),
            };
            v.push(StepView {
                step: Step::Firewall,
                state,
                title: "Allow otherhand through the Windows Firewall",
                short: if state == StepState::Done { "Your other devices can reach this PC." } else { "Let your other devices reach this PC. Windows asks once: choose Yes." },
                what,
                help: String::new(),
                button: (state != StepState::Done).then(|| "Allow otherhand".to_string()),
                second: None,
            });
            let on = self.bg == Some(true);
            v.push(StepView {
                step: Step::Background,
                state: if on { StepState::Done } else { StepState::Todo },
                title: "Stay ready in the background",
                short: if on { "This PC stays reachable when its window is closed." } else { "Keep otherhand running when you close its window." },
                what: if on {
                    "otherhand starts with Windows and keeps running with no window, so your other devices can reach this PC even when the window is closed. Open otherhand again to see the window.".into()
                } else {
                    "Without this, other devices can reach this PC only while the otherhand window is open. This starts otherhand with Windows, with no window and no black box, and keeps it running when you close the window.".into()
                },
                help: String::new(),
                button: Some(if on { "Switch off".into() } else { "Stay ready".into() }),
                second: None,
            });
        }
        v
    }

    fn perm_view(&self, k: Kind) -> StepView {
        let state = self.perm_state(k);
        let (step, title, what, pane) = match k {
            Kind::Screen => (
                Step::ScreenRecording,
                "Screen Recording",
                "Lets otherhand show this Mac's screen to your other devices.",
                "System Settings > Privacy & Security > Screen & System Audio Recording. Switch otherhand on in the top list, \"Screen & System Audio Recording\" (not in the \"System Audio Recording Only\" list below it).",
            ),
            Kind::Accessibility => (
                Step::Accessibility,
                "Accessibility",
                "Lets otherhand move the pointer and type when you control this Mac from another device.",
                "System Settings > Privacy & Security > Accessibility. Switch otherhand on.",
            ),
        };
        let (what, help, button, second) = match state {
            StepState::Done => (what.to_string(), String::new(), None, None),
            StepState::Todo => (what.to_string(), pane.to_string(), Some("Open settings".to_string()), None),
            StepState::Waiting => {
                let long = self.waited_long(k);
                (
                    what.to_string(),
                    if long {
                        "Still off. If the switch already looks on, macOS is holding an old entry: press \"Clear and ask again\". macOS may also want otherhand restarted before it counts the switch.".to_string()
                    } else {
                        format!("Waiting for you to switch it on. {pane}")
                    },
                    if long { Some("Clear and ask again".to_string()) } else { Some("Open settings".to_string()) },
                    if k == Kind::Screen && long { Some(Self::restart_text().to_string()) } else { None },
                )
            }
            StepState::Stale => (
                "otherhand was updated since you switched this on. macOS still lists the old copy and ignores it. otherhand clears that entry for you; then switch the new one on.".to_string(),
                pane.to_string(),
                Some("Clear the old entry and switch on".to_string()),
                None,
            ),
            StepState::Revoked => (
                "This was on and is off now (someone switched it off, or macOS reset it).".to_string(),
                pane.to_string(),
                Some("Open settings".to_string()),
                None,
            ),
        };
        let short = match (state, k) {
            (StepState::Waiting, _) => "Switch it on in System Settings. otherhand notices by itself.",
            (StepState::Stale, _) => "otherhand was updated. Clear the old entry, then switch the new one on.",
            (StepState::Revoked, _) => "This was on and is off now. Switch it on again.",
            (_, Kind::Screen) => "Let your other devices see this Mac's screen.",
            (_, Kind::Accessibility) => "Let your other devices move the pointer and type here.",
        };
        StepView { step, state, title, short, what, help, button, second }
    }

    /// Used by the tests (the screens ask per step instead).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn all_done(&self) -> bool {
        self.steps().iter().all(|s| s.state == StepState::Done) && !self.has_install_prompt()
    }

    pub fn has_install_prompt(&self) -> bool {
        matches!(self.install, InstallState::NotInstalled { .. }) && !self.install_skipped
    }

    /// Windows: is the "start with Windows, in the background" switch on?
    pub fn background_on(&self) -> bool {
        self.bg == Some(true)
    }

    /// For pictures only: make a pending request look a few seconds old.
    pub fn demo_age(&mut self) {
        for a in self.asked.iter_mut().flatten() {
            if let Some(t) = a.checked_sub(Duration::from_secs(8)) {
                *a = t;
            }
        }
    }

    /// Used by the tests (the screens show each step's own line).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn note(&self) -> Option<&str> {
        self.note.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(10)).map(|(n, _)| n.as_str())
    }

    pub fn error(&self, step: Step) -> Option<&str> {
        self.error.iter().find(|(s, _)| *s == step).map(|(_, e)| e.as_str())
    }

    /// True while something should be re-checked quickly (a switch is being waited for).
    pub fn waiting(&self) -> bool {
        self.asked.iter().any(|a| a.is_some()) && self.perms.is_some_and(|p| !(p.0 && p.1)) || self.relaunch_at.is_some()
    }

    /// Check the system. Call about every 16 ms; it only looks every second (every 5 s when all is well).
    pub fn poll(&mut self) -> Poll {
        let mut out = Poll::default();
        if let Some(t) = self.relaunch_at
            && Instant::now() >= t
        {
            self.relaunch_at = None;
            out.relaunch = true;
            return out;
        }
        let quiet = self.perms.is_none_or(|p| p.0 && p.1) && self.fw != FwState::Missing;
        let every = if quiet { Duration::from_secs(5) } else { Duration::from_secs(1) };
        if self.checked.is_some_and(|c| c.elapsed() < every) {
            return out;
        }
        self.checked = Some(Instant::now());
        self.refresh(&mut out);
        out
    }

    fn refresh(&mut self, out: &mut Poll) {
        let before = (self.perms, self.fw, self.bg);
        if let Some(now) = self.os.perms() {
            if let Some(old) = self.perms {
                for (k, was, is) in [(Kind::Screen, old.0, now.0), (Kind::Accessibility, old.1, now.1)] {
                    if is && !was {
                        self.on_granted(k, out);
                    }
                    if !is && was {
                        self.saw_off[idx(k)] = true;
                    }
                }
            }
            self.perms = Some(now);
        }
        self.fw = self.os.firewall();
        self.bg = self.os.background_enabled();
        self.record_grants();
        // A grant that no longer applies is fixed once without being asked: clear the stale entry.
        for k in [Kind::Screen, Kind::Accessibility] {
            if self.host && self.perm_state(k) == StepState::Stale && !self.fixed[idx(k)] && self.asked[idx(k)].is_none() {
                self.fixed[idx(k)] = true;
                self.clear_and_ask(k);
                out.changed = true;
            }
        }
        if before != (self.perms, self.fw, self.bg) {
            out.changed = true;
        }
    }

    fn on_granted(&mut self, k: Kind, out: &mut Poll) {
        let what = match k {
            Kind::Screen => "Screen Recording is on.",
            Kind::Accessibility => "Accessibility is on.",
        };
        self.note = Some((what.to_string(), Instant::now()));
        self.asked[idx(k)] = None;
        out.changed = true;
        // macOS hands a program real screen pictures only after it restarts. Once per identity.
        if k == Kind::Screen && self.store.relaunched_for.as_deref() != self.req.as_deref().or(Some("")) {
            self.store.relaunched_for = self.req.clone().or(Some(String::new()));
            self.save();
            self.note = Some(("Screen Recording is on. Restarting otherhand so macOS applies it…".to_string(), Instant::now()));
            self.os.relaunch();
            self.relaunch_at = Some(Instant::now() + Duration::from_millis(1500));
        }
    }

    fn clear_and_ask(&mut self, k: Kind) {
        match self.os.reset(k) {
            Ok(()) => {}
            Err(e) => {
                let s = if k == Kind::Screen { Step::ScreenRecording } else { Step::Accessibility };
                self.error.push((s, format!("otherhand could not clear its old entry ({e}). In System Settings, select the otherhand entries in that list and press the minus (-) button, then press the button again.")));
            }
        }
        self.os.request(k);
        self.os.open_pane(k);
        self.asked[idx(k)] = Some(Instant::now());
        // The old identity is forgotten: whatever the person switches on next belongs to this build.
        let slot = if k == Kind::Screen { &mut self.store.screen_granted } else { &mut self.store.ax_granted };
        *slot = None;
        self.save();
    }

    /// The main button of a step.
    pub fn press(&mut self, step: Step) -> Poll {
        let mut out = Poll { changed: true, relaunch: false };
        self.error.clear();
        match step {
            Step::Install => match self.os.install() {
                Ok(()) => out.relaunch = true,
                Err(e) => self.error.push((Step::Install, format!("Could not install: {e}. You can keep using otherhand from where it is, with \"Not now\"."))),
            },
            Step::LocalNetwork => {
                if self.store.local_network_asked {
                    self.os.open_local_network_pane();
                } else {
                    self.os.trigger_local_network();
                    self.store.local_network_asked = true;
                    self.save();
                }
            }
            Step::ScreenRecording | Step::Accessibility => {
                let k = if step == Step::ScreenRecording { Kind::Screen } else { Kind::Accessibility };
                match self.perm_state(k) {
                    StepState::Stale => self.clear_and_ask(k),
                    StepState::Waiting if self.waited_long(k) => self.clear_and_ask(k),
                    _ => {
                        self.os.request(k);
                        self.os.open_pane(k);
                        self.asked[idx(k)] = Some(Instant::now());
                    }
                }
            }
            Step::Firewall => match self.os.add_firewall_rule() {
                Ok(()) => self.fw = self.os.firewall(),
                Err(e) => self.error.push((Step::Firewall, e)),
            },
            Step::Background => {
                let on = self.bg == Some(true);
                match self.os.set_background(!on) {
                    Ok(()) => self.bg = self.os.background_enabled(),
                    Err(e) => self.error.push((Step::Background, e)),
                }
            }
        }
        self.checked = None;
        out
    }

    /// The quieter second button of a step.
    pub fn press_second(&mut self, step: Step) -> Poll {
        let mut out = Poll { changed: true, relaunch: false };
        match step {
            Step::Install => self.install_skipped = true,
            Step::ScreenRecording => {
                self.os.relaunch();
                out.relaunch = true;
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct World {
        perms: Option<(bool, bool)>,
        req: Option<String>,
        log: Vec<String>,
        reset_fails: bool,
        fw: Option<FwState>,
        bg: bool,
        install: Option<InstallState>,
    }

    struct Fake(Rc<RefCell<World>>);

    impl Os for Fake {
        fn perms(&self) -> Option<(bool, bool)> {
            self.0.borrow().perms
        }
        fn requirement(&self) -> Option<String> {
            self.0.borrow().req.clone()
        }
        fn reset(&self, k: Kind) -> Result<(), String> {
            let mut w = self.0.borrow_mut();
            w.log.push(format!("reset {k:?}"));
            if w.reset_fails { Err("no tccutil".into()) } else { Ok(()) }
        }
        fn request(&self, k: Kind) {
            self.0.borrow_mut().log.push(format!("request {k:?}"));
        }
        fn open_pane(&self, k: Kind) {
            self.0.borrow_mut().log.push(format!("open {k:?}"));
        }
        fn trigger_local_network(&self) {
            self.0.borrow_mut().log.push("local network".into());
        }
        fn open_local_network_pane(&self) {
            self.0.borrow_mut().log.push("open local network".into());
        }
        fn install_state(&self) -> InstallState {
            self.0.borrow().install.clone().unwrap_or(InstallState::Installed)
        }
        fn install(&self) -> Result<(), String> {
            self.0.borrow_mut().log.push("install".into());
            Ok(())
        }
        fn relaunch(&self) {
            self.0.borrow_mut().log.push("relaunch".into());
        }
        fn firewall(&self) -> FwState {
            self.0.borrow().fw.unwrap_or(FwState::Unknown)
        }
        fn add_firewall_rule(&self) -> Result<(), String> {
            let mut w = self.0.borrow_mut();
            w.log.push("add rule".into());
            w.fw = Some(FwState::Open);
            Ok(())
        }
        fn background_enabled(&self) -> Option<bool> {
            Some(self.0.borrow().bg)
        }
        fn set_background(&self, on: bool) -> Result<(), String> {
            self.0.borrow_mut().bg = on;
            Ok(())
        }
    }

    /// The person already answered macOS's Local Network question.
    fn ln_done(d: &tempfile::TempDir) {
        std::fs::write(d.path().join("ready.txt"), "local_network_asked=1\n").unwrap();
    }

    fn mac(req: &str, perms: (bool, bool)) -> (Rc<RefCell<World>>, tempfile::TempDir) {
        let w = Rc::new(RefCell::new(World { perms: Some(perms), req: Some(req.into()), ..Default::default() }));
        (w, tempfile::tempdir().unwrap())
    }

    fn make(w: &Rc<RefCell<World>>, dir: &tempfile::TempDir) -> Readiness {
        Readiness::new(Box::new(Fake(w.clone())), dir.path(), true)
    }

    #[test]
    fn a_fresh_mac_lists_the_steps_in_order_and_the_first_is_not_done() {
        let (w, d) = mac("req-A", (false, false));
        let r = make(&w, &d);
        let steps: Vec<Step> = r.steps().iter().map(|s| s.step).collect();
        assert_eq!(steps, vec![Step::LocalNetwork, Step::ScreenRecording, Step::Accessibility]);
        assert_eq!(r.perm_state(Kind::Screen), StepState::Todo);
        assert!(!r.all_done());
        let sr = &r.steps()[1];
        assert!(sr.help.contains("top list"), "tells which list: {}", sr.help);
        assert!(sr.help.contains("System Audio Recording Only"));
    }

    #[test]
    fn pressing_the_button_asks_macos_and_opens_the_exact_page() {
        let (w, d) = mac("req-A", (false, false));
        let mut r = make(&w, &d);
        r.press(Step::ScreenRecording);
        assert_eq!(w.borrow().log, vec!["request Screen", "open Screen"]);
        assert_eq!(r.perm_state(Kind::Screen), StepState::Waiting);
        r.press(Step::Accessibility);
        assert!(w.borrow().log.contains(&"open Accessibility".to_string()));
    }

    #[test]
    fn a_granted_screen_switch_restarts_the_app_once_and_never_in_a_loop() {
        let (w, d) = mac("req-A", (false, false));
        let mut r = make(&w, &d);
        r.press(Step::ScreenRecording);
        w.borrow_mut().perms = Some((true, false));
        let p = r.poll();
        assert!(p.changed);
        assert!(w.borrow().log.contains(&"relaunch".to_string()), "a restart is scheduled");
        assert!(r.note().unwrap().contains("Restarting"));
        // The restarted app runs (the person later switched it off and on again): same identity, no second restart.
        w.borrow_mut().log.clear();
        w.borrow_mut().perms = Some((false, false));
        let mut r2 = make(&w, &d);
        r2.press(Step::ScreenRecording);
        w.borrow_mut().perms = Some((true, false));
        r2.poll();
        let relaunches = w.borrow().log.iter().filter(|l| *l == "relaunch").count();
        assert_eq!(relaunches, 0, "the same identity is not restarted twice");
        assert!(r2.note().unwrap().contains("Screen Recording is on"));
    }

    #[test]
    fn accessibility_alone_does_not_restart() {
        let (w, d) = mac("req-A", (true, false));
        ln_done(&d);
        let mut r = make(&w, &d);
        r.press(Step::Accessibility);
        w.borrow_mut().perms = Some((true, true));
        r.poll();
        assert!(!w.borrow().log.contains(&"relaunch".to_string()));
        assert!(r.note().unwrap().contains("Accessibility"));
        assert!(r.all_done());
    }

    #[test]
    fn an_update_that_changes_the_identity_is_seen_and_the_old_entry_cleared() {
        let (w, d) = mac("cdhash-1", (true, true));
        ln_done(&d);
        let r = make(&w, &d);
        assert!(r.all_done());
        drop(r);
        // The app is updated (ad-hoc build: a new identity) and macOS now says no.
        w.borrow_mut().req = Some("cdhash-2".into());
        w.borrow_mut().perms = Some((false, false));
        let mut r = make(&w, &d);
        assert_eq!(r.perm_state(Kind::Screen), StepState::Stale);
        assert_eq!(r.perm_state(Kind::Accessibility), StepState::Stale);
        let v = r.steps();
        assert!(v.iter().any(|s| s.what.contains("updated")), "says why in words");
        let p = r.poll();
        assert!(p.changed);
        let log = w.borrow().log.clone();
        for want in ["reset Screen", "request Screen", "open Screen", "reset Accessibility", "open Accessibility"] {
            assert!(log.contains(&want.to_string()), "{want} in {log:?}");
        }
        assert_eq!(r.perm_state(Kind::Screen), StepState::Waiting);
        // Not done twice.
        w.borrow_mut().log.clear();
        r.checked = None;
        r.poll();
        assert!(!w.borrow().log.iter().any(|l| l.starts_with("reset")));
    }

    #[test]
    fn the_same_certificate_keeps_the_grant_across_an_update() {
        // Cert-anchored identity: the requirement text is the same in the new build, and macOS keeps saying yes.
        let (w, d) = mac("cert-leaf-X", (true, true));
        ln_done(&d);
        drop(make(&w, &d));
        let r = make(&w, &d);
        assert!(r.all_done());
        assert!(w.borrow().log.is_empty(), "nothing is cleared or asked");
    }

    #[test]
    fn a_switch_turned_off_is_called_revoked_not_new() {
        let (w, d) = mac("req-A", (true, true));
        drop(make(&w, &d));
        w.borrow_mut().perms = Some((false, true));
        let r = make(&w, &d);
        assert_eq!(r.perm_state(Kind::Screen), StepState::Revoked);
    }

    #[test]
    fn still_off_after_waiting_offers_clear_and_restart() {
        let (w, d) = mac("req-A", (false, true));
        let mut r = make(&w, &d);
        r.press(Step::ScreenRecording);
        r.asked[0] = Some(Instant::now() - ASK_WAIT - Duration::from_secs(1));
        let v = r.steps();
        let sr = v.iter().find(|s| s.step == Step::ScreenRecording).unwrap();
        assert_eq!(sr.button.as_deref(), Some("Clear and ask again"));
        assert_eq!(sr.second.as_deref(), Some("Restart otherhand now"));
        assert!(sr.help.contains("old entry"));
        w.borrow_mut().log.clear();
        r.press(Step::ScreenRecording);
        assert!(w.borrow().log.contains(&"reset Screen".to_string()));
        let p = r.press_second(Step::ScreenRecording);
        assert!(p.relaunch);
    }

    #[test]
    fn if_clearing_fails_the_screen_says_how_to_do_it_by_hand() {
        let (w, d) = mac("cdhash-1", (true, true));
        drop(make(&w, &d));
        {
            let mut x = w.borrow_mut();
            x.req = Some("cdhash-2".into());
            x.perms = Some((false, false));
            x.reset_fails = true;
        }
        let mut r = make(&w, &d);
        r.poll();
        assert!(r.error(Step::ScreenRecording).unwrap().contains("minus"));
    }

    #[test]
    fn the_install_step_comes_first_and_can_be_skipped() {
        let (w, d) = mac("req-A", (true, true));
        w.borrow_mut().install = Some(InstallState::NotInstalled { running_from: "Downloads".into() });
        let mut r = make(&w, &d);
        assert_eq!(r.steps()[0].step, Step::Install);
        assert!(r.has_install_prompt());
        r.press_second(Step::Install);
        assert!(!r.has_install_prompt());
        let mut r = make(&w, &d);
        let p = r.press(Step::Install);
        assert!(p.relaunch, "the installed copy is started and this one ends");
        assert!(w.borrow().log.contains(&"install".to_string()));
    }

    #[test]
    fn the_windows_list_has_the_firewall_and_the_background_step() {
        let w = Rc::new(RefCell::new(World { fw: Some(FwState::Missing), ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let mut r = make(&w, &d);
        let steps: Vec<Step> = r.steps().iter().map(|s| s.step).collect();
        assert_eq!(steps, vec![Step::Firewall, Step::Background]);
        assert!(r.steps()[0].what.contains("Do you want to allow this app to make changes"));
        r.press(Step::Firewall);
        assert_eq!(r.steps()[0].state, StepState::Done);
        r.press(Step::Background);
        assert_eq!(r.steps()[1].state, StepState::Done);
        assert!(r.all_done());
        r.press(Step::Background);
        assert_eq!(r.steps()[1].state, StepState::Todo);
    }

    #[test]
    fn a_device_that_cannot_be_controlled_has_nothing_to_set_up() {
        let (w, d) = mac("req-A", (false, false));
        let r = Readiness::new(Box::new(Fake(w)), d.path(), false);
        assert!(r.steps().is_empty());
    }

    #[test]
    fn the_store_round_trips() {
        let s = Store { screen_granted: Some("a b".into()), ax_granted: None, relaunched_for: Some("x".into()), local_network_asked: true };
        assert_eq!(Store::parse(&s.render()), s);
    }
}
