//! egui on top of the window layer: turns window events into egui input, runs a
//! pass, and paints the result with the software renderer.

use crate::raster::Renderer;
use crate::shell::{Ev, FrameBuf, Mods, Shell};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use rd_core::proto::Button;
use std::time::{Duration, Instant};

pub struct Gui {
    pub ctx: Context,
    rend: Renderer,
    prims: Vec<egui::ClippedPrimitive>,
    events: Vec<Event>,
    pub size_px: (u32, u32),
    pub ppp: f32,
    start: Instant,
    mods: Modifiers,
    focused: bool,
    dirty: bool,
    next_repaint: Option<Instant>,
}

pub fn modifiers(m: Mods) -> Modifiers {
    Modifiers {
        alt: m.alt,
        ctrl: m.ctrl,
        shift: m.shift,
        mac_cmd: cfg!(target_os = "macos") && m.logo,
        command: if cfg!(target_os = "macos") { m.logo } else { m.ctrl },
    }
}

impl Gui {
    pub fn new() -> Gui {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        Gui {
            ctx,
            rend: Renderer::default(),
            prims: Vec::new(),
            events: Vec::new(),
            size_px: (1, 1),
            ppp: 1.0,
            start: Instant::now(),
            mods: Modifiers::default(),
            focused: true,
            dirty: true,
            next_repaint: None,
        }
    }

    pub fn pos(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(x / self.ppp, y / self.ppp)
    }

    /// Feed one window event. Returns true if egui should run a new pass.
    pub fn feed(&mut self, ev: &Ev, sh: &mut dyn Shell) {
        self.dirty = true;
        match ev {
            Ev::Resize { w, h, scale } => {
                self.size_px = (*w, *h);
                self.ppp = *scale;
            }
            Ev::Motion { x, y } => self.events.push(Event::PointerMoved(self.pos(*x, *y))),
            Ev::Leave => self.events.push(Event::PointerGone),
            Ev::Button { button, down, x, y } => {
                let button = match button {
                    Button::Left => PointerButton::Primary,
                    Button::Right => PointerButton::Secondary,
                    Button::Middle => PointerButton::Middle,
                };
                self.events.push(Event::PointerButton { pos: self.pos(*x, *y), button, pressed: *down, modifiers: self.mods });
            }
            Ev::Scroll { dx, dy } => {
                self.events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(*dx, *dy),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: self.mods,
                });
            }
            Ev::Key { key, down, repeat, mods, .. } => {
                self.mods = modifiers(*mods);
                if let Some(key) = key {
                    if *down && self.mods.command {
                        match key {
                            egui::Key::C => self.events.push(Event::Copy),
                            egui::Key::X => self.events.push(Event::Cut),
                            egui::Key::V => {
                                if let Some(t) = sh.clipboard_get() {
                                    self.events.push(Event::Paste(t));
                                }
                            }
                            _ => {}
                        }
                    }
                    self.events.push(Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed: *down,
                        repeat: *repeat,
                        modifiers: self.mods,
                    });
                }
            }
            Ev::Text(t) => self.events.push(Event::Text(t.clone())),
            Ev::Focus(f) => {
                self.focused = *f;
                self.events.push(Event::WindowFocused(*f));
            }
            Ev::Close => {}
        }
    }

    /// Does the screen need another pass now?
    pub fn due(&mut self) -> bool {
        let timed = self.next_repaint.is_some_and(|t| Instant::now() >= t);
        let d = self.dirty || timed;
        if d {
            self.next_repaint = None;
        }
        d
    }

    pub fn request_pass(&mut self) {
        self.dirty = true;
    }

    /// Run the UI once and tessellate it.
    pub fn run(&mut self, sh: &mut dyn Shell, f: impl FnMut(&mut egui::Ui)) {
        self.dirty = false;
        let ppp = self.ppp.max(0.5);
        self.ctx.set_pixels_per_point(ppp);
        let size = Vec2::new(self.size_px.0 as f32 / ppp, self.size_px.1 as f32 / ppp);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: self.focused,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(raw, f);
        for c in &out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                sh.clipboard_set(t);
            }
        }
        let mut delta = std::mem::take(&mut out.textures_delta);
        self.rend.apply(&delta);
        delta.clear();
        self.prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        if let Some(v) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            let d = v.repaint_delay;
            if d < Duration::from_secs(3600) {
                self.next_repaint = Some(Instant::now() + d.max(Duration::from_millis(16)));
            }
        }
        self.ppp = out.pixels_per_point;
    }

    /// Paint the last pass over whatever is in the buffer.
    pub fn paint(&self, fb: &mut FrameBuf) {
        self.rend.paint(fb, &self.prims, self.ppp);
    }
}
