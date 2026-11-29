//! Windows 10 and 11.
//!
//! - Screen: DXGI Desktop Duplication, with GDI BitBlt as the fallback (for
//!   rotated screens, remote desktop sessions, and when duplication is busy).
//! - Input: SendInput, from one worker thread.
//! - Clipboard: the Win32 clipboard through `clipboard-win` (see `clipboard.rs`).
//! - The capture and input threads follow the input desktop, so when the host
//!   runs as the service (as SYSTEM in the user's session) they also reach the
//!   lock screen and UAC prompts. Run as a normal user, those stay out of reach,
//!   which is Windows working as designed.

mod banner;
mod capture;
mod clipboard;
mod input;
pub mod viewer;

use crate::Platform;
use clipboard::WinClipboard;
use anyhow::{Context, Result};
use windows::Win32::Foundation::{HANDLE, POINT};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK,
    OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

pub use banner::Banner;

pub fn platform() -> Result<Platform> {
    dpi_aware();
    let screen = capture::WinScreen::new()?;
    let description = screen.describe();
    Ok(Platform {
        screen: Box::new(screen),
        input: Box::new(input::WinInput::start()?),
        clipboard: Box::new(WinClipboard),
        indicator: Box::new(Banner::default()),
        description,
    })
}

/// Work in real pixels on every monitor, whatever the display scaling.
/// Without this, capture sizes and pointer positions disagree on scaled screens.
pub fn dpi_aware() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

pub fn pointer_position() -> Result<(i32, i32)> {
    dpi_aware();
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.context("GetCursorPos")?;
    Ok((p.x, p.y))
}

/// Keeps one thread on whichever desktop has the input now: the normal
/// desktop, the lock screen ("Winlogon") or a UAC prompt.
pub(crate) struct DesktopFollower {
    name: String,
    handle: Option<HDESK>,
}

impl DesktopFollower {
    pub fn new() -> Self {
        DesktopFollower { name: String::new(), handle: None }
    }

    /// Switch if the input desktop changed. Returns true when it did. Fails
    /// quietly (returns false) when this process may not open that desktop.
    pub fn follow(&mut self) -> bool {
        const GENERIC_ALL: u32 = 0x1000_0000;
        let Ok(desk) = (unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL)) })
        else {
            return false;
        };
        let name = desktop_name(desk);
        if name == self.name {
            unsafe {
                let _ = CloseDesktop(desk);
            }
            return false;
        }
        if unsafe { SetThreadDesktop(desk) }.is_err() {
            unsafe {
                let _ = CloseDesktop(desk);
            }
            return false;
        }
        if let Some(old) = self.handle.replace(desk) {
            unsafe {
                let _ = CloseDesktop(old);
            }
        }
        let first = self.name.is_empty();
        self.name = name;
        !first
    }
}

impl Drop for DesktopFollower {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = CloseDesktop(h);
            }
        }
    }
}

fn desktop_name(desk: HDESK) -> String {
    let mut buf = [0u16; 128];
    let mut needed = 0u32;
    let ok = unsafe {
        GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut _),
            (buf.len() * 2) as u32,
            Some(&mut needed),
        )
    };
    if ok.is_err() {
        return "?".into();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A Yes/No question in a window on top of everything, for hosts that ask
/// before each session. It opens on the desktop that has the input now, so it
/// is seen at the lock screen too. Returns false if it cannot be shown.
pub fn ask_dialog(title: &str, text: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    let (t, c) = (wide(text), wide(title));
    // A fresh thread: SetThreadDesktop only works on a thread with no windows yet.
    std::thread::spawn(move || {
        let mut follower = DesktopFollower::new();
        follower.follow();
        let r = unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(t.as_ptr()),
                windows::core::PCWSTR(c.as_ptr()),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
            )
        };
        r == IDYES
    })
    .join()
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    //! These need a real Windows desktop. They are `#[ignore]` so `cargo test`
    //! stays quiet in CI; run them on a Windows PC with `cargo test -- --ignored`.
    use super::*;
    use crate::Clipboard;

    // Three separate tests, so one failing does not hide the others (a black
    // first capture used to stop the test before the clipboard part ever ran).

    fn primary(p: &mut Platform) -> rd_core::proto::Monitor {
        let monitors = p.screen.monitors().unwrap();
        assert!(!monitors.is_empty());
        monitors.iter().find(|m| m.primary).unwrap_or(&monitors[0]).clone()
    }

    /// The very first capture of a fresh platform, the way the host's first frame of a
    /// view session is taken: it must be a real picture, not black.
    #[test]
    #[ignore]
    fn live_capture() {
        let mut p = platform().expect("open the Windows platform");
        let m = primary(&mut p);
        let img = p.screen.capture(&m).unwrap();
        assert_eq!((img.width, img.height), (m.width, m.height));
        assert!(img.bgra.chunks_exact(4).any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0), "picture is not all black");
        // And a second capture straight after still is.
        let img = p.screen.capture(&m).unwrap();
        assert!(img.bgra.chunks_exact(4).any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0), "second picture is not all black");
    }

    #[test]
    #[ignore]
    fn live_input() {
        let mut p = platform().expect("open the Windows platform");
        let m = primary(&mut p);
        let (x, y) = (m.x + 100, m.y + 100);
        p.input.pointer_move(x, y).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(pointer_position().unwrap(), (x, y));
    }

    #[test]
    #[ignore]
    fn live_clipboard() {
        let mut p = platform().expect("open the Windows platform");
        // Write, then read straight back. `WinClipboard` is the type
        // `platform()` hands to the host, and it keeps no state, so this is the
        // host's own path. The second text has non-ASCII letters and an emoji
        // (a UTF-16 surrogate pair) to cover the conversions both ways.
        let mut clip = WinClipboard;
        for text in ["otherhand n\u{f1} \u{fc} \u{65e5}\u{672c}\u{8a9e} \u{1f642}", "otherhand live test"] {
            clip.set_text(text).unwrap();
            let (got, looks) = clip.get_text_traced();
            // A test report prints these lines: if the read ever needed more than
            // one look, that is the other-program-rewrites-the-clipboard case, in the log.
            println!("clipboard: wrote {} chars, read back in {} look(s): {}", text.chars().count(), looks.len(), looks.join(" -> "));
            let got = got.unwrap_or_else(|e| panic!("reading the clipboard right after writing it failed: {e}"));
            assert_eq!(got, text, "right after writing it: {}", clipboard::describe());
        }
        // And through the box the platform hands out.
        assert_eq!(p.clipboard.get_text().unwrap(), "otherhand live test");
    }
}
