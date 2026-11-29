//! Input with SendInput, from one thread that stays on the input desktop.

use super::DesktopFollower;
use crate::{Input, winmap};
use anyhow::{Result, anyhow, bail};
use rd_core::proto::Button;
use std::collections::HashMap;
use std::sync::mpsc;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MAP_VIRTUAL_KEY_TYPE, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetCursorPos,
};

enum Cmd {
    Move(i32, i32),
    Button(Button, bool),
    Scroll(i32, i32),
    Key(u32, bool),
    Text(String),
}

pub struct WinInput {
    tx: mpsc::Sender<(Cmd, mpsc::SyncSender<Result<()>>)>,
}

impl WinInput {
    pub fn start() -> Result<WinInput> {
        let (tx, rx) = mpsc::channel::<(Cmd, mpsc::SyncSender<Result<()>>)>();
        std::thread::Builder::new().name("otherhand-input".into()).spawn(move || {
            let mut w = Worker { follower: DesktopFollower::new(), shift_held: false, pressed: HashMap::new() };
            while let Ok((cmd, reply)) = rx.recv() {
                w.follower.follow();
                let r = match cmd {
                    Cmd::Move(x, y) => w.pointer_move(x, y),
                    Cmd::Button(b, d) => w.button(b, d),
                    Cmd::Scroll(dx, dy) => w.scroll(dx, dy),
                    Cmd::Key(k, d) => w.key(k, d),
                    Cmd::Text(t) => w.text(&t),
                };
                let _ = reply.send(r);
            }
            // The session ended: let go of anything still held down.
            w.release_all();
        })?;
        Ok(WinInput { tx })
    }

    fn run(&self, cmd: Cmd) -> Result<()> {
        let (rtx, rrx) = mpsc::sync_channel(1);
        self.tx.send((cmd, rtx)).map_err(|_| anyhow!("input thread stopped"))?;
        rrx.recv().map_err(|_| anyhow!("input thread stopped"))?
    }
}

impl Input for WinInput {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()> {
        self.run(Cmd::Move(x, y))
    }
    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        self.run(Cmd::Button(b, down))
    }
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.run(Cmd::Scroll(dx, dy))
    }
    fn key(&mut self, keysym: u32, down: bool) -> Result<()> {
        self.run(Cmd::Key(keysym, down))
    }
    fn type_text(&mut self, text: &str) -> Result<()> {
        self.run(Cmd::Text(text.to_string()))
    }
}

/// How a key that went down was pressed, so it is released the same way.
#[derive(Clone, Copy)]
enum Pressed {
    Vk { vk: u16, ext: bool, with_shift: bool },
    Unicode(u16),
}

struct Worker {
    follower: DesktopFollower,
    shift_held: bool,
    pressed: HashMap<u32, Pressed>,
}

