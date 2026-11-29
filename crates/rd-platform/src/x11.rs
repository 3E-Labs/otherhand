//! X11: capture from the root window, input through the XTEST extension,
//! clipboard through `arboard`, and the controller's viewer window.
//! Pure Rust (x11rb), no C X libraries needed.

use crate::{Clipboard, Image, Indicator, Input, Platform, Screen, keys};
use anyhow::{Context, Result, bail};
use rd_core::proto::{Button, Monitor};
use std::sync::Arc;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

struct Display {
    conn: RustConnection,
    root: u32,
    root_w: u16,
    root_h: u16,
    depth: u8,
}

fn connect() -> Result<Arc<Display>> {
    let (conn, n) = x11rb::connect(None).context("cannot open the X11 display")?;
    let s = &conn.setup().roots[n];
    let d = Display {
        root: s.root,
        root_w: s.width_in_pixels,
        root_h: s.height_in_pixels,
        depth: s.root_depth,
        conn,
    };
    let bpp = d
        .conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == d.depth)
        .map(|f| f.bits_per_pixel)
        .unwrap_or(0);
    if bpp != 32 {
        bail!("X11 screen uses {bpp} bits per pixel; only 32 is supported");
    }
    Ok(Arc::new(d))
}

/// Keysym table of a display, to turn keysyms into keycodes and back.
struct KeyMap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

impl KeyMap {
    fn load(conn: &RustConnection) -> Result<KeyMap> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        Ok(KeyMap { min, per: r.keysyms_per_keycode as usize, syms: r.keysyms })
    }

    /// Keycode and whether Shift is needed.
    fn find(&self, keysym: u32) -> Option<(u8, bool)> {
        for (i, chunk) in self.syms.chunks(self.per).enumerate() {
            if chunk.first() == Some(&keysym) {
                return Some((self.min + i as u8, false));
            }
            if chunk.get(1) == Some(&keysym) {
                return Some((self.min + i as u8, true));
            }
        }
        None
    }

    fn keysym(&self, keycode: u8, shift: bool) -> u32 {
        let i = (keycode.saturating_sub(self.min)) as usize * self.per;
        let base = self.syms.get(i).copied().unwrap_or(0);
        let shifted = self.syms.get(i + 1).copied().unwrap_or(0);
        if shift && shifted != 0 { shifted } else { base }
    }
}

struct X11Screen(Arc<Display>);

impl Screen for X11Screen {
    fn monitors(&mut self) -> Result<Vec<Monitor>> {
        let d = &self.0;
        let mut out = Vec::new();
        if d.conn.randr_query_version(1, 5).ok().and_then(|c| c.reply().ok()).is_some()
            && let Ok(r) = d.conn.randr_get_monitors(d.root, true)?.reply()
        {
            for (i, m) in r.monitors.iter().enumerate() {
                let name = d
                    .conn
                    .get_atom_name(m.name)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                    .unwrap_or_else(|| format!("monitor-{i}"));
                out.push(Monitor {
                    index: i as u32,
                    name,
                    x: m.x as i32,
                    y: m.y as i32,
                    width: m.width as u32,
                    height: m.height as u32,
                    primary: m.primary,
                });
            }
        }
        if out.is_empty() {
            out.push(Monitor {
                index: 0,
                name: "screen".into(),
                x: 0,
                y: 0,
                width: d.root_w as u32,
                height: d.root_h as u32,
                primary: true,
            });
        }
        Ok(out)
    }

    fn capture(&mut self, m: &Monitor) -> Result<Image> {
        let d = &self.0;
        let r = d
            .conn
            .get_image(
                xproto::ImageFormat::Z_PIXMAP,
                d.root,
                m.x as i16,
                m.y as i16,
                m.width as u16,
                m.height as u16,
                !0,
            )?
            .reply()
            .context("capture failed")?;
        let mut bgra = r.data;
        if bgra.len() != (m.width * m.height * 4) as usize {
            bail!("capture returned {} bytes for {}x{}", bgra.len(), m.width, m.height);
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Ok(Image { width: m.width, height: m.height, bgra })
    }
}

struct X11Input {
    d: Arc<Display>,
    map: KeyMap,
    /// The controller is holding Shift itself, so characters that need Shift
    /// must not press and release it again.
    shift_held: bool,
}

impl X11Input {
    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.d.conn.xtest_fake_input(kind, detail, 0, self.d.root, x, y, 0)?;
        Ok(())
    }

    /// Wait for the server to have handled the events, so none are lost if
    /// this process ends right after.
    fn sync(&self) -> Result<()> {
        self.d.conn.get_input_focus()?.reply()?;
        Ok(())
    }
}

