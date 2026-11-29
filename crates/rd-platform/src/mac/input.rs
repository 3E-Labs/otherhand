//! Input on the Mac host: CGEvents posted at the HID level. Needs the Accessibility permission.

use super::cg::{self, CGPoint};
use crate::macmap::{self, KeyAction, FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT};
use crate::Input;
use anyhow::{Result, bail};
use rd_core::proto::Button;
use std::collections::HashMap;
use std::time::{Duration, Instant};

// CGEventType
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;
const RIGHT_DRAGGED: u32 = 7;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const OTHER_DRAGGED: u32 = 27;
// CGEventField
const FIELD_CLICK_STATE: u32 = 1;

#[derive(Clone)]
enum Pressed {
    Code(u16),
    Unicode(Vec<u16>),
}

pub struct MacInput {
    flags: u64,
    pressed: HashMap<u32, Pressed>,
    down: [bool; 3],
    cursor: Option<CGPoint>,
    last_click: Option<(Instant, u32, CGPoint, i64)>,
    ax_ok_until: Option<Instant>,
}

fn slot(b: Button) -> usize {
    match b {
        Button::Left => 0,
        Button::Right => 1,
        _ => 2,
    }
}

impl MacInput {
    pub fn new() -> MacInput {
        MacInput { flags: 0, pressed: HashMap::new(), down: [false; 3], cursor: None, last_click: None, ax_ok_until: None }
    }

    /// Without Accessibility, macOS silently drops injected input: say so instead.
    fn ensure_allowed(&mut self) -> Result<()> {
        if self.ax_ok_until.is_some_and(|t| t > Instant::now()) {
            return Ok(());
        }
        let a = cg::api()?;
        if !unsafe { (a.ax_trusted)() } {
            bail!("this Mac has not allowed otherhand to control it yet. On this Mac open {}", super::ACCESSIBILITY_HELP);
        }
        self.ax_ok_until = Some(Instant::now() + Duration::from_secs(2));
        Ok(())
    }

    fn post_mouse(&mut self, ty: u32, p: CGPoint, button: u32, click_state: Option<i64>) -> Result<()> {
        let a = cg::api()?;
        unsafe {
            let ev = (a.mouse_event)(std::ptr::null(), ty, p, button);
            if ev.is_null() {
                bail!("could not make a mouse event");
            }
            (a.set_flags)(ev, self.flags);
            if let Some(n) = click_state {
                (a.set_int_field)(ev, FIELD_CLICK_STATE, n);
            }
            (a.post)(0, ev);
            (a.release)(ev);
        }
        Ok(())
    }

    fn post_key(&mut self, code: u16, down: bool, unicode: Option<&[u16]>) -> Result<()> {
        let a = cg::api()?;
        unsafe {
            let ev = (a.key_event)(std::ptr::null(), code, down);
            if ev.is_null() {
                bail!("could not make a key event");
            }
            if let Some(u) = unicode {
                (a.set_unicode)(ev, u.len(), u.as_ptr());
            }
            (a.set_flags)(ev, self.flags);
            (a.post)(0, ev);
            (a.release)(ev);
        }
        Ok(())
    }

    fn current_cursor(&mut self) -> Result<CGPoint> {
        if let Some(p) = self.cursor {
            return Ok(p);
        }
        let a = cg::api()?;
        let p = unsafe {
            let ev = (a.event_create)(std::ptr::null());
            if ev.is_null() {
                bail!("could not read the pointer");
            }
            let p = (a.event_location)(ev);
            (a.release)(ev);
            p
        };
        self.cursor = Some(p);
        Ok(p)
    }

    /// Host desktop pixels to the pointer's unit (points) on whichever display holds them.
    fn to_point(x: i32, y: i32) -> Result<CGPoint> {
        let ds = cg::displays()?;
        let (xf, yf) = (x as f64, y as f64);
        let hit = ds.iter().find(|d| {
            let (dx, dy) = (d.bounds.origin.x * d.scale, d.bounds.origin.y * d.scale);
            xf >= dx && xf < dx + d.px_w as f64 && yf >= dy && yf < dy + d.px_h as f64
        });
        let d = hit.or_else(|| ds.first()).ok_or_else(|| anyhow::anyhow!("this Mac reports no display"))?;
        let (dx, dy) = (d.bounds.origin.x * d.scale, d.bounds.origin.y * d.scale);
        let lx = (xf - dx).clamp(0.0, d.px_w as f64 - 1.0) / d.scale;
        let ly = (yf - dy).clamp(0.0, d.px_h as f64 - 1.0) / d.scale;
        Ok(CGPoint { x: d.bounds.origin.x + lx, y: d.bounds.origin.y + ly })
    }

