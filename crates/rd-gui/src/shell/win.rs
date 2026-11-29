//! The window layer on Windows: a plain Win32 window that shows the pixel
//! buffer with StretchDIBits and turns messages into [`Ev`].
//!
//! Like the existing viewer in rd-platform, the process is per-monitor DPI
//! aware, so every size here is in real pixels.

const WM_MOUSELEAVE: u32 = 0x02A3;

use super::{Ev, FrameBuf, Handler, Mods, Shell, WindowSpec};
use crate::keymap;
use anyhow::{Result, bail};
use rd_core::proto::Button;
use std::collections::VecDeque;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY,
    StretchDIBits,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, ToUnicodeEx, TrackMouseEvent,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetMessageW, GetWindowLongPtrW, IDC_ARROW,
    LoadCursorW, LoadIconW, MINMAXINFO, MSG, PostQuitMessage, RegisterClassW, SW_SHOW, SetTimer, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    SWP_NOZORDER, SWP_NOACTIVATE,
};
use windows::core::PCWSTR;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Inner {
    hwnd: HWND,
    handler: Option<Box<dyn Handler>>,
    pending: VecDeque<Ev>,
    fb: FrameBuf,
    redraw: bool,
    client: (u32, u32),
    scale: f32,
    min: (f32, f32),
    tracking: bool,
    held: Vec<u32>,
    high_surrogate: Option<u16>,
}

struct WinShell {
    p: *mut Inner,
}

impl Shell for WinShell {
    fn set_title(&mut self, title: &str) {
        let t = wide(title);
        unsafe {
            let _ = SetWindowTextW((*self.p).hwnd, PCWSTR(t.as_ptr()));
        }
    }
    fn clipboard_get(&mut self) -> Option<String> {
        clipboard_win::get_clipboard::<String, _>(clipboard_win::formats::Unicode).ok()
    }
    fn clipboard_set(&mut self, text: &str) {
        let _ = clipboard_win::set_clipboard(clipboard_win::formats::Unicode, text);
    }
    fn redraw(&mut self) {
        unsafe { (*self.p).redraw = true };
    }
    fn quit(&mut self) {
        unsafe {
            let _ = DestroyWindow((*self.p).hwnd);
        }
    }
}

/// Hand one event to the app. Events that arrive while the app is already
/// running (a window message sent from inside one of its calls) wait in line.
unsafe fn dispatch(p: *mut Inner, ev: Ev) {
    unsafe {
        (*p).pending.push_back(ev);
        let Some(mut h) = (*p).handler.take() else { return };
        let mut sh = WinShell { p };
        while let Some(ev) = (*p).pending.pop_front() {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.event(ev, &mut sh)));
            if r.is_err() {
                tracing::error!("the app code panicked handling an event");
            }
        }
        (*p).handler = Some(h);
        flush_redraw(p);
    }
}

unsafe fn flush_redraw(p: *mut Inner) {
    unsafe {
        if std::mem::replace(&mut (*p).redraw, false) {
            let _ = InvalidateRect(Some((*p).hwnd), None, false);
        }
    }
}

fn lo(l: LPARAM) -> i32 {
    (l.0 & 0xffff) as u16 as i16 as i32
}
fn hi(l: LPARAM) -> i32 {
    ((l.0 >> 16) & 0xffff) as u16 as i16 as i32
}

fn mods() -> Mods {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    Mods { shift: down(VK_SHIFT.0), ctrl: down(VK_CONTROL.0), alt: down(VK_MENU.0), logo: down(VK_LWIN.0) || down(VK_RWIN.0) }
}

/// The keysym for a key message: named keys from the table, characters from
/// the keyboard layout with Ctrl and Alt left out (so Ctrl+C sends `c`).
fn keysym_for(vk: u16, lparam: LPARAM) -> Option<u32> {
    let scan = ((lparam.0 >> 16) & 0xff) as u32;
    let ext = (lparam.0 >> 24) & 1 == 1;
    if let Some(k) = rd_platform::winmap::vk_to_keysym(vk, ext, scan) {
        return Some(k);
    }
    let mut state = [0u8; 256];
    unsafe { GetKeyboardState(&mut state) }.ok()?;
    for k in [VK_CONTROL.0, 0xA2, 0xA3, VK_MENU.0, 0xA4, 0xA5] {
        state[k as usize] = 0;
    }
    let mut buf = [0u16; 4];
    // Flag 4: do not change the keyboard state (dead keys stay as they were).
    let n = unsafe { ToUnicodeEx(vk as u32, scan, &state, &mut buf, 4, None) };
    if n == 1 {
        let c = char::from_u32(buf[0] as u32)?;
        if !c.is_control() {
            return Some(rd_platform::keys::char_to_keysym(c));
        }
    }
    None
}

