//! The live window for one device: the remote screen, mouse, scroll, keys and
//! clipboard text, with a slim bar on top. It runs as its own process (the main
//! window starts it with `--view NAME`), so a problem here never touches the
//! main window or the host.

use crate::plain::Plain;
use crate::theme::{self, ACCENT, BUTTON_LINE, COBALT_50, ERROR, ERROR_50, INK, INK_SOFT as MUTED, LINE, PAPER, PAPER_2, PAPER_3, T_BODY, T_SMALL, T_TITLE, primary, title as title_t};
use crate::engine::{self, Cmd, Live, Note};
use crate::gfx::Gui;
use crate::shell::{Ev, FrameBuf, Handler, Shell, from_bgra, pack};
use egui::{Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2};
use rd_core::Perms;
use rd_core::frame::Canvas;
use rd_core::proto::{Button, C2H, Monitor};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::watch;

/// Height of the bar on top, in points. Its buttons are `BTN_H` high and the bar has 8 points above
/// and below them, so nothing can be cut off.
const STRIP_PT: f32 = 48.0;
const BTN_H: f32 = 32.0;

enum VState {
    Connecting,
    Live,
    Ended(Plain),
}

pub struct ViewerApp {
    gui: Option<Gui>,
    /// Kept so the network tasks live as long as the window does.
    #[allow(dead_code)]
    rt: Option<Runtime>,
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
    /// Test aid: draw the Clipboard menu open (for the screenshot).
    demo_menu: bool,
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
        Ok(ViewerApp::blank(Some(rt), device, Some(live)))
    }

    fn blank(rt: Option<Runtime>, device: String, live: Option<Live>) -> ViewerApp {
        ViewerApp {
            gui: Some(Gui::new()),
            rt,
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
            demo_menu: false,
            pending_manual: None,
            pending_monitor: None,
        }
    }

    /// Made-up live state with a test picture (a plain gradient, not a real screen).
    fn demo_live() -> ViewerApp {
        let mut v = ViewerApp::blank(None, "3E PC".into(), None);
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
        v.canvas = Some(Arc::new(Mutex::new(Canvas { width: w, height: h, bgra, seq: 1, ready: true })));
        v.state = VState::Live;
        v.host_name = "3E PC".into();
        v.granted = Perms::all();
        v
    }

    /// For `--screenshot viewer`. Two screens, so the screen picker shows too.
    pub fn demo() -> Box<dyn Handler> {
        let mut v = ViewerApp::demo_live();
        v.monitors = (0..2).map(|i| Monitor { index: i, name: format!("Display {}", i + 1), x: 1920 * i as i32, y: 0, width: 1920, height: 1080, primary: i == 0 }).collect();
        Box::new(v)
    }

    /// For `--screenshot viewer-menu`: the Clipboard menu open.
    pub fn demo_menu() -> Box<dyn Handler> {
        let mut v = ViewerApp::demo_live();
        v.demo_menu = true;
        Box::new(v)
    }

    /// Made-up "could not connect" state, for `--screenshot viewer-ended`.
    pub fn demo_ended() -> Box<dyn Handler> {
        let mut v = ViewerApp::blank(None, "3E PC".into(), None);
        v.state = VState::Ended(crate::plain::explain("closed by peer: 0", crate::plain::Where::Connect, Some("3E PC")));
        Box::new(v)
    }

    /// Made-up "connecting" state, for `--screenshot viewer-connecting`.
    pub fn demo_connecting() -> Box<dyn Handler> {
        Box::new(ViewerApp::blank(None, "3E PC".into(), None))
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
                    self.grabbing = false;
                }
            }
        }
        if !self.title_set && self.live() {
            sh.set_title(&format!("{} - otherhand", self.host_name));
            self.title_set = true;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let mut disconnect = false;
        let mut manual = None;
        let mut select_monitor = None;
        let strip = Frame::new().fill(PAPER).inner_margin(Margin::symmetric(16, 8));
        let bar = egui::Panel::top("bar").exact_size(STRIP_PT).frame(strip).show(ui, |ui| {
            let live = self.live();
            let can_clip = live && self.granted.contains(Perms::CLIPBOARD_TEXT);
            let many_screens = live && self.monitors.len() > 1;
            let screen_label = format!("Screen {}", self.monitor + 1);
            // The actions on the right are measured first and given their room, so they are never
            // pushed out of the window; the name on the left takes what is left and shortens.
            let end = match self.state {
                VState::Live => Some(("Disconnect", Glyph::Power, Look::Danger)),
                VState::Connecting => Some(("Cancel", Glyph::Cross, Look::Quiet)),
                VState::Ended(_) => None,
            };
            let gap = 8.0;
            let mut widths = Vec::new();
            if many_screens {
                widths.push(btn_width(ui, &screen_label, true));
            }
            if can_clip {
                widths.push(btn_width(ui, "Clipboard", true));
            }
            if let Some((label, ..)) = end {
                widths.push(btn_width(ui, label, false));
            }
            let right_w = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
            let full = ui.max_rect();
            let right = Rect::from_min_max(Pos2::new(full.max.x - right_w, full.min.y), full.max);
            let left = Rect::from_min_max(full.min, Pos2::new((right.min.x - 16.0).max(full.min.x), full.max.y));

            ui.scope_builder(UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                theme::os_icon(ui, theme::OsKind::Computer, 22.0);
                let name = if live { self.host_name.clone() } else { self.device.clone() };
                let (status, tint) = match self.state {
                    VState::Connecting => ("Connecting…", Tint::Grey),
                    VState::Live => ("Connected", Tint::Cobalt),
                    VState::Ended(_) => ("Ended", Tint::Grey),
                };
                let view_only = live && !self.can_input();
                // Room for the name: what is left of the left side, less the status pill(s).
                let pills = pill_width(ui, status) + if view_only { pill_width(ui, "View only") + 10.0 } else { 0.0 };
                let room = (left.width() - 22.0 - pills - 20.0).max(40.0);
                let natural = ui.painter().layout_no_wrap(name.clone(), FontId::new(T_BODY, theme::semibold_family()), INK).size().x;
                ui.add_sized([natural.min(room), 22.0], egui::Label::new(theme::strong(name)).truncate());
                pill(ui, status, tint);
                if view_only {
                    pill(ui, "View only", Tint::Grey);
                }
                if let Some((t, at)) = &self.warn
                    && at.elapsed() < Duration::from_secs(6)
                {
                    let used = ui.min_rect().max.x;
                    let left_over = left.max.x - used - 10.0;
                    if left_over > 80.0 {
                        ui.add_sized([left_over, 22.0], egui::Label::new(theme::small(t.clone())).truncate());
                    }
                }
            });

            ui.scope_builder(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if let Some((label, glyph, look)) = end
                    && bar_button(ui, glyph, label, look, false).clicked()
                {
                    disconnect = true;
                }
                if can_clip {
                    let r = bar_button(ui, Glyph::Clipboard, "Clipboard", Look::Quiet, true);
                    let mut popup = egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_END).width(250.0);
                    if self.demo_menu {
                        popup = popup.open(true);
                    }
                    let host = self.host_name.clone();
                    popup.show(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if menu_row(ui, &format!("Copy from {host}"), false).clicked() {
                            manual = Some(Manual::GetClipboard);
                        }
                        if menu_row(ui, &format!("Copy to {host}"), false).clicked() {
                            manual = Some(Manual::SendClipboard);
                        }
                    });
                }
                if many_screens {
                    let r = bar_button(ui, Glyph::Screen, &screen_label, Look::Quiet, true);
                    let cur = self.monitor;
                    let list: Vec<u32> = self.monitors.iter().map(|m| m.index).collect();
                    egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_END).width(200.0).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for i in &list {
                            if menu_row(ui, &format!("Screen {}", i + 1), *i == cur).clicked() && *i != cur {
                                select_monitor = Some(*i);
                            }
                        }
                    });
                }
            });
        });
        // A hairline under the bar, so the picture starts on a clean edge.
        let line = bar.response.rect;
        ui.painter().hline(line.x_range(), line.max.y - 0.5, Stroke::new(1.0, LINE));

        egui::CentralPanel::default_margins().frame(Frame::NONE).show(ui, |ui| match &self.state {
            VState::Live => {}
            VState::Connecting => {
                message_card(ui, |ui| {
                    ui.label(title_t(format!("Connecting to {}…", self.device), T_TITLE));
                    ui.label(theme::muted("If this takes long, check that the other computer has otherhand open and both are online."));
                });
            }
            VState::Ended(reason) => {
                message_card(ui, |ui| {
                    ui.label(title_t(reason.what.clone(), T_TITLE));
                    if !reason.fix.is_empty() {
                        ui.label(theme::muted(reason.fix.clone()));
                    }
                    if !reason.detail.is_empty() && reason.detail != reason.what {
                        egui::CollapsingHeader::new(theme::small("Technical details")).id_salt(&reason.detail).default_open(false).show(ui, |ui| {
                            ui.label(theme::small(reason.detail.clone()));
                        });
                    }
                    ui.add_space(6.0);
                    if ui.add(primary("Back to my devices").min_size(Vec2::new(240.0, 46.0))).clicked() {
                        disconnect = true;
                    }
                });
            }
        });
        if disconnect {
            self.manual = None;
            self.pending_close = true;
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

// ---- the bar's parts: all drawn here, so their size is known and nothing is clipped ------------

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Glyph {
    Clipboard,
    Screen,
    Power,
    Cross,
    Stop,
}

fn draw_glyph(p: &egui::Painter, g: Glyph, r: Rect, c: Color32) {
    let st = Stroke::new(1.5, c);
    let s = r.width();
    let at = |x: f32, y: f32| r.min + Vec2::new(x * s, y * s);
    match g {
        Glyph::Clipboard => {
            p.rect_stroke(Rect::from_min_max(at(0.2, 0.16), at(0.8, 0.92)), CornerRadius::same(2), st, StrokeKind::Inside);
            p.rect_filled(Rect::from_min_max(at(0.36, 0.06), at(0.64, 0.26)), CornerRadius::same(1), c);
            p.line_segment([at(0.34, 0.52), at(0.66, 0.52)], st);
            p.line_segment([at(0.34, 0.72), at(0.58, 0.72)], st);
        }
        Glyph::Screen => {
            p.rect_stroke(Rect::from_min_max(at(0.08, 0.14), at(0.92, 0.7)), CornerRadius::same(2), st, StrokeKind::Inside);
            p.line_segment([at(0.5, 0.7), at(0.5, 0.84)], st);
            p.line_segment([at(0.3, 0.88), at(0.7, 0.88)], st);
        }
        Glyph::Power => {
            // An open ring with a bar through the gap at the top.
            let centre = at(0.5, 0.56);
            let rad = 0.34 * s;
            let pts: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = (38.0 + 284.0 * i as f32 / 24.0).to_radians();
                    centre + Vec2::new(a.sin(), -a.cos()) * rad
                })
                .collect();
            p.add(Shape::line(pts, st));
            p.line_segment([at(0.5, 0.1), at(0.5, 0.5)], st);
        }
        Glyph::Cross => {
            p.line_segment([at(0.22, 0.22), at(0.78, 0.78)], st);
            p.line_segment([at(0.78, 0.22), at(0.22, 0.78)], st);
        }
        Glyph::Stop => {
            p.rect_filled(Rect::from_min_max(at(0.24, 0.24), at(0.76, 0.76)), CornerRadius::same(2), c);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Look {
    Quiet,
    Danger,
}

const BTN_PAD: f32 = 12.0;
const ICON: f32 = 16.0;

fn btn_font() -> FontId {
    FontId::new(T_BODY, theme::semibold_family())
}

pub(crate) fn btn_width(ui: &egui::Ui, label: &str, menu: bool) -> f32 {
    let text = ui.painter().layout_no_wrap(label.to_owned(), btn_font(), INK).size().x;
    BTN_PAD * 2.0 + ICON + 8.0 + text + if menu { 8.0 + 9.0 } else { 0.0 }
}

/// An icon and a label in an outlined button, `BTN_H` high. Danger is the red one.
pub(crate) fn bar_button(ui: &mut egui::Ui, g: Glyph, label: &str, look: Look, menu: bool) -> egui::Response {
    let (ink, line, hover) = match look {
        Look::Quiet => (INK, BUTTON_LINE, COBALT_50),
        Look::Danger => (ERROR, ERROR, ERROR_50),
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(btn_width(ui, label, menu), BTN_H), Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let line = if hot && look == Look::Quiet { ACCENT } else { line };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(10), if hot { hover } else { PAPER });
    p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, line), StrokeKind::Inside);
    let icon = Rect::from_center_size(Pos2::new(rect.min.x + BTN_PAD + ICON / 2.0, rect.center().y), Vec2::splat(ICON));
    draw_glyph(p, g, icon, ink);
    let galley = p.layout_no_wrap(label.to_owned(), btn_font(), ink);
    let x = icon.max.x + 8.0;
    p.galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, ink);
    if menu {
        let c = Pos2::new(rect.max.x - BTN_PAD - 4.5, rect.center().y + 0.5);
        let st = Stroke::new(1.5, MUTED);
        p.line_segment([c + Vec2::new(-4.0, -2.0), c + Vec2::new(0.0, 2.0)], st);
        p.line_segment([c + Vec2::new(0.0, 2.0), c + Vec2::new(4.0, -2.0)], st);
    }
    resp
}

