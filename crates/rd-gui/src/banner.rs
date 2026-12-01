//! The session banner on the Mac: a slim white bar at the top of the screen, above every window,
//! shown while another of your devices is using this Mac: "<name> is controlling this computer"
//! and a Stop button. It is its own small process (started and stopped by the host) and closes
//! itself if the app that started it is gone.
//!
//! Stop does not hide the banner (that would leave a session running with nothing to show for it).
//! It asks the otherhand window on this Mac to end the sessions: it leaves a short-lived request
//! file in the app folder, and the window answers by restarting its listener, which closes every
//! open session. The host then takes the banner down by itself.

use crate::gfx::Gui;
use crate::shell::{Ev, FrameBuf, Handler, Shell, pack};
use crate::theme::{self, ACCENT, PAPER};
use crate::viewer::{Glyph, Look, bar_button, btn_width};
use egui::{Align, Frame, Layout, Margin, Pos2, Rect, Stroke, StrokeKind, UiBuilder};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const WIDTH: f32 = 520.0;
pub const HEIGHT: f32 = 48.0;

#[cfg(unix)]
unsafe extern "C" {
    fn getppid() -> i32;
}

/// The request file Stop leaves in the app folder.
const STOP_FILE: &str = "session-stop";
/// A request older than this is stale (the window was not there to answer it) and is ignored.
const STOP_FRESH: Duration = Duration::from_secs(20);

/// Ask the otherhand window to end the sessions on this computer.
pub fn request_stop(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(STOP_FILE), b"stop")
}

/// For the otherhand window: was Stop pressed on the banner? Removes the request either way, and
/// only a fresh one counts.
pub fn take_stop_request(dir: &Path) -> bool {
    let path = dir.join(STOP_FILE);
    let Ok(meta) = std::fs::metadata(&path) else { return false };
    let fresh = meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < STOP_FRESH);
    let _ = std::fs::remove_file(&path);
    fresh
}

/// What the host tells the banner is "otherhand session: <name> (view, input, clipboard)".
/// Returns the sentence to show: "<name> is controlling this computer", or "is viewing" when the
/// other device may only watch.
pub fn sentence(text: &str) -> String {
    let prefix = format!("{} session: ", rd_core::names::APP_NAME);
    let Some(rest) = text.strip_prefix(&prefix) else {
        return "Another of your devices is controlling this computer".to_string();
    };
    let (name, perms) = match rest.rsplit_once(" (") {
        Some((n, p)) if p.ends_with(')') => (n.trim(), p.trim_end_matches(')')),
        _ => (rest.trim(), "input"),
    };
    let name = if name.is_empty() { "Another of your devices" } else { name };
    let verb = if perms.contains("input") { "controlling" } else { "viewing" };
    format!("{name} is {verb} this computer")
}

pub struct BannerApp {
    gui: Option<Gui>,
    text: String,
    parent: i32,
    ticks: u32,
    /// Where the app folder is (None in the screenshot, which never writes anything).
    home: Option<PathBuf>,
    /// When Stop was pressed. The banner says "Stopping…" until the host takes it down.
    stopping: Option<Instant>,
    pending_stop: bool,
}

impl BannerApp {
    pub fn new(text: String) -> BannerApp {
        #[cfg(unix)]
        let parent = unsafe { getppid() };
        #[cfg(not(unix))]
        let parent = 0;
        BannerApp { gui: Some(Gui::new()), text, parent, ticks: 0, home: crate::engine::app_home().ok().map(|h| h.dir), stopping: None, pending_stop: false }
    }

    /// For `--screenshot banner`: nothing is written anywhere.
    pub fn demo(text: String) -> BannerApp {
        BannerApp { home: None, ..BannerApp::new(text) }
    }

    /// For `--screenshot banner-stopping`.
    pub fn demo_stopping(text: String) -> BannerApp {
        BannerApp { stopping: Some(Instant::now()), ..BannerApp::demo(text) }
    }
}