unsafe fn paint(p: *mut Inner, hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let (w, h) = (*p).client;
        if w > 0 && h > 0 {
            (*p).fb.resize(w, h);
            if let Some(mut handler) = (*p).handler.take() {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.paint(&mut (*p).fb)));
                if r.is_err() {
                    tracing::error!("the app code panicked while painting");
                }
                (*p).handler = Some(handler);
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            StretchDIBits(
                dc,
                0,
                0,
                w as i32,
                h as i32,
                0,
                0,
                w as i32,
                h as i32,
                Some((*p).fb.px.as_ptr() as *const _),
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Inner;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        match msg {
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = (*p).scale;
                let mut r = RECT { left: 0, top: 0, right: ((*p).min.0 * s) as i32, bottom: ((*p).min.1 * s) as i32 };
                let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
                info.ptMinTrackSize.x = r.right - r.left;
                info.ptMinTrackSize.y = r.bottom - r.top;
                return LRESULT(0);
            }
            WM_SIZE => {
                let (w, h) = ((lo(lparam) as u32).max(1), (hi(lparam) as u32).max(1));
                (*p).client = (w, h);
                (*p).scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let scale = (*p).scale;
                dispatch(p, Ev::Resize { w, h, scale });
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_DPICHANGED => {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                return LRESULT(0);
            }
            WM_TIMER => {
                if let Some(mut h) = (*p).handler.take() {
                    let mut sh = WinShell { p };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.tick(&mut sh)));
                    if r.is_err() {
                        tracing::error!("the app code panicked in its timer");
                    }
                    (*p).handler = Some(h);
                }
                flush_redraw(p);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if !(*p).tracking {
                    (*p).tracking = true;
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                }
                dispatch(p, Ev::Motion { x: lo(lparam) as f32, y: hi(lparam) as f32 });
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                (*p).tracking = false;
                dispatch(p, Ev::Leave);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
                let (button, down) = match msg {
                    WM_LBUTTONDOWN => (Button::Left, true),
                    WM_LBUTTONUP => (Button::Left, false),
                    WM_RBUTTONDOWN => (Button::Right, true),
                    WM_RBUTTONUP => (Button::Right, false),
                    WM_MBUTTONDOWN => (Button::Middle, true),
                    _ => (Button::Middle, false),
                };
                if down {
                    SetCapture(hwnd);
                } else {
                    let _ = ReleaseCapture();
                }
                let (x, y) = (lo(lparam) as f32, hi(lparam) as f32);
                dispatch(p, Ev::Motion { x, y });
                dispatch(p, Ev::Button { button, down, x, y });
                return LRESULT(0);
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xffff) as u16 as i16 as f32 / 120.0;
                let ev = if msg == WM_MOUSEWHEEL { Ev::Scroll { dx: 0.0, dy: delta } } else { Ev::Scroll { dx: -delta, dy: 0.0 } };
                dispatch(p, ev);
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let vk = wparam.0 as u16;
                let m = mods();
                // Alt+F4 still closes the window.
                if msg == WM_SYSKEYDOWN && vk == 0x73 {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let sym = keysym_for(vk, lparam);
                if let Some(k) = sym {
                    if down {
                        if !(*p).held.contains(&k) {
                            (*p).held.push(k);
                        }
                    } else {
                        (*p).held.retain(|&h| h != k);
                    }
                }
                let repeat = down && (lparam.0 >> 30) & 1 == 1;
                dispatch(p, Ev::Key { sym, key: keymap::egui_key_for_vk(vk), down, repeat, mods: m });
                // Not passed on: Alt and F10 would open this window's menu. Characters
                // still arrive: TranslateMessage runs before this.
                if msg == WM_SYSKEYDOWN || msg == WM_SYSKEYUP {
                    return LRESULT(0);
                }
                return LRESULT(0);
            }
            WM_CHAR => {
                let u = wparam.0 as u16;
                let m = mods();
                let c = if (0xD800..0xDC00).contains(&u) {
                    (*p).high_surrogate = Some(u);
                    None
                } else if (0xDC00..0xE000).contains(&u) {
                    (*p).high_surrogate.take().and_then(|h| char::decode_utf16([h, u]).next()?.ok())
                } else {
                    char::from_u32(u as u32)
                };
                if let Some(c) = c
                    && !c.is_control()
                    && !m.ctrl
                {
                    dispatch(p, Ev::Text(c.to_string()));
                }
                return LRESULT(0);
            }
            WM_SETFOCUS => dispatch(p, Ev::Focus(true)),
            WM_KILLFOCUS => {
                // Keys held when focus leaves would stay down on the host.
                let held = std::mem::take(&mut (*p).held);
                for k in held {
                    dispatch(p, Ev::Key { sym: Some(k), key: None, down: false, repeat: false, mods: Mods::default() });
                }
                dispatch(p, Ev::Focus(false));
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                paint(p, hwnd);
                return LRESULT(0);
            }
            WM_CLOSE => {
                dispatch(p, Ev::Close);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub fn run(spec: WindowSpec, handler: Box<dyn Handler>) -> Result<()> {
    rd_platform::win::dpi_aware();
    unsafe {
        let inst = GetModuleHandleW(PCWSTR::null())?;
        let class = wide("otherhand-app");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The icon built into the program (resource 1, see crates/rd-gui/build.rs); none if absent.
            hIcon: LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let scale = GetDpiForSystem().max(96) as f32 / 96.0;
        let mut r = RECT { left: 0, top: 0, right: (spec.width * scale) as i32, bottom: (spec.height * scale) as i32 };
        let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));

        let inner = Box::new(Inner {
            hwnd: HWND::default(),
            handler: Some(handler),
            pending: VecDeque::new(),
            fb: FrameBuf::new(1, 1),
            redraw: true,
            client: (1, 1),
            scale,
            min: (spec.min_width, spec.min_height),
            tracking: false,
            held: Vec::new(),
            high_surrogate: None,
        });
        let p = Box::into_raw(inner);
        let t = wide(&spec.title);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(t.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(inst.into()),
            Some(p as *const _),
        )?;
        (*p).hwnd = hwnd;
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut cr = RECT::default();
        let _ = GetClientRect(hwnd, &mut cr);
        (*p).client = (((cr.right - cr.left).max(1)) as u32, ((cr.bottom - cr.top).max(1)) as u32);
        (*p).scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let (w, h, s) = ((*p).client.0, (*p).client.1, (*p).scale);
        dispatch(p, Ev::Resize { w, h, scale: s });
        if SetTimer(Some(hwnd), 1, 16, None) == 0 {
            bail!("could not start the window timer");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(p));
    }
    Ok(())
}