fn send(inputs: &[INPUT]) -> Result<()> {
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        bail!(
            "Windows blocked the input. The window in front may be running as administrator; \
             run the host as the service to reach it"
        );
    }
    Ok(())
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn vk_input(vk: u16, ext: bool, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAP_VIRTUAL_KEY_TYPE(0)) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let _ = KEYEVENTF_SCANCODE; // the virtual key is used; the scan code is a hint for apps that read it
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn unicode_input(unit: u16, up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

impl Worker {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()> {
        // SetCursorPos lands on the exact pixel; SendInput is the fallback.
        if unsafe { SetCursorPos(x, y) }.is_ok() {
            return send(&[mouse(MOUSEEVENTF_MOVE, 0, 0, 0)]);
        }
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        send(&[mouse(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            winmap::abs_coord(x, vx, vw),
            winmap::abs_coord(y, vy, vh),
            0,
        )])
    }

    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        let f = match (b, down) {
            (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Button::Left, false) => MOUSEEVENTF_LEFTUP,
            (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        send(&[mouse(f, 0, 0, 0)])
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        // Keysym convention: dy > 0 scrolls down, dx > 0 scrolls right.
        let mut v = Vec::new();
        if dy != 0 {
            v.push(mouse(MOUSEEVENTF_WHEEL, 0, 0, -dy.clamp(-50, 50) * 120));
        }
        if dx != 0 {
            v.push(mouse(MOUSEEVENTF_HWHEEL, 0, 0, dx.clamp(-50, 50) * 120));
        }
        if v.is_empty() { Ok(()) } else { send(&v) }
    }

    fn key(&mut self, ks: u32, down: bool) -> Result<()> {
        if ks == crate::keys::SHIFT_L || ks == crate::keys::SHIFT_R {
            self.shift_held = down;
        }
        if !down {
            let p = self.pressed.remove(&ks).or_else(|| self.how(ks));
            return match p {
                Some(Pressed::Vk { vk, ext, with_shift }) => {
                    let mut v = vec![vk_input(vk, ext, true)];
                    if with_shift {
                        v.push(vk_input(winmap::VK_LSHIFT, false, true));
                    }
                    send(&v)
                }
                Some(Pressed::Unicode(u)) => send(&[unicode_input(u, true)]),
                None => bail!("keysym 0x{ks:x} has no key on Windows"),
            };
        }
        let p = self.how(ks).ok_or_else(|| anyhow!("keysym 0x{ks:x} has no key on Windows"))?;
        let r = match p {
            Pressed::Vk { vk, ext, with_shift } => {
                let mut v = Vec::new();
                if with_shift {
                    v.push(vk_input(winmap::VK_LSHIFT, false, false));
                }
                v.push(vk_input(vk, ext, false));
                send(&v)
            }
            Pressed::Unicode(u) => send(&[unicode_input(u, false)]),
        };
        self.pressed.insert(ks, p);
        r
    }

    /// Decide how to press a keysym on this keyboard layout.
    fn how(&self, ks: u32) -> Option<Pressed> {
        if let Some((vk, ext)) = winmap::keysym_to_vk(ks) {
            return Some(Pressed::Vk { vk, ext, with_shift: false });
        }
        let c = winmap::keysym_to_char(ks)?;
        let mut units = [0u16; 2];
        let enc = c.encode_utf16(&mut units);
        if enc.len() != 1 {
            // Outside the basic plane: only as typed text.
            return Some(Pressed::Unicode(enc[0]));
        }
        let r = unsafe { VkKeyScanW(enc[0]) };
        if r == -1 {
            return Some(Pressed::Unicode(enc[0]));
        }
        let vk = (r & 0xff) as u16;
        let mods = ((r >> 8) & 0xff) as u8;
        if mods & 0b110 != 0 {
            // Needs Ctrl or Alt (AltGr) on this layout: typing the character is
            // more reliable than pressing that combination.
            return Some(Pressed::Unicode(enc[0]));
        }
        let needs_shift = mods & 1 != 0;
        Some(Pressed::Vk { vk, ext: false, with_shift: needs_shift && !self.shift_held })
    }

    fn text(&mut self, t: &str) -> Result<()> {
        let mut v = Vec::new();
        for c in t.chars() {
            match c {
                '\n' | '\r' => {
                    v.push(vk_input(winmap::VK_RETURN, false, false));
                    v.push(vk_input(winmap::VK_RETURN, false, true));
                }
                '\t' => {
                    v.push(vk_input(winmap::VK_TAB, false, false));
                    v.push(vk_input(winmap::VK_TAB, false, true));
                }
                c => {
                    let mut units = [0u16; 2];
                    for &u in c.encode_utf16(&mut units).iter() {
                        v.push(unicode_input(u, false));
                        v.push(unicode_input(u, true));
                    }
                }
            }
        }
        for chunk in v.chunks(64) {
            send(chunk)?;
        }
        Ok(())
    }

    fn release_all(&mut self) {
        let held: Vec<u32> = self.pressed.keys().copied().collect();
        for ks in held {
            let _ = self.key(ks, false);
        }
    }
}
