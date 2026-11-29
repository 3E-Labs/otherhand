//! The viewer window on Windows: a plain Win32 window, the remote screen drawn
//! with StretchDIBits, and mouse and keyboard turned into the same events the
//! X11 viewer sends.

use super::{dpi_aware, wide};
use crate::{ViewerEvent, view_math, winmap};
use anyhow::{Result, bail};
use rd_core::proto::Button;
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BeginPaint, DIB_RGB_COLORS, EndPaint, FillRect, GetDC,
    GetStockObject, HALFTONE, HBRUSH, HDC, PAINTSTRUCT, ReleaseDC, SRCCOPY, SetStretchBltMode, StretchDIBits,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, ReleaseCapture, SetCapture, ToUnicodeEx};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, MSG,
    PM_REMOVE, PeekMessageW, RegisterClassW, SPI_GETWORKAREA, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, WINDOW_EX_STYLE, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::PCWSTR;

enum Raw {
    Motion(i32, i32),
    Button(Button, bool, i32, i32),
    Scroll(i32, i32),
    Key(u32, bool),
    Close,
}

#[derive(Default)]
struct State {
    events: Vec<Raw>,
    image: Vec<u8>,
    img_w: u32,
    img_h: u32,
    client_w: u32,
    client_h: u32,
    wheel: i32,
    hwheel: i32,
    held: Vec<u32>,
}

pub struct Viewer {
    hwnd: HWND,
    state: Box<RefCell<State>>,
}

impl Viewer {
    pub fn open(title: &str, width: u32, height: u32) -> Result<Viewer> {
        dpi_aware();
        unsafe {
            let inst = GetModuleHandleW(PCWSTR::null())?;
            let class = wide("otherhand-viewer");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: inst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            // Registering twice fails harmlessly; the class stays the same.
            RegisterClassW(&wc);

            // Fit the remote screen into 90% of the work area.
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            let (aw, ah) = (((work.right - work.left) as f64 * 0.9) as u32, ((work.bottom - work.top) as f64 * 0.9) as u32);
            let (s, _, _) = view_math::fit(aw.max(320), ah.max(240), width, height);
            let s = s.min(1.0);
            let (cw, ch) = (((width as f64) * s) as i32, ((height as f64) * s) as i32);
            let mut r = RECT { left: 0, top: 0, right: cw.max(64), bottom: ch.max(64) };
            let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));

