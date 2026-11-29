//! First video format: the screen is cut into 64x64 tiles and only changed tiles
//! are sent, each compressed with LZ4 (safe Rust decoder). Hardware H.264 comes in
//! a later milestone; this format keeps the first build simple and lossless.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const TILE: u32 = 64;
pub const MAX_SIDE: u32 = 8192;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// LZ4 block of `w*h*4` bytes, BGRA rows.
    pub data: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Frame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    /// All tiles are present (the receiver can start from this frame).
    pub full: bool,
    pub tiles: Vec<Tile>,
}

/// Remembers the last frame sent, to send only what changed.
#[derive(Default)]
pub struct Encoder {
    prev: Vec<u8>,
    width: u32,
    height: u32,
    seq: u64,
}

fn tile_bytes(buf: &[u8], width: u32, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        let start = ((row * width + x) * 4) as usize;
        out.extend_from_slice(&buf[start..start + (w * 4) as usize]);
    }
    out
}

fn tile_differs(a: &[u8], b: &[u8], width: u32, x: u32, y: u32, w: u32, h: u32) -> bool {
    (y..y + h).any(|row| {
        let s = ((row * width + x) * 4) as usize;
        let e = s + (w * 4) as usize;
        a[s..e] != b[s..e]
    })
}

impl Encoder {
    /// Encode a BGRA image. Returns `None` when nothing changed.
    pub fn encode(&mut self, bgra: &[u8], width: u32, height: u32, force_full: bool) -> Result<Option<Frame>> {
        ensure!(width > 0 && height > 0 && width <= MAX_SIDE && height <= MAX_SIDE, "bad size");
        ensure!(bgra.len() == (width * height * 4) as usize, "image size does not match");
        let full = force_full || width != self.width || height != self.height || self.prev.is_empty();
        let mut tiles = Vec::new();
        let mut y = 0;
        while y < height {
            let h = TILE.min(height - y);
            let mut x = 0;
            while x < width {
                let w = TILE.min(width - x);
                if full || tile_differs(&self.prev, bgra, width, x, y, w, h) {
                    let raw = tile_bytes(bgra, width, x, y, w, h);
                    tiles.push(Tile {
                        x,
                        y,
                        w,
                        h,
                        data: lz4_flex::block::compress(&raw),
                    });
                }
                x += TILE;
            }
            y += TILE;
        }
        if !full && tiles.is_empty() {
            return Ok(None);
        }
        self.prev.clear();
        self.prev.extend_from_slice(bgra);
        self.width = width;
        self.height = height;
        self.seq += 1;
        Ok(Some(Frame {
            seq: self.seq,
            width,
            height,
            full,
            tiles,
        }))
    }
}

/// The receiver's copy of the screen.
#[derive(Default, Clone)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub seq: u64,
    pub ready: bool,
}

impl Canvas {
    /// Apply a frame. Every tile is checked against the canvas size before use.
    pub fn apply(&mut self, f: &Frame) -> Result<()> {
        ensure!(
            f.width > 0 && f.height > 0 && f.width <= MAX_SIDE && f.height <= MAX_SIDE,
            "bad frame size"
        );
        if f.full || f.width != self.width || f.height != self.height {
            ensure!(f.full, "size changed without a full frame");
            self.width = f.width;
            self.height = f.height;
            self.bgra = vec![0; (f.width * f.height * 4) as usize];
        }
        ensure!(self.ready || f.full, "first frame must be full");
        for t in &f.tiles {
            ensure!(t.w > 0 && t.h > 0 && t.w <= TILE && t.h <= TILE, "bad tile size");
            ensure!(
                t.x.checked_add(t.w).is_some_and(|r| r <= self.width)
                    && t.y.checked_add(t.h).is_some_and(|b| b <= self.height),
                "tile outside the screen"
            );
            let expect = (t.w * t.h * 4) as usize;
            let raw = lz4_flex::block::decompress(&t.data, expect)?;
            ensure!(raw.len() == expect, "tile has the wrong length");
            for row in 0..t.h {
                let dst = (((t.y + row) * self.width + t.x) * 4) as usize;
                let src = (row * t.w * 4) as usize;
                self.bgra[dst..dst + (t.w * 4) as usize]
                    .copy_from_slice(&raw[src..src + (t.w * 4) as usize]);
            }
        }
        self.seq = f.seq;
        self.ready = true;
        Ok(())
    }

    /// Write the canvas as a BMP picture (32-bit, top-down), which every
    /// Windows picture viewer opens.
    pub fn to_bmp(&self) -> Vec<u8> {
        let data = self.width as usize * self.height as usize * 4;
        let mut out = Vec::with_capacity(54 + data);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&((54 + data) as u32).to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(self.width as i32).to_le_bytes());
        out.extend_from_slice(&(-(self.height as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0; 4]); // no compression
        out.extend_from_slice(&(data as u32).to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&self.bgra[..data.min(self.bgra.len())]);
        out
    }

    /// Write the canvas as a binary PPM picture.
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        for px in self.bgra.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, seed: u8) -> Vec<u8> {
        (0..w * h * 4).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    #[test]
    fn full_then_partial_round_trip() {
        let (w, h) = (200, 130);
        let mut enc = Encoder::default();
        let mut canvas = Canvas::default();
        let a = image(w, h, 1);
        let f1 = enc.encode(&a, w, h, false).unwrap().unwrap();
        assert!(f1.full);
        canvas.apply(&f1).unwrap();
        assert_eq!(canvas.bgra, a);

        assert!(enc.encode(&a, w, h, false).unwrap().is_none());

        let mut b = a.clone();
        b[((70 * w + 150) * 4) as usize] ^= 0xff; // one pixel in one tile
        let f2 = enc.encode(&b, w, h, false).unwrap().unwrap();
        assert!(!f2.full);
        assert_eq!(f2.tiles.len(), 1);
        canvas.apply(&f2).unwrap();
        assert_eq!(canvas.bgra, b);
    }

    #[test]
    fn hostile_frames_are_refused() {
        let mut canvas = Canvas::default();
        let partial = Frame { seq: 1, width: 64, height: 64, full: false, tiles: vec![] };
        assert!(canvas.apply(&partial).is_err());
        let huge = Frame { seq: 1, width: 100_000, height: 1, full: true, tiles: vec![] };
        assert!(canvas.apply(&huge).is_err());
        let outside = Frame {
            seq: 1,
            width: 64,
            height: 64,
            full: true,
            tiles: vec![Tile { x: 32, y: 0, w: 64, h: 64, data: vec![] }],
        };
        assert!(canvas.apply(&outside).is_err());
        let liar = Frame {
            seq: 1,
            width: 64,
            height: 64,
            full: true,
            tiles: vec![Tile { x: 0, y: 0, w: 64, h: 64, data: lz4_flex::block::compress(&[0u8; 10]) }],
        };
        assert!(canvas.apply(&liar).is_err());
    }

    #[test]
    fn bmp_header_and_pixels() {
        let c = Canvas { width: 2, height: 1, bgra: vec![1, 2, 3, 255, 4, 5, 6, 255], seq: 0, ready: true };
        let b = c.to_bmp();
        assert_eq!(&b[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize, b.len());
        assert_eq!(i32::from_le_bytes(b[22..26].try_into().unwrap()), -1);
        assert_eq!(&b[54..], &[1, 2, 3, 255, 4, 5, 6, 255]);
    }
}
