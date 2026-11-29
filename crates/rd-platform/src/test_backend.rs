//! A platform with no OS behind it: a generated picture, recorded input and an
//! in-memory clipboard. Used by the automated tests and `--platform test`.

use crate::{Clipboard, Image, Indicator, Input, Platform, Screen};
use anyhow::Result;
use rd_core::proto::{Button, Monitor};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub enum Recorded {
    Move(i32, i32),
    Button(Button, bool),
    Scroll(i32, i32),
    Key(u32, bool),
}

#[derive(Clone, Default)]
pub struct TestHandle {
    pub input: Arc<Mutex<Vec<Recorded>>>,
    pub clipboard: Arc<Mutex<String>>,
    /// "show: <text>" and "hide", in order.
    pub indicator: Arc<Mutex<Vec<String>>>,
}

struct TestIndicator(TestHandle);

impl Indicator for TestIndicator {
    fn show(&mut self, text: &str) {
        self.0.indicator.lock().unwrap().push(format!("show: {text}"));
    }
    fn hide(&mut self) {
        self.0.indicator.lock().unwrap().push("hide".into());
    }
}

pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 200;

struct TestScreen {
    tick: u32,
}

impl Screen for TestScreen {
    fn monitors(&mut self) -> Result<Vec<Monitor>> {
        Ok(vec![
            Monitor { index: 0, name: "test-0".into(), x: 0, y: 0, width: WIDTH, height: HEIGHT, primary: true },
            Monitor { index: 1, name: "test-1".into(), x: WIDTH as i32, y: 0, width: WIDTH / 2, height: HEIGHT / 2, primary: false },
        ])
    }

    fn capture(&mut self, m: &Monitor) -> Result<Image> {
        self.tick = self.tick.wrapping_add(1);
        let (w, h) = (m.width, m.height);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        // A fixed gradient plus a square that moves each capture.
        let sq = (self.tick * 4) % w.saturating_sub(16).max(1);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let in_sq = x >= sq && x < sq + 16 && (8..24).contains(&y);
                bgra[i] = if in_sq { 255 } else { (x * 255 / w) as u8 };
                bgra[i + 1] = if in_sq { 255 } else { (y * 255 / h) as u8 };
                bgra[i + 2] = if in_sq { 255 } else { (m.index * 120) as u8 };
                bgra[i + 3] = 255;
            }
        }
        Ok(Image { width: w, height: h, bgra })
    }
}

struct TestInput(TestHandle);

impl Input for TestInput {
    fn pointer_move(&mut self, x: i32, y: i32) -> Result<()> {
        self.0.input.lock().unwrap().push(Recorded::Move(x, y));
        Ok(())
    }
    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        self.0.input.lock().unwrap().push(Recorded::Button(b, down));
        Ok(())
    }
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.0.input.lock().unwrap().push(Recorded::Scroll(dx, dy));
        Ok(())
    }
    fn key(&mut self, k: u32, down: bool) -> Result<()> {
        self.0.input.lock().unwrap().push(Recorded::Key(k, down));
        Ok(())
    }
}

struct TestClipboard(TestHandle);

impl Clipboard for TestClipboard {
    fn get_text(&mut self) -> Result<String> {
        Ok(self.0.clipboard.lock().unwrap().clone())
    }
    fn set_text(&mut self, t: &str) -> Result<()> {
        *self.0.clipboard.lock().unwrap() = t.to_string();
        Ok(())
    }
}

pub fn platform(handle: TestHandle) -> Platform {
    Platform {
        screen: Box::new(TestScreen { tick: 0 }),
        input: Box::new(TestInput(handle.clone())),
        clipboard: Box::new(TestClipboard(handle.clone())),
        indicator: Box::new(TestIndicator(handle)),
        description: "test picture, recorded input".into(),
    }
}
