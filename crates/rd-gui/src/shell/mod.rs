//! The thin, per-OS layer under the app: one window, its events, a pixel buffer
//! to show, the clipboard and a timer. Everything above it (the egui screens,
//! the remote picture, the sessions) is shared between Windows and the Mac.
//!
//! The pixel buffer is `u32` per pixel. On Windows the bytes are B, G, R, A;
//! on the Mac R, G, B, A (see [`pack`]). Alpha is always 255 when shown.

use rd_core::proto::Button;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::run;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::run;

/// Linux (and anything else) only builds the shared code, for tests; the app is Windows and macOS.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn run(_spec: WindowSpec, _handler: Box<dyn Handler>) -> anyhow::Result<()> {
    anyhow::bail!("the window app is built for Windows and macOS")
}

/// One pixel in the buffer's byte order.
#[inline]
pub fn pack(r: u8, g: u8, b: u8) -> u32 {
    if cfg!(target_os = "macos") {
        u32::from_le_bytes([r, g, b, 255])
    } else {
        u32::from_le_bytes([b, g, r, 255])
    }
}

/// Split a packed pixel into (r, g, b).
#[inline]
pub fn unpack(p: u32) -> (u8, u8, u8) {
    let [x, g, z, _] = p.to_le_bytes();
    if cfg!(target_os = "macos") { (x, g, z) } else { (z, g, x) }
}

/// Convert a remote picture pixel (B, G, R, A in memory) to a packed pixel.
#[inline]
pub fn from_bgra(p: u32) -> u32 {
    if cfg!(target_os = "macos") {
        (p & 0xFF00_FF00) | ((p & 0xFF) << 16) | ((p >> 16) & 0xFF) | 0xFF00_0000
    } else {
        p | 0xFF00_0000
    }
}

pub struct WindowSpec {
    pub title: String,
    /// Starting size, in points (logical pixels).
    pub width: f32,
    pub height: f32,
    pub min_width: f32,
    pub min_height: f32,
    /// A slim always-on-top strip that never takes the keyboard (the session banner on the Mac).
    pub banner: bool,
}

/// The picture the window shows, in physical pixels.
pub struct FrameBuf {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

impl FrameBuf {
    pub fn new(w: u32, h: u32) -> FrameBuf {
        FrameBuf { w, h, px: vec![0; (w as usize) * (h as usize)] }
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        if self.w != w || self.h != h {
            self.w = w;
            self.h = h;
            self.px.clear();
            self.px.resize((w as usize) * (h as usize), 0);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Windows key, or Command on the Mac.
    pub logo: bool,
}

#[derive(Debug, Clone)]
pub enum Ev {
    /// Content size in physical pixels, and the scale (2.0 on a Retina screen).
    Resize { w: u32, h: u32, scale: f32 },
    /// Pointer position in physical pixels, from the top left of the content.
    Motion { x: f32, y: f32 },
    Leave,
    Button { button: Button, down: bool, x: f32, y: f32 },
    /// Scroll in lines; positive is up / left, like egui. Trackpads give fractions.
    Scroll { dx: f32, dy: f32 },
    Key {
        /// X11 keysym of the key, for the remote screen.
        sym: Option<u32>,
        key: Option<egui::Key>,
        down: bool,
        repeat: bool,
        mods: Mods,
    },
    /// Characters typed (for text fields).
    Text(String),
    Focus(bool),
    /// The user closed the window.
    Close,
}

/// What the app can ask of the window layer.
pub trait Shell {
    fn set_title(&mut self, title: &str);
    fn clipboard_get(&mut self) -> Option<String>;
    fn clipboard_set(&mut self, text: &str);
    /// Paint again soon.
    fn redraw(&mut self);
    /// End the program.
    fn quit(&mut self);
}

pub trait Handler {
    fn event(&mut self, ev: Ev, sh: &mut dyn Shell);
    /// About every 16 ms.
    fn tick(&mut self, sh: &mut dyn Shell);
    /// Fill the buffer (already the right size).
    fn paint(&mut self, fb: &mut FrameBuf);
}
