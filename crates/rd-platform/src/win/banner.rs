//! The session banner on Windows: a small cobalt box at the top of the primary
//! screen, always on top, that clicks pass through. Shown while a session is on.

use super::wide;
use crate::Indicator;
use std::sync::Mutex;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint,
    FillRect, HGDIOBJ, PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, LWA_ALPHA,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
    ShowWindow, WM_CLOSE, WM_DESTROY, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

static TEXT: Mutex<Vec<u16>> = Mutex::new(Vec::new());

#[derive(Default)]
pub struct Banner {
    running: Option<(isize, std::thread::JoinHandle<()>)>,
}

impl Indicator for Banner {
    fn show(&mut self, text: &str) {
        self.hide();
        *TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.encode_utf16().collect();
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        let t = std::thread::spawn(move || unsafe {
            // Open on the desktop that has the input now (it may be the lock screen).
            let mut follower = super::DesktopFollower::new();
            follower.follow();
            let hwnd = create();
            let _ = tx.send(hwnd.map(|h| h.0 as isize).unwrap_or(0));
            if hwnd.is_none() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        let h = rx.recv().unwrap_or(0);
        self.running = Some((h, t));
    }

    fn hide(&mut self) {
        if let Some((h, t)) = self.running.take() {
            if h != 0 {
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            let _ = t.join();
        }
    }
}

impl Drop for Banner {
    fn drop(&mut self) {
        self.hide();
    }
}

unsafe fn create() -> Option<HWND> {
    unsafe {
        let inst = GetModuleHandleW(PCWSTR::null()).ok()?;
        let class = wide("otherhand-banner");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: inst.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let (w, h) = (460, 30);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            PCWSTR(class.as_ptr()),
            PCWSTR(class.as_ptr()),
            WS_POPUP,
            x,
            0,
            w,
            h,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Some(hwnd)
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT { left: 0, top: 0, right: 460, bottom: 30 };
                // Cobalt #1F3CFF; COLORREF is 0x00BBGGRR.
                let brush = CreateSolidBrush(COLORREF(0x00FF_3C1F));
                FillRect(dc, &r, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FF_FFFF));
                let mut text = TEXT.lock().unwrap_or_else(|e| e.into_inner()).clone();
                DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
