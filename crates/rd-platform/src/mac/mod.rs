//! macOS host: screen capture (CoreGraphics), input injection (CGEvent), clipboard text
//! (pbcopy/pbpaste), the permission checks for Screen Recording and Accessibility, the approval
//! dialog and the session banner.
//!
//! All system calls are looked up by name at run time (see `cg`), so this builds from Linux with
//! no Apple SDK. The two permissions belong to the app: macOS asks the person once, in System
//! Settings, and remembers the answer for that exact build of the app.

mod cg;
mod input;

use crate::{Clipboard, Image, Indicator, Platform, Screen};
use anyhow::{Context, Result, anyhow, bail};
use rd_core::proto::Monitor;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

/// What macOS lets this app do right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permissions {
    /// Screen Recording: needed to see the screen.
    pub screen_recording: bool,
    /// Accessibility: needed to move the pointer and type.
    pub accessibility: bool,
}

/// Read both permissions. Cheap and silent: it never shows a prompt.
pub fn permissions() -> Permissions {
    match cg::api() {
        Ok(a) => Permissions { screen_recording: unsafe { (a.preflight_screen)() }, accessibility: unsafe { (a.ax_trusted)() } },
        Err(_) => Permissions { screen_recording: false, accessibility: false },
    }
}

/// Ask macOS to show its Screen Recording prompt (it also adds the app to the list in Settings).
pub fn request_screen_recording() -> bool {
    cg::api().map(|a| unsafe { (a.request_screen)() }).unwrap_or(false)
}