impl Handler for BannerApp {
    fn event(&mut self, ev: Ev, sh: &mut dyn Shell) {
        if let Some(g) = &mut self.gui {
            g.feed(&ev, sh);
        }
        sh.redraw();
    }

    fn tick(&mut self, sh: &mut dyn Shell) {
        self.ticks += 1;
        #[cfg(unix)]
        if self.ticks % 60 == 0 && unsafe { getppid() } != self.parent {
            // The app that started this banner is gone: do not leave it up.
            sh.quit();
            return;
        }
        // Stop did not take effect in a few seconds: say so by offering Stop again.
        if self.stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
            self.stopping = None;
            if let Some(g) = &mut self.gui {
                g.request_pass();
            }
        }
        let Some(mut gui) = self.gui.take() else { return };
        if self.stopping.is_some() {
            gui.request_pass();
        }
        if gui.due() {
            let sentence = sentence(&self.text);
            let stopping = self.stopping.is_some();
            let mut stop = false;
            gui.run(sh, |ui| {
                let frame = Frame::new().fill(PAPER).inner_margin(Margin::symmetric(14, 8));
                egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                    let full = ui.max_rect();
                    let label = if stopping { "Stopping…" } else { "Stop" };
                    let right_w = btn_width(ui, label, false);
                    let right = Rect::from_min_max(Pos2::new(full.max.x - right_w, full.min.y), full.max);
                    let left = Rect::from_min_max(full.min, Pos2::new(right.min.x - 14.0, full.max.y));
                    ui.scope_builder(UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        theme::mark(ui, 24.0, ACCENT);
                        ui.add(egui::Label::new(theme::strong(sentence.clone())).truncate());
                    });
                    ui.scope_builder(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)), |ui| {
                        // Red while it can be pressed; plain once it has been.
                        let look = if stopping { Look::Quiet } else { Look::Danger };
                        if bar_button(ui, Glyph::Stop, label, look, false).clicked() && !stopping {
                            stop = true;
                        }
                    });
                });
                // A cobalt edge all round, so the banner is easy to see on any desktop.
                ui.painter().rect_stroke(ui.max_rect(), 0.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
            });
            if stop {
                self.pending_stop = true;
            }
            sh.redraw();
        }
        self.gui = Some(gui);
        if self.pending_stop {
            self.pending_stop = false;
            if let Some(dir) = &self.home {
                match request_stop(dir) {
                    Ok(()) => self.stopping = Some(Instant::now()),
                    Err(e) => tracing::warn!("could not ask for the session to stop: {e}"),
                }
            }
        }
    }

    fn paint(&mut self, fb: &mut FrameBuf) {
        fb.px.fill(pack(0xFF, 0xFF, 0xFF));
        if let Some(g) = &self.gui {
            g.paint(fb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sentence_names_the_other_device() {
        assert_eq!(sentence("otherhand session: Laptop (view, input, clipboard)"), "Laptop is controlling this computer");
        assert_eq!(sentence("otherhand session: Sam's Mac (mini) (view, input)"), "Sam's Mac (mini) is controlling this computer");
        assert_eq!(sentence("otherhand session: Laptop (view)"), "Laptop is viewing this computer");
        assert_eq!(sentence("otherhand: another of your devices is controlling this Mac"), "Another of your devices is controlling this computer");
    }

    #[test]
    fn a_stop_request_is_taken_once_and_only_when_fresh() {
        let dir = std::env::temp_dir().join(format!("otherhand-stop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!take_stop_request(&dir), "nothing asked yet");
        request_stop(&dir).unwrap();
        assert!(take_stop_request(&dir), "a fresh request counts");
        assert!(!take_stop_request(&dir), "and only once");
        // An old one (nobody was there to answer it) is dropped, not acted on.
        request_stop(&dir).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(120);
        std::fs::File::options().write(true).open(dir.join(STOP_FILE)).unwrap().set_modified(old).unwrap();
        assert!(!take_stop_request(&dir), "a stale request is ignored");
        assert!(!dir.join(STOP_FILE).exists(), "and removed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