impl Input for X11Input {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()> {
        self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i16, y as i16)?;
        self.sync()?;
        Ok(())
    }

    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        let detail = match b {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
        };
        let kind = if down { xproto::BUTTON_PRESS_EVENT } else { xproto::BUTTON_RELEASE_EVENT };
        self.fake(kind, detail, 0, 0)?;
        self.sync()?;
        Ok(())
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut clicks = Vec::new();
        let (vb, hb) = (if dy > 0 { 5 } else { 4 }, if dx > 0 { 7 } else { 6 });
        clicks.extend(std::iter::repeat_n(vb, dy.unsigned_abs().min(50) as usize));
        clicks.extend(std::iter::repeat_n(hb, dx.unsigned_abs().min(50) as usize));
        for b in clicks {
            self.fake(xproto::BUTTON_PRESS_EVENT, b, 0, 0)?;
            self.fake(xproto::BUTTON_RELEASE_EVENT, b, 0, 0)?;
        }
        self.sync()?;
        Ok(())
    }

    fn key(&mut self, keysym: u32, down: bool) -> Result<()> {
        let Some((code, shift)) = self.map.find(keysym) else {
            bail!("keysym 0x{keysym:x} is not on this host's keyboard layout");
        };
        if keysym == keys::SHIFT_L || keysym == keys::SHIFT_R {
            self.shift_held = down;
        }
        let shift_code =
            if shift && !self.shift_held { self.map.find(keys::SHIFT_L).map(|x| x.0) } else { None };
        if down {
            if let Some(s) = shift_code {
                self.fake(xproto::KEY_PRESS_EVENT, s, 0, 0)?;
            }
            self.fake(xproto::KEY_PRESS_EVENT, code, 0, 0)?;
        } else {
            self.fake(xproto::KEY_RELEASE_EVENT, code, 0, 0)?;
            if let Some(s) = shift_code {
                self.fake(xproto::KEY_RELEASE_EVENT, s, 0, 0)?;
            }
        }
        self.sync()?;
        Ok(())
    }
}

/// On X11 the clipboard text is served by whoever owns the selection, so the
/// owner must outlive a session: one clipboard for the whole process.
static CLIPBOARD: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);

struct X11Clipboard;

fn with_clipboard<T>(f: impl FnOnce(&mut arboard::Clipboard) -> Result<T>) -> Result<T> {
    let mut g = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(arboard::Clipboard::new()?);
    }
    f(g.as_mut().unwrap())
}

impl Clipboard for X11Clipboard {
    fn get_text(&mut self) -> Result<String> {
        with_clipboard(|c| match c.get_text() {
            Ok(t) => Ok(t),
            Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
            Err(e) => Err(e.into()),
        })
    }
    fn set_text(&mut self, t: &str) -> Result<()> {
        with_clipboard(|c| Ok(c.set_text(t.to_string())?))
    }
}

pub fn platform() -> Result<Platform> {
    let d = connect()?;
    if d.conn.extension_information(x11rb::protocol::xtest::X11_EXTENSION_NAME)?.is_none() {
        bail!("the X server has no XTEST extension, so input cannot be sent");
    }
    let map = KeyMap::load(&d.conn)?;
    let desc = format!("X11 {}x{}", d.root_w, d.root_h);
    Ok(Platform {
        screen: Box::new(X11Screen(d.clone())),
        input: Box::new(X11Input { d, map, shift_held: false }),
        clipboard: Box::new(X11Clipboard),
        indicator: Box::new(Banner::default()),
        description: desc,
    })
}

/// Where the pointer is on this display (used by tests and `doctor`).
pub fn pointer_position() -> Result<(i32, i32)> {
    let d = connect()?;
    let r = d.conn.query_pointer(d.root)?.reply()?;
    Ok((r.root_x as i32, r.root_y as i32))
}

// ---------------------------------------------------------------------------
// Viewer window (controller side)

pub use crate::ViewerEvent;

pub struct Viewer {
    d: Arc<Display>,
    win: u32,
    gc: u32,
    map: KeyMap,
    win_w: u32,
    win_h: u32,
    wm_delete: u32,
    remote_w: u32,
    remote_h: u32,
    scratch: Vec<u8>,
    /// The last picture, kept to redraw when the window is uncovered or resized.
    last: Vec<u8>,
    redraw: bool,
}

