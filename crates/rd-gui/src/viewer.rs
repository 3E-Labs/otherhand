//! The live window for one device: the remote screen, mouse, scroll, keys and
//! clipboard text, with a slim bar on top. It runs as its own process (the main
//! window starts it with `--view NAME`), so a problem here never touches the
//! main window or the host.

use crate::plain::Plain;
use crate::theme::{self, ERROR, INK_SOFT as MUTED, SIGNAL, primary, title as title_t};
use crate::engine::{self, Cmd, Live, Note};
use crate::gfx::Gui;
use crate::shell::{Ev, FrameBuf, Handler, Shell, from_bgra, pack};
use egui::{Align, Color32, Frame, Layout, Margin, RichText, Vec2};
use rd_core::Perms;
use rd_core::frame::Canvas;
use rd_core::proto::{Button, C2H, Monitor};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::watch;

/// Height of the bar on top, in points.
const STRIP_PT: f32 = 44.0;

enum VState {
    Connecting,
    Live,
    Ended(Plain),
}

pub struct ViewerApp {
    gui: Option<Gui>,
    rt: Option<Runtime>,
    home: rd_core::store::Home,
    device: String,
    live: Option<Live>,
    state: VState,
    canvas: Option<Arc<Mutex<Canvas>>>,
    frames: Option<watch::Receiver<u64>>,
    shown: u64,
    host_name: String,
    granted: Perms,
    monitors: Vec<Monitor>,
    monitor: u32,
    size_px: (u32, u32),
    ppp: f32,
    grabbing: bool,
    in_strip: bool,
    pending_motion: Option<(i32, i32)>,
    last_motion: Option<(i32, i32)>,
    scroll_acc: (f32, f32),
    warn: Option<(String, Instant)>,
    title_set: bool,
    manual: Option<Manual>,
    started: Instant,
    pending_close: bool,
    pending_reconnect: bool,
    /// When the session last ended: Connect again waits a moment, so a refusal is not hammered.
    ended_at: Option<Instant>,
    pending_manual: Option<Manual>,
    pending_monitor: Option<u32>,
}

#[derive(Clone, Copy)]
enum Manual {
    SendClipboard,
    GetClipboard,
}

