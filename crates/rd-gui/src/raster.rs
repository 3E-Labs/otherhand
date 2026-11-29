//! Paints egui's triangles into the pixel buffer on the CPU, so the app needs
//! no graphics driver (it runs the same on a bare VM, a remote session or a
//! Mac, and builds on Linux without any SDK).
//!
//! egui hands over meshes of textured, coloured triangles in premultiplied
//! sRGB. Each triangle is walked a row at a time; a triangle whose corners
//! share one colour and one texture point (every plain rectangle) is filled
//! with a single value, which is what keeps a full-window background cheap.

use crate::shell::{FrameBuf, pack, unpack};
use egui::epaint::{ClippedPrimitive, Primitive, Vertex};
use egui::{TextureId, TexturesDelta};
use std::collections::HashMap;

struct Tex {
    w: usize,
    h: usize,
    /// Premultiplied RGBA.
    px: Vec<[u8; 4]>,
}

#[derive(Default)]
pub struct Renderer {
    textures: HashMap<TextureId, Tex>,
}

#[inline]
fn div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

#[derive(Clone, Copy)]
struct V {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    c: [f32; 4],
}

impl V {
    fn of(v: &Vertex, scale: f32, tex: &Tex) -> V {
        V {
            x: v.pos.x * scale,
            y: v.pos.y * scale,
            u: v.uv.x * tex.w as f32,
            v: v.uv.y * tex.h as f32,
            c: [v.color.r() as f32, v.color.g() as f32, v.color.b() as f32, v.color.a() as f32],
        }
    }
}

