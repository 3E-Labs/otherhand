//! The parts that touch the OS: screen capture, input injection, clipboard and,
//! on the controller, the window that shows the remote screen.
//!
//! Backends:
//! - `test`: a generated picture and recorded input, for automated tests on any OS.
//! - `x11`: Linux with an X11 session (XTEST input, root window capture).
//! - `win`: Windows 10 and 11 (DXGI Desktop Duplication with a GDI fallback,
//!   SendInput, the Win32 clipboard), following the input desktop so the lock
//!   screen and UAC prompts work when the host runs as the service.
//!
//! - `mac`: macOS (CoreGraphics capture, CGEvent input, the Screen Recording and
//!   Accessibility permission checks).
//!
//! Wayland (portals + libei) is a later milestone; there `open` says so instead of pretending.

use anyhow::Result;
use rd_core::proto::{Button, Monitor};

pub mod clip_read;
pub mod keys;
pub mod macmap;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod test_backend;
pub mod view_math;
pub mod winmap;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod x11;
#[cfg(windows)]
pub mod win;

/// The viewer window for this OS.
pub mod viewer {
    #[cfg(windows)]
    pub use crate::win::viewer::Viewer;
    #[cfg(all(unix, not(target_os = "macos")))]
    pub use crate::x11::Viewer;
}

/// What the viewer window reports.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewerEvent {
    /// Pointer moved; position in remote screen pixels.
    Motion(i32, i32),
    Button(Button, bool),
    Scroll(i32, i32),
    Key(u32, bool),
    Close,
}

/// Shows, on the host's own screen, that a session is on. There is no hidden
/// mode: every platform shows something while a controller is connected.
pub trait Indicator: Send {
    fn show(&mut self, text: &str);
    fn hide(&mut self);
}

/// For platforms where the session is shown some other way (tests, logs).
pub struct LogIndicator;

impl Indicator for LogIndicator {
    fn show(&mut self, _text: &str) {}
    fn hide(&mut self) {}
}

/// A captured picture, BGRA rows, alpha 255.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub trait Screen: Send {
    fn monitors(&mut self) -> Result<Vec<Monitor>>;
    fn capture(&mut self, monitor: &Monitor) -> Result<Image>;
}

/// Input on the host. Coordinates are host desktop pixels.
pub trait Input: Send {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()>;
    fn button(&mut self, button: Button, down: bool) -> Result<()>;
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()>;
    fn key(&mut self, keysym: u32, down: bool) -> Result<()>;
    fn type_text(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            let ks = keys::char_to_keysym(c);
            self.key(ks, true)?;
            self.key(ks, false)?;
        }
        Ok(())
    }
}

pub trait Clipboard: Send {
    fn get_text(&mut self) -> Result<String>;
    fn set_text(&mut self, text: &str) -> Result<()>;
}

pub struct Platform {
    pub screen: Box<dyn Screen>,
    pub input: Box<dyn Input>,
    pub clipboard: Box<dyn Clipboard>,
    pub indicator: Box<dyn Indicator>,
    pub description: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Pick the backend for this OS and session.
    Auto,
    Test,
    X11,
    Windows,
}

impl std::str::FromStr for Kind {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Kind> {
        Ok(match s {
            "auto" => Kind::Auto,
            "test" => Kind::Test,
            "x11" => Kind::X11,
            "windows" => Kind::Windows,
            other => anyhow::bail!("unknown platform {other:?} (auto, test, x11, windows)"),
        })
    }
}

pub fn open(kind: Kind) -> Result<Platform> {
    match kind {
        Kind::Test => Ok(test_backend::platform(test_backend::TestHandle::default())),
        Kind::X11 => open_x11(),
        Kind::Windows => open_windows(),
        Kind::Auto => {
            if cfg!(windows) {
                open_windows()
            } else if cfg!(target_os = "macos") {
                open_mac()
            } else if std::env::var_os("DISPLAY").is_some() {
                open_x11()
            } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                anyhow::bail!("Wayland without XWayland is a later milestone; X11 sessions work now")
            } else {
                anyhow::bail!("no graphical session found (DISPLAY is not set)")
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_x11() -> Result<Platform> {
    x11::platform()
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn open_x11() -> Result<Platform> {
    anyhow::bail!("X11 is only built on Linux and BSD")
}

#[cfg(target_os = "macos")]
fn open_mac() -> Result<Platform> {
    mac::platform()
}

#[cfg(not(target_os = "macos"))]
fn open_mac() -> Result<Platform> {
    anyhow::bail!("the Mac backend is only built on macOS")
}

#[cfg(windows)]
fn open_windows() -> Result<Platform> {
    win::platform()
}

#[cfg(not(windows))]
fn open_windows() -> Result<Platform> {
    anyhow::bail!("the Windows backend is only built on Windows")
}

/// Where the pointer is now, in desktop pixels (used by tests and `doctor`).
pub fn pointer_position() -> Result<(i32, i32)> {
    #[cfg(windows)]
    return win::pointer_position();
    #[cfg(all(unix, not(target_os = "macos")))]
    return x11::pointer_position();
    #[cfg(target_os = "macos")]
    return mac::pointer_position();
    #[allow(unreachable_code)]
    {
        anyhow::bail!("not available on this OS yet")
    }
}