impl ViewerApp {
    pub fn new(home: rd_core::store::Home, device: String) -> anyhow::Result<ViewerApp> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().thread_name("otherhand-net").build()?;
        let live = engine::connect(&rt, home.dir.clone(), device.clone());
        Ok(ViewerApp::blank(Some(rt), home, device, Some(live)))
    }

    fn blank(rt: Option<Runtime>, home: rd_core::store::Home, device: String, live: Option<Live>) -> ViewerApp {
        ViewerApp {
            gui: Some(Gui::new()),
            rt,
            home,
            device,
            live,
            state: VState::Connecting,
            canvas: None,
            frames: None,
            shown: u64::MAX,
            host_name: String::new(),
            granted: Perms::empty(),
            monitors: vec![],
            monitor: 0,
            size_px: (1, 1),
            ppp: 1.0,
            grabbing: false,
            in_strip: false,
            pending_motion: None,
            last_motion: None,
            scroll_acc: (0.0, 0.0),
            warn: None,
            title_set: false,
            manual: None,
            started: Instant::now(),
            pending_close: false,
            pending_reconnect: false,
            ended_at: None,
            pending_manual: None,
            pending_monitor: None,
        }
    }

    /// Made-up live state with a test picture, for `--screenshot viewer`.
    pub fn demo() -> Box<dyn Handler> {
        let mut v = ViewerApp::blank(None, rd_core::store::Home { dir: std::env::temp_dir() }, "3E PC".into(), None);
        let (w, h) = (1920u32, 1080u32);
        let mut bgra = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                bgra[i] = (40 + y * 90 / h) as u8;
                bgra[i + 1] = (30 + x * 60 / w) as u8;
                bgra[i + 2] = (70 + x * 100 / w) as u8;
            }
        }
        for y in 80..140 {
            for x in 100..700 {
                let i = ((y * w + x) * 4) as usize;
                bgra[i..i + 3].copy_from_slice(&[240, 240, 240]);
            }
        }
        v.canvas = Some(Arc::new(Mutex::new(Canvas { width: w, height: h, bgra, seq: 1, ready: true })));
        v.state = VState::Live;
        v.host_name = "3E PC".into();
        v.granted = Perms::all();
        Box::new(v)
    }

    /// Made-up "could not connect" state, for `--screenshot viewer-ended`.
    pub fn demo_ended() -> Box<dyn Handler> {
        let mut v = ViewerApp::blank(None, rd_core::store::Home { dir: std::env::temp_dir() }, "3E PC".into(), None);
        v.state = VState::Ended(crate::plain::explain("closed by peer: 0", crate::plain::Where::Connect, Some("3E PC")));
        v.ended_at = Some(Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now));
        Box::new(v)
    }

    fn live(&self) -> bool {
        matches!(self.state, VState::Live)
    }

    fn strip_px(&self) -> f32 {
        (STRIP_PT * self.ppp).round()
    }

    fn remote_size(&self) -> Option<(u32, u32)> {
        let c = self.canvas.as_ref()?.lock().ok()?;
        if c.ready && c.width > 0 { Some((c.width, c.height)) } else { None }
    }

    /// Window position to a remote pixel, if there is a picture.
    fn to_remote(&self, x: f32, y: f32) -> Option<(i32, i32)> {
        let (rw, rh) = self.remote_size()?;
        let top = self.strip_px();
        let (ww, wh) = (self.size_px.0, (self.size_px.1 as f32 - top).max(1.0) as u32);
        Some(rd_platform::view_math::to_remote(x as i32, (y - top) as i32, ww, wh, rw, rh))
    }

    fn send(&self, m: C2H) {
        if let Some(l) = &self.live {
            let _ = l.cmds.send(Cmd::Send(m));
        }
    }

    fn can_input(&self) -> bool {
        self.granted.contains(Perms::INPUT)
    }

    fn flush_motion(&mut self) {
        if let Some(p) = self.pending_motion.take()
            && self.last_motion != Some(p)
            && self.can_input()
        {
            self.last_motion = Some(p);
            self.send(C2H::PointerMove { x: p.0, y: p.1 });
        }
    }

    fn quit_soon(&mut self, sh: &mut dyn Shell) {
        if let Some(l) = &self.live {
            let _ = l.cmds.send(Cmd::Close);
        }
        // Give the goodbye a moment to leave, so the host's banner goes away at once.
        std::thread::sleep(Duration::from_millis(350));
        sh.quit();
    }

    fn drain(&mut self, sh: &mut dyn Shell) {
        let Some(live) = &self.live else { return };
        let notes: Vec<Note> = live.notes.try_iter().collect();
        for n in notes {
            match n {
                Note::Connected { host_name, granted, monitors, canvas, frames } => {
                    self.host_name = host_name;
                    self.granted = granted;
                    self.monitors = monitors;
                    self.canvas = Some(canvas);
                    self.frames = Some(frames);
                    self.state = VState::Live;
                    self.title_set = false;
                }
                Note::RemoteClipboard(t) => {
                    if !t.is_empty() {
                        sh.clipboard_set(&t);
                        if matches!(self.manual, Some(Manual::GetClipboard)) {
                            self.warn = Some((format!("Copied {} characters from {}.", t.chars().count(), self.host_name), Instant::now()));
                        }
                    }
                    self.manual = None;
                }
                Note::Warn(t) => self.warn = Some((t, Instant::now())),
                Note::Ended(reason) => {
                    self.state = VState::Ended(reason);
                    self.ended_at = Some(Instant::now());
                    self.grabbing = false;
                }
            }
        }
        if !self.title_set && self.live() {
            sh.set_title(&format!("{} - otherhand", self.host_name));
            self.title_set = true;
        }
    }

    fn reconnect(&mut self) {
        if let Some(rt) = &self.rt {
            self.live = Some(engine::connect(rt, self.home.dir.clone(), self.device.clone()));
            self.state = VState::Connecting;
            self.canvas = None;
            self.frames = None;
            self.shown = u64::MAX;
            self.started = Instant::now();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let mut disconnect = false;
        let mut reconnect = false;
        let mut manual = None;
        let mut select_monitor = None;
        let strip = Frame::new().fill(theme::PAPER).inner_margin(Margin::symmetric(12, 6));
        egui::Panel::top("bar").exact_size(STRIP_PT).frame(strip).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                match &self.state {
                    VState::Connecting => {
                        ui.spinner();
                        ui.label(RichText::new(format!("Connecting to {}…", self.device)).color(MUTED));
                    }
                    VState::Live => {
                        dot(ui, SIGNAL);
                        ui.label(RichText::new(self.host_name.clone()).strong());
                        if !self.can_input() {
                            ui.label(RichText::new("view only").color(MUTED));
                        }
                    }
                    VState::Ended(_) => {
                        dot(ui, ERROR);
                        ui.label(RichText::new(self.device.clone()).strong());
                    }
                }
                if let Some((t, at)) = &self.warn
                    && at.elapsed() < Duration::from_secs(6)
                {
                    ui.label(RichText::new(t.clone()).small().color(MUTED));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Disconnect").clicked() {
                        disconnect = true;
                    }
                    if self.live() && self.granted.contains(Perms::CLIPBOARD_TEXT) {
                        if ui.button("Get its clipboard").clicked() {
                            manual = Some(Manual::GetClipboard);
                        }
                        if ui.button("Send my clipboard").clicked() {
                            manual = Some(Manual::SendClipboard);
                        }
                    }
                    if self.live() && self.monitors.len() > 1 {
                        let mut cur = self.monitor;
                        egui::ComboBox::from_id_salt("monitor")
                            .selected_text(format!("Screen {}", cur + 1))
                            .show_ui(ui, |ui| {
                                for m in &self.monitors {
                                    ui.selectable_value(&mut cur, m.index, format!("Screen {}", m.index + 1));
                                }
                            });
                        if cur != self.monitor {
                            select_monitor = Some(cur);
                        }
                    }
                });
            });
        });
        egui::CentralPanel::default_margins().frame(Frame::NONE).show(ui, |ui| match &self.state {
            VState::Live => {}
            VState::Connecting => {
                let r = ui.max_rect();
                ui.painter().rect_filled(r, 0.0, theme::PAPER_2);
                ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink2(Vec2::new(r.width() * 0.25, r.height() * 0.4))), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(title_t(format!("Connecting to {}…", self.device), 22.0));
                        ui.label(RichText::new("If this takes long, check that the other computer has otherhand open and both are online.").color(MUTED));
                    });
                });
            }
            VState::Ended(reason) => {
                let r = ui.max_rect();
                ui.painter().rect_filled(r, 0.0, theme::PAPER_2);
                ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink2(Vec2::new(r.width() * 0.2, r.height() * 0.3))), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(title_t("Not connected", 24.0));
                        crate::app::show_plain(ui, reason, theme::Tone::Error);
                        {
                            let wait = self.ended_at.map(|t| 3u64.saturating_sub(t.elapsed().as_secs())).unwrap_or(0);
                            if wait > 0 {
                                ui.ctx().request_repaint_after(Duration::from_millis(500));
                            }
                            let label = if wait > 0 { format!("Connect again ({wait})") } else { "Connect again".to_string() };
                            if ui.add_enabled(wait == 0, primary(&label)).clicked() {
                                reconnect = true;
                            }
                        }
                    });
                });
            }
        });
        if disconnect {
            self.manual = None;
            self.pending_close = true;
        }
        if reconnect {
            self.pending_reconnect = true;
        }
        self.pending_manual = manual;
        self.pending_monitor = select_monitor;
    }
}