    fn release_everything(&mut self) {
        let held: Vec<(u32, Pressed)> = self.pressed.drain().collect();
        for (_, p) in held {
            let _ = match p {
                Pressed::Code(c) => self.post_key(c, false, None),
                Pressed::Unicode(u) => self.post_key(0, false, Some(&u)),
            };
        }
        for (flag, code) in [(FLAG_SHIFT, 56u16), (FLAG_CONTROL, 59), (FLAG_OPTION, 58), (FLAG_COMMAND, 55)] {
            if self.flags & flag != 0 {
                self.flags &= !flag;
                let _ = self.post_key(code, false, None);
            }
        }
        if let Some(p) = self.cursor {
            for (i, up) in [(0usize, LEFT_UP), (1, RIGHT_UP), (2, OTHER_UP)] {
                if self.down[i] {
                    self.down[i] = false;
                    let _ = self.post_mouse(up, p, i as u32, Some(1));
                }
            }
        }
    }
}

impl Drop for MacInput {
    fn drop(&mut self) {
        // The session ended: let go of anything still held down.
        self.release_everything();
    }
}

impl Input for MacInput {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()> {
        self.ensure_allowed()?;
        let p = Self::to_point(x, y)?;
        self.cursor = Some(p);
        let (ty, b) = if self.down[0] {
            (LEFT_DRAGGED, 0)
        } else if self.down[1] {
            (RIGHT_DRAGGED, 1)
        } else if self.down[2] {
            (OTHER_DRAGGED, 2)
        } else {
            (MOVED, 0)
        };
        self.post_mouse(ty, p, b, None)
    }

    fn button(&mut self, button: Button, down: bool) -> Result<()> {
        self.ensure_allowed()?;
        let p = self.current_cursor()?;
        let i = slot(button);
        let (ty, b) = match (i, down) {
            (0, true) => (LEFT_DOWN, 0),
            (0, false) => (LEFT_UP, 0),
            (1, true) => (RIGHT_DOWN, 1),
            (1, false) => (RIGHT_UP, 1),
            (_, true) => (OTHER_DOWN, 2),
            (_, false) => (OTHER_UP, 2),
        };
        let count = if down {
            let n = match self.last_click {
                Some((t, bi, lp, n)) if bi == b && t.elapsed() < Duration::from_millis(500) && (lp.x - p.x).abs() < 5.0 && (lp.y - p.y).abs() < 5.0 => n + 1,
                _ => 1,
            };
            self.last_click = Some((Instant::now(), b, p, n));
            n
        } else {
            self.last_click.map(|c| c.3).unwrap_or(1)
        };
        self.down[i] = down;
        self.post_mouse(ty, p, b, Some(count))
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.ensure_allowed()?;
        if dx == 0 && dy == 0 {
            return Ok(());
        }
        let a = cg::api()?;
        // Shared convention: dy > 0 scrolls down, dx > 0 scrolls right. The wheel is the other way round.
        let (v, h) = (-dy.clamp(-50, 50), -dx.clamp(-50, 50));
        unsafe {
            let ev = (a.scroll_event)(std::ptr::null(), 1, 2, v, h, 0);
            if ev.is_null() {
                bail!("could not make a scroll event");
            }
            (a.set_flags)(ev, self.flags);
            (a.post)(0, ev);
            (a.release)(ev);
        }
        Ok(())
    }

    fn key(&mut self, keysym: u32, down: bool) -> Result<()> {
        self.ensure_allowed()?;
        let Some(action) = macmap::keysym_action(keysym) else { return Ok(()) };
        match action {
            KeyAction::Modifier { code, flag } => {
                if down {
                    self.flags |= flag;
                } else {
                    self.flags &= !flag;
                }
                self.post_key(code, down, None)
            }
            KeyAction::Code(c) => {
                if down {
                    self.pressed.insert(keysym, Pressed::Code(c));
                    self.post_key(c, true, None)
                } else {
                    self.pressed.remove(&keysym);
                    self.post_key(c, false, None)
                }
            }
            KeyAction::Char(ch) => {
                if down {
                    let how = match macmap::ascii_keycode(ch).filter(|_| macmap::primary_held(self.flags)) {
                        Some(code) => Pressed::Code(code),
                        None => {
                            let mut b = [0u16; 2];
                            Pressed::Unicode(ch.encode_utf16(&mut b).to_vec())
                        }
                    };
                    self.pressed.insert(keysym, how.clone());
                    match how {
                        Pressed::Code(c) => self.post_key(c, true, None),
                        Pressed::Unicode(u) => self.post_key(0, true, Some(&u)),
                    }
                } else {
                    // Release the way it was pressed, even if Command was let go in between.
                    match self.pressed.remove(&keysym) {
                        Some(Pressed::Code(c)) => self.post_key(c, false, None),
                        Some(Pressed::Unicode(u)) => self.post_key(0, false, Some(&u)),
                        None => Ok(()),
                    }
                }
            }
        }
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        self.ensure_allowed()?;
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                self.post_key(36, true, None)?;
                self.post_key(36, false, None)?;
                continue;
            }
            let mut b = [0u16; 2];
            let u = ch.encode_utf16(&mut b).to_vec();
            self.post_key(0, true, Some(&u))?;
            self.post_key(0, false, Some(&u))?;
        }
        Ok(())
    }
}