/// One row of a menu: full width, tinted when the pointer is on it, a tick when it is the current one.
fn menu_row(ui: &mut egui::Ui, text: &str, current: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(8), COBALT_50);
    }
    let galley = p.layout_no_wrap(text.to_owned(), btn_font(), INK);
    p.galley(Pos2::new(rect.min.x + 12.0, rect.center().y - galley.size().y / 2.0), galley, INK);
    if current {
        let c = Pos2::new(rect.max.x - 20.0, rect.center().y);
        let st = Stroke::new(2.0, ACCENT);
        p.line_segment([c + Vec2::new(-5.0, 0.5), c + Vec2::new(-1.5, 4.0)], st);
        p.line_segment([c + Vec2::new(-1.5, 4.0), c + Vec2::new(5.5, -4.0)], st);
    }
    resp
}

#[derive(Clone, Copy)]
enum Tint {
    Cobalt,
    Grey,
}

fn pill_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), FontId::new(T_SMALL, theme::semibold_family()), INK).size().x + 20.0
}

/// A small rounded status word: "Connected", "Ended", "View only".
fn pill(ui: &mut egui::Ui, text: &str, tint: Tint) {
    let (fill, ink) = match tint {
        Tint::Cobalt => (COBALT_50, ACCENT),
        Tint::Grey => (PAPER_3, MUTED),
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::new(T_SMALL, theme::semibold_family()), ink);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 22.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
}

/// The calm centre of the window while there is no picture: one white card on the paper.
fn message_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let r = ui.max_rect();
    ui.painter().rect_filled(r, 0.0, PAPER_2);
    let w = 460.0_f32.min((r.width() - 48.0).max(200.0));
    let top = r.min.y + (r.height() * 0.2).min(120.0);
    let area = Rect::from_min_size(Pos2::new(r.center().x - w / 2.0, top), Vec2::new(w, (r.max.y - top).max(10.0)));
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        Frame::new().fill(PAPER).stroke(Stroke::new(1.0, LINE)).corner_radius(theme::RADIUS_CARD).inner_margin(Margin::symmetric(32, 28)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                add(ui);
            });
        });
    });
}