impl Renderer {
    /// Apply texture changes (the font atlas) before painting.
    pub fn apply(&mut self, delta: &TexturesDelta) {
        for (id, d) in delta.set.iter().flat_map(|(id, ds)| ds.iter().map(move |d| (id, d))) {
            let egui::ImageData::Color(img) = &d.image;
            let [iw, ih] = img.size;
            let px: Vec<[u8; 4]> = img.pixels.iter().map(|c| c.to_array()).collect();
            match d.pos {
                None => {
                    self.textures.insert(*id, Tex { w: iw, h: ih, px });
                }
                Some([x0, y0]) => {
                    if let Some(t) = self.textures.get_mut(id) {
                        for row in 0..ih {
                            let dst = (y0 + row) * t.w + x0;
                            if dst + iw <= t.px.len() {
                                t.px[dst..dst + iw].copy_from_slice(&px[row * iw..(row + 1) * iw]);
                            }
                        }
                    }
                }
            }
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    pub fn paint(&self, fb: &mut FrameBuf, prims: &[ClippedPrimitive], pixels_per_point: f32) {
        for p in prims {
            let Primitive::Mesh(mesh) = &p.primitive else { continue };
            let Some(tex) = self.textures.get(&mesh.texture_id) else { continue };
            let r = p.clip_rect;
            let clip = (
                ((r.min.x * pixels_per_point).round() as i32).max(0),
                ((r.min.y * pixels_per_point).round() as i32).max(0),
                ((r.max.x * pixels_per_point).round() as i32).min(fb.w as i32),
                ((r.max.y * pixels_per_point).round() as i32).min(fb.h as i32),
            );
            if clip.0 >= clip.2 || clip.1 >= clip.3 {
                continue;
            }
            for t in mesh.indices.chunks_exact(3) {
                let (Some(a), Some(b), Some(c)) =
                    (mesh.vertices.get(t[0] as usize), mesh.vertices.get(t[1] as usize), mesh.vertices.get(t[2] as usize))
                else {
                    continue;
                };
                triangle(fb, clip, V::of(a, pixels_per_point, tex), V::of(b, pixels_per_point, tex), V::of(c, pixels_per_point, tex), tex);
            }
        }
    }
}

#[inline]
fn blend(dst: u32, sr: u32, sg: u32, sb: u32, sa: u32) -> u32 {
    if sa == 255 {
        return pack(sr as u8, sg as u8, sb as u8);
    }
    let (dr, dg, db) = unpack(dst);
    let inv = 255 - sa;
    pack(
        (sr + div255(dr as u32 * inv)).min(255) as u8,
        (sg + div255(dg as u32 * inv)).min(255) as u8,
        (sb + div255(db as u32 * inv)).min(255) as u8,
    )
}

fn sample(tex: &Tex, u: f32, v: f32) -> [u8; 4] {
    let x = (u.floor() as isize).clamp(0, tex.w as isize - 1) as usize;
    let y = (v.floor() as isize).clamp(0, tex.h as isize - 1) as usize;
    tex.px[y * tex.w + x]
}

fn triangle(fb: &mut FrameBuf, clip: (i32, i32, i32, i32), p0: V, p1: V, p2: V, tex: &Tex) {
    let area = (p1.x - p0.x) * (p2.y - p0.y) - (p2.x - p0.x) * (p1.y - p0.y);
    if area.abs() < 1e-6 {
        return;
    }
    let min_y = p0.y.min(p1.y).min(p2.y);
    let max_y = p0.y.max(p1.y).max(p2.y);
    let y_start = ((min_y - 0.5).ceil() as i32).max(clip.1);
    let y_end = ((max_y - 0.5).ceil() as i32).min(clip.3);
    if y_start >= y_end {
        return;
    }

    let flat_color = p0.c == p1.c && p0.c == p2.c;
    let flat_uv = p0.u == p1.u && p0.v == p1.v && p0.u == p2.u && p0.v == p2.v;
    // A whole-triangle constant: one colour times one texel.
    let flat = if flat_color && flat_uv {
        let t = sample(tex, p0.u, p0.v);
        let m = |c: f32, t: u8| div255((c as u32) * t as u32);
        Some([m(p0.c[0], t[0]), m(p0.c[1], t[1]), m(p0.c[2], t[2]), m(p0.c[3], t[3])])
    } else {
        None
    };
    if let Some(f) = flat
        && f[3] == 0
    {
        return;
    }

    // Plane gradients for u, v and the colour channels.
    let grad = |a0: f32, a1: f32, a2: f32| -> (f32, f32) {
        let dx = ((a1 - a0) * (p2.y - p0.y) - (a2 - a0) * (p1.y - p0.y)) / area;
        let dy = ((a2 - a0) * (p1.x - p0.x) - (a1 - a0) * (p2.x - p0.x)) / area;
        (dx, dy)
    };
    let gu = grad(p0.u, p1.u, p2.u);
    let gv = grad(p0.v, p1.v, p2.v);
    let gc: [(f32, f32); 4] = std::array::from_fn(|i| grad(p0.c[i], p1.c[i], p2.c[i]));

    let edges = [(p0, p1), (p1, p2), (p2, p0)];
    let w = fb.w as usize;
    for y in y_start..y_end {
        let yc = y as f32 + 0.5;
        let (mut xmin, mut xmax) = (f32::MAX, f32::MIN);
        for (a, b) in edges {
            if (a.y <= yc && yc < b.y) || (b.y <= yc && yc < a.y) {
                let x = a.x + (yc - a.y) / (b.y - a.y) * (b.x - a.x);
                xmin = xmin.min(x);
                xmax = xmax.max(x);
            }
        }
        if xmin > xmax {
            continue;
        }
        let x0 = ((xmin - 0.5).ceil() as i32).max(clip.0);
        let x1 = ((xmax - 0.5).ceil() as i32).min(clip.2);
        if x0 >= x1 {
            continue;
        }
        let row = &mut fb.px[y as usize * w + x0 as usize..y as usize * w + x1 as usize];
        if let Some(f) = flat {
            if f[3] == 255 {
                row.fill(pack(f[0] as u8, f[1] as u8, f[2] as u8));
            } else {
                for d in row.iter_mut() {
                    *d = blend(*d, f[0], f[1], f[2], f[3]);
                }
            }
            continue;
        }
        let xc = x0 as f32 + 0.5;
        let at = |base: f32, g: (f32, f32)| base + g.0 * (xc - p0.x) + g.1 * (yc - p0.y);
        let (mut u, mut v) = (at(p0.u, gu), at(p0.v, gv));
        let mut c: [f32; 4] = std::array::from_fn(|i| at(p0.c[i], gc[i]));
        for d in row.iter_mut() {
            let t = if flat_uv { sample(tex, p0.u, p0.v) } else { sample(tex, u, v) };
            let m = |c: f32, t: u8| div255((c.clamp(0.0, 255.0) as u32) * t as u32);
            let (sr, sg, sb, sa) = (m(c[0], t[0]), m(c[1], t[1]), m(c[2], t[2]), m(c[3], t[3]));
            if sa > 0 {
                *d = blend(*d, sr, sg, sb, sa);
            }
            u += gu.0;
            v += gv.0;
            for i in 0..4 {
                c[i] += gc[i].0;
            }
        }
    }
}

/// A small PNG writer (no compression), for `--screenshot` and for looking at
/// the screens when no display is around.
pub fn write_png(path: &std::path::Path, fb: &FrameBuf) -> std::io::Result<()> {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for (n, t) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *t = c;
        }
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
        c ^ 0xFFFF_FFFF
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let (w, h) = (fb.w as usize, fb.h as usize);
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let (r, g, b) = unpack(fb.px[y * w + x]);
            raw.extend_from_slice(&[r, g, b]);
        }
    }
    // zlib, stored blocks.
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}