impl Handler for ViewerApp {
    fn event(&mut self, ev: Ev, sh: &mut dyn Shell) {
        let top = self.strip_px();
        match &ev {
            Ev::Close => {
                self.quit_soon(sh);
                return;
            }
            Ev::Resize { w, h, scale } => {
                self.size_px = (*w, *h);
                self.ppp = *scale;
            }
            Ev::Motion { x, y } => {
                let in_picture = *y >= top;
                if self.live() && (in_picture || self.grabbing) {
                    self.pending_motion = self.to_remote(*x, *y);
                }
                // The bar only needs the pointer while it is over the bar.
                if !in_picture && !self.grabbing {
                    self.in_strip = true;
                } else if self.in_strip && in_picture {
                    self.in_strip = false;
                    if let Some(g) = &mut self.gui {
                        g.feed(&Ev::Leave, sh);
                    }
                    sh.redraw();
                    return;
                } else {
                    return;
                }
            }
            Ev::Button { button, down, x, y } => {
                let in_picture = *y >= top;
                if self.live() && (in_picture || self.grabbing) {
                    if *down {
                        self.grabbing = true;
                    }
                    self.pending_motion = self.to_remote(*x, *y);
                    self.flush_motion();
                    if self.can_input() {
                        self.send(C2H::PointerButton { button: *button, down: *down });
                    }
                    if !*down {
                        self.grabbing = false;
                    }
                    return;
                }
            }
            Ev::Scroll { dx, dy } => {
                if self.live() && self.can_input() {
                    self.scroll_acc.0 += *dx;
                    self.scroll_acc.1 += *dy;
                    let (sx, sy) = (self.scroll_acc.0.trunc(), self.scroll_acc.1.trunc());
                    self.scroll_acc.0 -= sx;
                    self.scroll_acc.1 -= sy;
                    if sx != 0.0 || sy != 0.0 {
                        // The shared convention: positive y is down.
                        self.send(C2H::Scroll { dx: -(sx as i32), dy: -(sy as i32) });
                    }
                    return;
                }
            }
            Ev::Key { sym, down, repeat, mods, .. } => {
                if self.live() && self.can_input() {
                    if let Some(k) = *sym {
                        let command = mods.logo || mods.ctrl;
                        let letter = if k < 128 { (k as u8 as char).to_ascii_lowercase() } else { '\0' };
                        if *down && !*repeat && command && self.granted.contains(Perms::CLIPBOARD_TEXT) {
                            match letter {
                                // Paste: the remote gets this computer's clipboard first.
                                'v' => {
                                    if let Some(t) = sh.clipboard_get()
                                        && !t.is_empty()
                                    {
                                        self.send(C2H::ClipboardSet { text: t });
                                    }
                                }
                                // Copy or cut: bring the remote clipboard back after the copy happened.
                                'c' | 'x' => {
                                    if let Some(l) = &self.live {
                                        let _ = l.cmds.send(Cmd::FetchClipboardSoon);
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.flush_motion();
                        self.send(C2H::Key { keysym: k, down: *down });
                    }
                    return;
                }
            }
            Ev::Text(_) => {
                if self.live() {
                    return;
                }
            }
            _ => {}
        }
        if let Some(g) = &mut self.gui {
            g.feed(&ev, sh);
        }
        sh.redraw();
    }

    fn tick(&mut self, sh: &mut dyn Shell) {
        self.drain(sh);
        self.flush_motion();
        let mut redraw = false;
        if let Some(f) = &self.frames {
            let seq = *f.borrow();
            if seq != self.shown {
                self.shown = seq;
                redraw = true;
            }
        }
        let connecting = matches!(self.state, VState::Connecting) && self.started.elapsed() < Duration::from_secs(60);
        let warn_live = self.warn.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(7));
        let Some(mut gui) = self.gui.take() else { return };
        if connecting || warn_live {
            gui.request_pass();
        }
        if gui.due() {
            gui.run(sh, |ui| self.ui(ui));
            redraw = true;
        }
        self.gui = Some(gui);
        if redraw {
            sh.redraw();
        }
        // Things the bar asked for.
        if self.pending_close {
            self.pending_close = false;
            self.quit_soon(sh);
        }
        if self.pending_reconnect {
            self.pending_reconnect = false;
            self.reconnect();
        }
        if let Some(m) = self.pending_manual.take() {
            match m {
                Manual::SendClipboard => {
                    if let Some(t) = sh.clipboard_get()
                        && !t.is_empty()
                    {
                        self.send(C2H::ClipboardSet { text: t.clone() });
                        self.warn = Some((format!("Sent {} characters to {}.", t.chars().count(), self.host_name), Instant::now()));
                    }
                }
                Manual::GetClipboard => {
                    self.manual = Some(Manual::GetClipboard);
                    self.send(C2H::ClipboardGet);
                }
            }
        }
        if let Some(i) = self.pending_monitor.take() {
            self.monitor = i;
            self.send(C2H::SelectMonitor { index: i });
            self.send(C2H::RequestKeyframe);
        }
    }

    fn paint(&mut self, fb: &mut FrameBuf) {
        fb.px.fill(pack(0xFA, 0xFA, 0xF8));
        if self.live()
            && let Some(c) = &self.canvas
            && let Ok(c) = c.lock()
            && c.ready
        {
            let top = self.strip_px() as u32;
            if fb.h > top + 2 {
                blit(fb, top, &c);
            }
        }
        if let Some(g) = &self.gui {
            g.paint(fb);
        }
    }
}

/// Draw the remote picture below the bar, scaled to fit and centred.
fn blit(fb: &mut FrameBuf, top: u32, c: &Canvas) {
    let (ww, wh) = (fb.w, fb.h - top);
    let (s, ox, oy) = rd_platform::view_math::fit(ww, wh, c.width, c.height);
    let (dw, dh) = (((c.width as f64 * s) as u32).min(ww), ((c.height as f64 * s) as u32).min(wh));
    if dw == 0 || dh == 0 || c.bgra.len() < (c.width * c.height * 4) as usize {
        return;
    }
    let xmap: Vec<u32> = (0..dw).map(|x| ((x as u64 * c.width as u64) / dw as u64) as u32).collect();
    for y in 0..dh {
        let sy = ((y as u64 * c.height as u64) / dh as u64) as usize;
        let src = &c.bgra[sy * c.width as usize * 4..(sy + 1) * c.width as usize * 4];
        let dst_start = ((top + oy as u32 + y) * fb.w + ox as u32) as usize;
        let dst = &mut fb.px[dst_start..dst_start + dw as usize];
        for (d, &sx) in dst.iter_mut().zip(&xmap) {
            let i = sx as usize * 4;
            *d = from_bgra(u32::from_le_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]]));
        }
    }
}

#[allow(dead_code)]
fn _unused(_: Button) {}

fn dot(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, c);
}