            let state = Box::new(RefCell::new(State { img_w: width, img_h: height, ..Default::default() }));
            let t = wide(title);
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
                Some(&*state as *const RefCell<State> as *const _),
            )?;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            {
                let mut st = state.borrow_mut();
                st.client_w = (cr.right - cr.left).max(1) as u32;
                st.client_h = (cr.bottom - cr.top).max(1) as u32;
            }
            Ok(Viewer { hwnd, state })
        }
    }

    pub fn to_remote(&self, x: i32, y: i32) -> (i32, i32) {
        let st = self.state.borrow();
        view_math::to_remote(x, y, st.client_w, st.client_h, st.img_w, st.img_h)
    }

    /// Draw the remote screen, scaled to fit.
    pub fn present(&mut self, width: u32, height: u32, bgra: &[u8]) -> Result<()> {
        if bgra.len() < (width * height * 4) as usize {
            bail!("picture smaller than its size");
        }
        {
            let mut st = self.state.borrow_mut();
            st.img_w = width.max(1);
            st.img_h = height.max(1);
            st.image.clear();
            st.image.extend_from_slice(&bgra[..(width * height * 4) as usize]);
        }
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            paint(dc, &self.state.borrow());
            ReleaseDC(Some(self.hwnd), dc);
        }
        Ok(())
    }

    /// Events since the last call.
    pub fn poll(&mut self) -> Result<Vec<ViewerEvent>> {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        let raw = std::mem::take(&mut self.state.borrow_mut().events);
        let mut out = Vec::with_capacity(raw.len());
        for r in raw {
            match r {
                Raw::Motion(x, y) => {
                    let (x, y) = self.to_remote(x, y);
                    out.push(ViewerEvent::Motion(x, y));
                }
                Raw::Button(b, d, x, y) => {
                    let (x, y) = self.to_remote(x, y);
                    out.push(ViewerEvent::Motion(x, y));
                    out.push(ViewerEvent::Button(b, d));
                }
                Raw::Scroll(dx, dy) => out.push(ViewerEvent::Scroll(dx, dy)),
                Raw::Key(k, d) => out.push(ViewerEvent::Key(k, d)),
                Raw::Close => out.push(ViewerEvent::Close),
            }
        }
        Ok(out)
    }

    pub fn window_id(&self) -> u32 {
        self.hwnd.0 as usize as u32
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe fn paint(dc: HDC, st: &State) {
    unsafe {
        let full = RECT { left: 0, top: 0, right: st.client_w as i32, bottom: st.client_h as i32 };
        if st.image.is_empty() {
            FillRect(dc, &full, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            return;
        }
        let (s, ox, oy) = view_math::fit(st.client_w, st.client_h, st.img_w, st.img_h);
        let (dw, dh) = (((st.img_w as f64) * s) as i32, ((st.img_h as f64) * s) as i32);
        // Black bars around the picture.
        let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
        if ox > 0 {
            FillRect(dc, &RECT { left: 0, top: 0, right: ox, bottom: full.bottom }, black);
            FillRect(dc, &RECT { left: ox + dw, top: 0, right: full.right, bottom: full.bottom }, black);
        }
        if oy > 0 {
            FillRect(dc, &RECT { left: 0, top: 0, right: full.right, bottom: oy }, black);
            FillRect(dc, &RECT { left: 0, top: oy + dh, right: full.right, bottom: full.bottom }, black);
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: st.img_w as i32,
                biHeight: -(st.img_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        SetStretchBltMode(dc, HALFTONE);
        StretchDIBits(
            dc,
            ox,
            oy,
            dw,
            dh,
            0,
            0,
            st.img_w as i32,
            st.img_h as i32,
            Some(st.image.as_ptr() as *const _),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

fn lo(l: LPARAM) -> i32 {
    (l.0 & 0xffff) as u16 as i16 as i32
}
fn hi(l: LPARAM) -> i32 {
    ((l.0 >> 16) & 0xffff) as u16 as i16 as i32
}

/// The keysym for a key message: named keys from the table, characters from
/// the keyboard layout with Ctrl and Alt left out (so Ctrl+C sends `c`).
fn keysym_for(vk: u16, lparam: LPARAM) -> Option<u32> {
    let scan = ((lparam.0 >> 16) & 0xff) as u32;
    let ext = (lparam.0 >> 24) & 1 == 1;
    if let Some(k) = winmap::vk_to_keysym(vk, ext, scan) {
        return Some(k);
    }
    let mut state = [0u8; 256];
    unsafe { GetKeyboardState(&mut state) }.ok()?;
    for k in [winmap::VK_CONTROL, winmap::VK_LCONTROL, winmap::VK_RCONTROL, winmap::VK_MENU, winmap::VK_LMENU, winmap::VK_RMENU] {
        state[k as usize] = 0;
    }
    let mut buf = [0u16; 4];
    // Flag 4: do not change the keyboard state (dead keys stay as they were).
    let n = unsafe { ToUnicodeEx(vk as u32, scan, &state, &mut buf, 4, None) };
    if n == 1 {
        let c = char::from_u32(buf[0] as u32)?;
        if !c.is_control() {
            return Some(crate::keys::char_to_keysym(c));
        }
    }
    None
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let cell = &*ptr;
        // A message can arrive while the state is borrowed (for example during
        // GetDC in present); then let Windows handle it.
        let Ok(mut st) = cell.try_borrow_mut() else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        match msg {
            WM_MOUSEMOVE => st.events.push(Raw::Motion(lo(lparam), hi(lparam))),
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
                let (b, down) = match msg {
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
                st.events.push(Raw::Button(b, down, lo(lparam), hi(lparam)));
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
                let acc = if msg == WM_MOUSEWHEEL { &mut st.wheel } else { &mut st.hwheel };
                *acc += delta;
                let steps = *acc / 120;
                *acc -= steps * 120;
                if steps != 0 {
                    // Windows: positive is up (or right). Keysym convention: dy > 0 is down.
                    let ev = if msg == WM_MOUSEWHEEL { Raw::Scroll(0, -steps) } else { Raw::Scroll(steps, 0) };
                    st.events.push(ev);
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                if let Some(k) = keysym_for(wparam.0 as u16, lparam) {
                    if down {
                        if !st.held.contains(&k) {
                            st.held.push(k);
                        }
                    } else {
                        st.held.retain(|&h| h != k);
                    }
                    st.events.push(Raw::Key(k, down));
                }
                // Not passed on: Alt and F10 would open this window's menu.
                return LRESULT(0);
            }
            WM_KILLFOCUS => {
                // Keys held when focus leaves would stay down on the host.
                let held = std::mem::take(&mut st.held);
                for k in held {
                    st.events.push(Raw::Key(k, false));
                }
            }
            WM_SIZE => {
                st.client_w = (lo(lparam) as u32).max(1);
                st.client_h = (hi(lparam) as u32).max(1);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                paint(dc, &st);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_CLOSE => {
                st.events.push(Raw::Close);
                return LRESULT(0);
            }
            _ => {}
        }
        drop(st);
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