impl Viewer {
    pub fn open(title: &str, width: u32, height: u32) -> Result<Viewer> {
        let d = connect()?;
        let c = &d.conn;
        let screen = &c.setup().roots[0];
        let (w, h) = (width.min(d.root_w as u32).max(64), height.min(d.root_h as u32).max(64));
        let win = c.generate_id()?;
        c.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            d.root,
            0,
            0,
            w as u16,
            h as u16,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            0,
            &xproto::CreateWindowAux::new().background_pixel(screen.black_pixel).event_mask(
                xproto::EventMask::EXPOSURE
                    | xproto::EventMask::STRUCTURE_NOTIFY
                    | xproto::EventMask::KEY_PRESS
                    | xproto::EventMask::KEY_RELEASE
                    | xproto::EventMask::BUTTON_PRESS
                    | xproto::EventMask::BUTTON_RELEASE
                    | xproto::EventMask::POINTER_MOTION,
            ),
        )?;
        c.change_property8(
            xproto::PropMode::REPLACE,
            win,
            xproto::AtomEnum::WM_NAME,
            xproto::AtomEnum::STRING,
            title.as_bytes(),
        )?;
        let protocols = c.intern_atom(false, b"WM_PROTOCOLS")?.reply()?.atom;
        let delete = c.intern_atom(false, b"WM_DELETE_WINDOW")?.reply()?.atom;
        c.change_property32(xproto::PropMode::REPLACE, win, protocols, xproto::AtomEnum::ATOM, &[delete])?;
        let gc = c.generate_id()?;
        c.create_gc(gc, win, &xproto::CreateGCAux::new())?;
        c.map_window(win)?;
        c.flush()?;
        let map = KeyMap::load(c)?;
        Ok(Viewer {
            d: d.clone(),
            win,
            gc,
            map,
            win_w: w,
            win_h: h,
            wm_delete: delete,
            remote_w: 1,
            remote_h: 1,
            scratch: Vec::new(),
            last: Vec::new(),
            redraw: false,
        })
    }

    /// Scale and offset that fit the remote screen in the window.
    fn fit(&self) -> (f64, i32, i32) {
        let s = (self.win_w as f64 / self.remote_w as f64).min(self.win_h as f64 / self.remote_h as f64);
        let ox = ((self.win_w as f64 - self.remote_w as f64 * s) / 2.0) as i32;
        let oy = ((self.win_h as f64 - self.remote_h as f64 * s) / 2.0) as i32;
        (s, ox, oy)
    }

    pub fn to_remote(&self, x: i32, y: i32) -> (i32, i32) {
        let (s, ox, oy) = self.fit();
        let rx = (((x - ox) as f64) / s).round() as i32;
        let ry = (((y - oy) as f64) / s).round() as i32;
        (rx.clamp(0, self.remote_w as i32 - 1), ry.clamp(0, self.remote_h as i32 - 1))
    }

    /// Draw the remote screen, scaled to fit.
    pub fn present(&mut self, width: u32, height: u32, bgra: &[u8]) -> Result<()> {
        self.last.clear();
        self.last.extend_from_slice(bgra);
        self.draw(width, height)
    }

    fn draw(&mut self, width: u32, height: u32) -> Result<()> {
        let bgra = std::mem::take(&mut self.last);
        let r = self.draw_from(width, height, &bgra);
        self.last = bgra;
        r
    }

    fn draw_from(&mut self, width: u32, height: u32, bgra: &[u8]) -> Result<()> {
        if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
            return Ok(());
        }
        self.remote_w = width.max(1);
        self.remote_h = height.max(1);
        let (s, ox, oy) = self.fit();
        let dw = ((width as f64 * s) as u32).clamp(1, self.win_w);
        let dh = ((height as f64 * s) as u32).clamp(1, self.win_h);
        // Nearest-neighbour scale into a scratch buffer.
        self.scratch.resize((dw * dh * 4) as usize, 0);
        for y in 0..dh {
            let sy = ((y as f64 / s) as u32).min(height - 1);
            for x in 0..dw {
                let sx = ((x as f64 / s) as u32).min(width - 1);
                let si = ((sy * width + sx) * 4) as usize;
                let di = ((y * dw + x) * 4) as usize;
                self.scratch[di..di + 4].copy_from_slice(&bgra[si..si + 4]);
            }
        }
        // Send in strips that stay under the X request size limit.
        let max_req = (self.d.conn.maximum_request_bytes().saturating_sub(64)).max(16 * 1024);
        let rows = ((max_req / (dw as usize * 4)).max(1) as u32).min(dh);
        let mut y = 0;
        while y < dh {
            let h = rows.min(dh - y);
            let start = (y * dw * 4) as usize;
            let end = ((y + h) * dw * 4) as usize;
            self.d.conn.put_image(
                xproto::ImageFormat::Z_PIXMAP,
                self.win,
                self.gc,
                dw as u16,
                h as u16,
                (ox) as i16,
                (oy + y as i32) as i16,
                0,
                self.d.depth,
                &self.scratch[start..end],
            )?;
            y += h;
        }
        self.d.conn.flush()?;
        Ok(())
    }

    /// Events since the last call.
    pub fn poll(&mut self) -> Result<Vec<ViewerEvent>> {
        use x11rb::protocol::Event;
        let mut out = Vec::new();
        while let Some(ev) = self.d.conn.poll_for_event()? {
            match ev {
                Event::MotionNotify(e) => {
                    let (x, y) = self.to_remote(e.event_x as i32, e.event_y as i32);
                    out.push(ViewerEvent::Motion(x, y));
                }
                Event::ButtonPress(e) | Event::ButtonRelease(e) => {
                    let down = e.response_type & 0x7f == xproto::BUTTON_PRESS_EVENT;
                    let (x, y) = self.to_remote(e.event_x as i32, e.event_y as i32);
                    out.push(ViewerEvent::Motion(x, y));
                    match e.detail {
                        1 => out.push(ViewerEvent::Button(Button::Left, down)),
                        2 => out.push(ViewerEvent::Button(Button::Middle, down)),
                        3 => out.push(ViewerEvent::Button(Button::Right, down)),
                        4 if down => out.push(ViewerEvent::Scroll(0, -1)),
                        5 if down => out.push(ViewerEvent::Scroll(0, 1)),
                        6 if down => out.push(ViewerEvent::Scroll(-1, 0)),
                        7 if down => out.push(ViewerEvent::Scroll(1, 0)),
                        _ => {}
                    }
                }
                Event::KeyPress(e) | Event::KeyRelease(e) => {
                    let down = e.response_type & 0x7f == xproto::KEY_PRESS_EVENT;
                    let shift = u16::from(e.state) & u16::from(xproto::KeyButMask::SHIFT) != 0;
                    let ks = self.map.keysym(e.detail, shift);
                    if ks != 0 {
                        out.push(ViewerEvent::Key(ks, down));
                    }
                }
                Event::ConfigureNotify(e) => {
                    let (w, h) = ((e.width as u32).max(1), (e.height as u32).max(1));
                    if (w, h) != (self.win_w, self.win_h) {
                        self.win_w = w;
                        self.win_h = h;
                        self.redraw = true;
                    }
                }
                Event::Expose(e) if e.count == 0 => self.redraw = true,
                Event::ClientMessage(e)
                    if e.data.as_data32()[0] == self.wm_delete => {
                        out.push(ViewerEvent::Close);
                    }
                _ => {}
            }
        }
        if self.redraw && !self.last.is_empty() {
            self.redraw = false;
            let (w, h) = (self.remote_w, self.remote_h);
            self.draw(w, h)?;
        }
        Ok(out)
    }

    pub fn window_id(&self) -> u32 {
        self.win
    }
}

