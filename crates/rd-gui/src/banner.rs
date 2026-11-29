//! The session banner on the Mac: a thin strip at the top of the screen, above every window,
//! that clicks pass through, shown while someone is controlling this Mac. It is its own small
//! process (started and stopped by the host) and closes itself if the app that started it is gone.

use crate::theme::{self, ACCENT, SIGNAL};
use crate::gfx::Gui;
use crate::shell::{Ev, FrameBuf, Handler, Shell, pack};
use egui::{Color32, Frame, RichText};

pub const WIDTH: f32 = 560.0;
pub const HEIGHT: f32 = 32.0;

#[cfg(unix)]
unsafe extern "C" {
    fn getppid() -> i32;
}

pub struct BannerApp {
    gui: Option<Gui>,
    text: String,
    parent: i32,
    ticks: u32,
}

impl BannerApp {
    pub fn new(text: String) -> BannerApp {
        #[cfg(unix)]
        let parent = unsafe { getppid() };
        #[cfg(not(unix))]
        let parent = 0;
        BannerApp { gui: Some(Gui::new()), text, parent, ticks: 0 }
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
        let Some(mut gui) = self.gui.take() else { return };
        if gui.due() {
            let text = self.text.clone();
            gui.run(sh, |ui| {
                egui::CentralPanel::default().frame(Frame::new().fill(ACCENT).inner_margin(egui::Margin::symmetric(10, 0))).show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        theme::mark(ui, 22.0, Color32::WHITE);
                        ui.add_space(4.0);
                        theme::dot(ui, SIGNAL, true);
                        ui.label(RichText::new(text.clone()).family(theme::semibold_family()).color(Color32::WHITE));
                    });
                });
            });
            sh.redraw();
        }
        self.gui = Some(gui);
    }

    fn paint(&mut self, fb: &mut FrameBuf) {
        fb.px.fill(pack(0x1F, 0x3C, 0xFF));
        if let Some(g) = &self.gui {
            g.paint(fb);
        }
    }
}