/// Ask macOS to show its Accessibility prompt (it also adds the app to the list in Settings).
pub fn request_accessibility() -> bool {
    let Ok(a) = cg::api() else { return false };
    unsafe {
        let keys = [a.ax_prompt_key];
        let vals = [a.cf_true];
        let dict = (a.dict_create)(std::ptr::null(), keys.as_ptr(), vals.as_ptr(), 1, a.dict_key_callbacks, a.dict_value_callbacks);
        if dict.is_null() {
            return (a.ax_trusted)();
        }
        let r = (a.ax_trusted_with_options)(dict);
        (a.release)(dict);
        r
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Pane {
    ScreenRecording,
    Accessibility,
}

/// Open the right page of System Settings. It only opens the page: the person flips the switch.
pub fn open_settings(pane: Pane) {
    let anchor = match pane {
        Pane::ScreenRecording => "Privacy_ScreenCapture",
        Pane::Accessibility => "Privacy_Accessibility",
    };
    let _ = Command::new("/usr/bin/open")
        .arg(format!("x-apple.systempreferences:com.apple.preference.security?{anchor}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub const SCREEN_RECORDING_HELP: &str =
    "System Settings > Privacy & Security > Screen & System Audio Recording, then switch otherhand on";
pub const ACCESSIBILITY_HELP: &str = "System Settings > Privacy & Security > Accessibility, then switch otherhand on";

fn osascript_text(s: &str) -> String {
    s.chars().map(|c| if c == '"' || c == '\\' { '\'' } else { c }).filter(|c| !c.is_control()).collect()
}

/// A yes/no box on this Mac's screen. No answer within a minute counts as no.
pub fn ask_dialog(title: &str, text: &str) -> bool {
    let script = format!(
        "display dialog \"{}\" with title \"{}\" buttons {{\"Don't allow\", \"Allow\"}} default button \"Don't allow\" cancel button \"Don't allow\" with icon caution giving up after 60",
        osascript_text(text),
        osascript_text(title)
    );
    match Command::new("/usr/bin/osascript").arg("-e").arg(script).stdin(Stdio::null()).output() {
        Ok(o) if o.status.success() => {
            let out = String::from_utf8_lossy(&o.stdout);
            out.contains("button returned:Allow") && !out.contains("gave up:true")
        }
        _ => false,
    }
}

static BANNER_CMD: OnceLock<Vec<String>> = OnceLock::new();

/// Program (and leading arguments) that shows the session banner: it is run with the banner text
/// added as the last argument and is stopped when the session ends. If none is set, a Notification
/// Centre message is used instead.
pub fn set_banner_command(cmd: Vec<String>) {
    let _ = BANNER_CMD.set(cmd);
}

#[derive(Default)]
struct Banner {
    child: Option<Child>,
}

impl Indicator for Banner {
    fn show(&mut self, text: &str) {
        self.hide();
        match BANNER_CMD.get().filter(|c| !c.is_empty()) {
            Some(cmd) => {
                let mut c = Command::new(&cmd[0]);
                c.args(&cmd[1..]).arg(text).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                self.child = c.spawn().ok();
            }
            None => {
                let script = format!("display notification \"{}\" with title \"otherhand\"", osascript_text(text));
                let _ = Command::new("/usr/bin/osascript").arg("-e").arg(script).stdin(Stdio::null()).spawn();
            }
        }
    }

    fn hide(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Banner {
    fn drop(&mut self) {
        self.hide();
    }
}

struct MacClipboard;

fn clip_env(c: &mut Command) -> &mut Command {
    // pbcopy and pbpaste follow the locale; an app started from the Finder has none.
    c.env("LANG", "en_US.UTF-8").env("LC_ALL", "en_US.UTF-8")
}

impl Clipboard for MacClipboard {
    fn get_text(&mut self) -> Result<String> {
        let out = clip_env(&mut Command::new("/usr/bin/pbpaste")).stdin(Stdio::null()).output().context("pbpaste")?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn set_text(&mut self, text: &str) -> Result<()> {
        use std::io::Write;
        let mut child = clip_env(&mut Command::new("/usr/bin/pbcopy")).stdin(Stdio::piped()).spawn().context("pbcopy")?;
        child.stdin.take().ok_or_else(|| anyhow!("pbcopy has no input"))?.write_all(text.as_bytes())?;
        let st = child.wait()?;
        if !st.success() {
            bail!("pbcopy failed");
        }
        Ok(())
    }
}

struct MacScreen;

impl Screen for MacScreen {
    fn monitors(&mut self) -> Result<Vec<Monitor>> {
        Ok(cg::displays()?
            .iter()
            .enumerate()
            .map(|(i, d)| Monitor {
                index: i as u32,
                name: format!("Display {}", i + 1),
                x: (d.bounds.origin.x * d.scale).round() as i32,
                y: (d.bounds.origin.y * d.scale).round() as i32,
                width: d.px_w,
                height: d.px_h,
                primary: d.main,
            })
            .collect())
    }

    fn capture(&mut self, m: &Monitor) -> Result<Image> {
        let a = cg::api()?;
        let ds = cg::displays()?;
        let d = ds.get(m.index as usize).ok_or_else(|| anyhow!("display {} is gone", m.index + 1))?;
        let img = unsafe {
            if let Some(f) = a.display_create_image {
                f(d.id)
            } else if let Some(f) = a.window_list_create_image {
                // On-screen windows only, no framing, in the display's area.
                f(d.bounds, 1, 0, 0)
            } else {
                std::ptr::null_mut()
            }
        };
        if img.is_null() {
            bail!("macOS gave no picture of the screen");
        }
        let r = unsafe { copy_image(a, img) };
        unsafe { (a.release)(img) };
        r
    }
}

/// Copy a CGImage out as BGRA rows, alpha 255.
unsafe fn copy_image(a: &cg::Api, img: *const std::ffi::c_void) -> Result<Image> {
    unsafe {
        let (w, h) = ((a.image_width)(img), (a.image_height)(img));
        let (bpr, bpp, info) = ((a.image_bytes_per_row)(img), (a.image_bits_per_pixel)(img), (a.image_bitmap_info)(img));
        if bpp != 32 || w == 0 || h == 0 {
            bail!("unexpected picture format ({bpp} bits per pixel)");
        }
        let provider = (a.image_data_provider)(img);
        if provider.is_null() {
            bail!("the picture has no data");
        }
        let data = (a.provider_copy_data)(provider);
        if data.is_null() {
            bail!("could not read the picture");
        }
        let len = (a.data_length)(data).max(0) as usize;
        let ptr = (a.data_ptr)(data);
        let res = (|| {
            if ptr.is_null() || len < bpr * (h - 1) + w * 4 {
                bail!("the picture data is shorter than its size");
            }
            let src = std::slice::from_raw_parts(ptr, len);
            let order = info & 0x7000;
            let alpha = info & 0x1f;
            let alpha_first = alpha == 2 || alpha == 6 || alpha == 4;
            let little = order == 0x2000;
            // Byte order in memory, as indexes of (B, G, R).
            let (ib, ig, ir) = match (little, alpha_first) {
                (true, true) => (0, 1, 2),   // B G R A
                (false, true) => (3, 2, 1),  // A R G B
                (false, false) => (2, 1, 0), // R G B A
                (true, false) => (1, 2, 3),  // A B G R
            };
            let mut out = vec![255u8; w * h * 4];
            for y in 0..h {
                let row = &src[y * bpr..y * bpr + w * 4];
                let dst = &mut out[y * w * 4..(y + 1) * w * 4];
                if (ib, ig, ir) == (0, 1, 2) {
                    dst.copy_from_slice(row);
                    for px in dst.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                } else {
                    for (s, d) in row.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        d[0] = s[ib];
                        d[1] = s[ig];
                        d[2] = s[ir];
                    }
                }
            }
            Ok(Image { width: w as u32, height: h as u32, bgra: out })
        })();
        (a.release)(data);
        res
    }
}

/// The Mac host. Fails with an instruction if Screen Recording is not allowed yet; the
/// controller sees that text. Accessibility is checked when input arrives, so a session can still
/// show the screen while the person is switching it on.
pub fn platform() -> Result<Platform> {
    let a = cg::api()?;
    let p = permissions();
    if !p.screen_recording && std::env::var_os("OTHERHAND_MAC_SKIP_PERMISSION_CHECK").is_none() {
        bail!("otherhand is not allowed to see this Mac's screen yet. On this Mac open {SCREEN_RECORDING_HELP}.");
    }
    let mut screen = MacScreen;
    let ms = screen.monitors()?;
    let m = ms.iter().find(|m| m.primary).or(ms.first()).ok_or_else(|| anyhow!("this Mac reports no display"))?;
    let scale = cg::displays()?.first().map(|d| d.scale).unwrap_or(1.0);
    let description = format!(
        "macOS {}x{}{}, {} display(s); screen recording {}, accessibility {}",
        m.width,
        m.height,
        if scale > 1.0 { format!(" ({scale}x)") } else { String::new() },
        ms.len(),
        if p.screen_recording { "on" } else { "off" },
        if p.accessibility { "on" } else { "off" }
    );
    let _ = a;
    Ok(Platform {
        screen: Box::new(screen),
        input: Box::new(input::MacInput::new()),
        clipboard: Box::new(MacClipboard),
        indicator: Box::new(Banner::default()),
        description,
    })
}

/// Where the pointer is now, in desktop pixels.
pub fn pointer_position() -> Result<(i32, i32)> {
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
    let ds = cg::displays()?;
    let d = ds.iter().find(|d| {
        p.x >= d.bounds.origin.x && p.x < d.bounds.origin.x + d.bounds.size.width && p.y >= d.bounds.origin.y && p.y < d.bounds.origin.y + d.bounds.size.height
    });
    let (sc, ox, oy) = d.map(|d| (d.scale, d.bounds.origin.x, d.bounds.origin.y)).unwrap_or((1.0, 0.0, 0.0));
    Ok((((ox + (p.x - ox)) * sc).round() as i32, ((oy + (p.y - oy)) * sc).round() as i32))
}