// ---------------------------------------------------------------------------
// Session banner (host side)

/// A small cobalt box in the top-right corner of the host's screen while a
/// session is on. It runs on its own connection and thread.
#[derive(Default)]
pub struct Banner {
    running: Option<(Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>)>,
}

impl Indicator for Banner {
    fn show(&mut self, text: &str) {
        self.hide();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let text: Vec<u8> = text.chars().map(|c| if c.is_ascii() && !c.is_control() { c as u8 } else { b'?' }).take(200).collect();
        let t = std::thread::spawn(move || {
            if let Err(e) = banner_loop(&text, &flag) {
                eprintln!("session banner: {e:#}");
            }
        });
        self.running = Some((stop, t));
    }

    fn hide(&mut self) {
        if let Some((stop, t)) = self.running.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = t.join();
        }
    }
}

impl Drop for Banner {
    fn drop(&mut self) {
        self.hide();
    }
}

fn banner_loop(text: &[u8], stop: &std::sync::atomic::AtomicBool) -> Result<()> {
    let d = connect()?;
    let c = &d.conn;
    let (w, h) = (6 * text.len() as u16 + 16, 20u16);
    let x = d.root_w.saturating_sub(w + 8) as i16;
    let win = c.generate_id()?;
    let cobalt = 0x1F3CFF;
    c.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        win,
        d.root,
        x,
        8,
        w,
        h,
        0,
        xproto::WindowClass::INPUT_OUTPUT,
        0,
        &xproto::CreateWindowAux::new()
            .background_pixel(cobalt)
            .override_redirect(1)
            .event_mask(xproto::EventMask::EXPOSURE),
    )?;
    let font = c.generate_id()?;
    let have_font = c.open_font(font, b"fixed")?.check().is_ok();
    let gc = c.generate_id()?;
    let mut aux = xproto::CreateGCAux::new().foreground(0xFFFFFF).background(cobalt);
    if have_font {
        aux = aux.font(font);
    }
    c.create_gc(gc, win, &aux)?;
    c.map_window(win)?;
    c.flush()?;
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        while let Some(ev) = c.poll_for_event()? {
            if let x11rb::protocol::Event::Expose(_) = ev
                && have_font
            {
                c.image_text8(win, gc, 8, 14, text)?;
                c.flush()?;
            }
        }
        // Stay on top of windows mapped after us.
        c.configure_window(win, &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE))?;
        c.flush()?;
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    c.destroy_window(win)?;
    c.flush()?;
    Ok(())
}
