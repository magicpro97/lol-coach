//! Tiny CPU rasterizer for egui output: triangles with vertex colours + bilinear texture
//! sampling, premultiplied "over" blending into a BGRA (premultiplied) buffer, which is the
//! exact format UpdateLayeredWindow(ULW_ALPHA) wants. No GPU involved at all.
//! egui meshes carry their own anti-aliasing (feathered edges), so no MSAA is needed.

use egui::epaint::{textures::TexturesDelta, ClippedPrimitive, ImageData, Primitive, TextureId};
use std::collections::HashMap;

struct Tex {
    w: usize,
    h: usize,
    /// premultiplied RGBA
    px: Vec<[u8; 4]>,
}

#[derive(Default)]
pub struct Raster {
    tex: HashMap<TextureId, Tex>,
}

impl Raster {
    pub fn set_textures(&mut self, delta: &TexturesDelta) {
        for (id, d) in &delta.set {
            let (w, h, px): (usize, usize, Vec<[u8; 4]>) = match &d.image {
                ImageData::Color(img) => (img.size[0], img.size[1], img.pixels.iter().map(|c| c.to_array()).collect()),
                ImageData::Font(f) => (f.size[0], f.size[1], f.srgba_pixels(None).map(|c| c.to_array()).collect()),
            };
            match d.pos {
                None => {
                    self.tex.insert(*id, Tex { w, h, px });
                }
                Some([x0, y0]) => {
                    if let Some(t) = self.tex.get_mut(id) {
                        for y in 0..h {
                            for x in 0..w {
                                if x0 + x < t.w && y0 + y < t.h {
                                    t.px[(y0 + y) * t.w + x0 + x] = px[y * w + x];
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.tex.remove(id);
        }
    }

    /// Draw into `buf` (w*h u32 BGRA premultiplied, already cleared).
    pub fn draw(&self, prims: &[ClippedPrimitive], ppp: f32, buf: &mut [u32], w: usize, h: usize) {
        for cp in prims {
            let Primitive::Mesh(mesh) = &cp.primitive else { continue };
            let Some(tex) = self.tex.get(&mesh.texture_id) else { continue };
            let clip = cp.clip_rect;
            let cx0 = ((clip.min.x * ppp).floor().max(0.0) as usize).min(w);
            let cy0 = ((clip.min.y * ppp).floor().max(0.0) as usize).min(h);
            let cx1 = ((clip.max.x * ppp).ceil().max(0.0) as usize).min(w);
            let cy1 = ((clip.max.y * ppp).ceil().max(0.0) as usize).min(h);
            if cx0 >= cx1 || cy0 >= cy1 {
                continue;
            }
            for tri in mesh.indices.chunks_exact(3) {
                let v = [&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]];
                tri_fill(v, ppp, tex, buf, w, (cx0, cy0, cx1, cy1));
            }
        }
    }
}

#[inline]
fn tri_fill(v: [&egui::epaint::Vertex; 3], ppp: f32, tex: &Tex, buf: &mut [u32], w: usize, clip: (usize, usize, usize, usize)) {
    let p: [(f32, f32); 3] = [(v[0].pos.x * ppp, v[0].pos.y * ppp), (v[1].pos.x * ppp, v[1].pos.y * ppp), (v[2].pos.x * ppp, v[2].pos.y * ppp)];
    let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
    if area.abs() < 1e-6 {
        return;
    }
    let inv = 1.0 / area;
    let x0 = (p[0].0.min(p[1].0).min(p[2].0).floor().max(clip.0 as f32)) as usize;
    let x1 = (p[0].0.max(p[1].0).max(p[2].0).ceil().min(clip.2 as f32)).max(0.0) as usize;
    let y0 = (p[0].1.min(p[1].1).min(p[2].1).floor().max(clip.1 as f32)) as usize;
    let y1 = (p[0].1.max(p[1].1).max(p[2].1).ceil().min(clip.3 as f32)).max(0.0) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let col = [v[0].color.to_array(), v[1].color.to_array(), v[2].color.to_array()];
    let uv = [(v[0].uv.x, v[0].uv.y), (v[1].uv.x, v[1].uv.y), (v[2].uv.x, v[2].uv.y)];
    let flat_uv = uv[0] == uv[1] && uv[1] == uv[2];
    let flat_col = col[0] == col[1] && col[1] == col[2];
    let flat_tex = if flat_uv { Some(sample(tex, uv[0].0, uv[0].1)) } else { None };
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            // barycentric weights (top-left fill rule approximated by >= 0)
            let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[1].1 - py) * (p[2].0 - px)) * inv;
            let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[2].1 - py) * (p[0].0 - px)) * inv;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let c: [f32; 4] = if flat_col {
                [col[0][0] as f32, col[0][1] as f32, col[0][2] as f32, col[0][3] as f32]
            } else {
                let mut c = [0f32; 4];
                for i in 0..4 {
                    c[i] = col[0][i] as f32 * w0 + col[1][i] as f32 * w1 + col[2][i] as f32 * w2;
                }
                c
            };
            let t = match flat_tex {
                Some(t) => t,
                None => sample(tex, uv[0].0 * w0 + uv[1].0 * w1 + uv[2].0 * w2, uv[0].1 * w0 + uv[1].1 * w1 + uv[2].1 * w2),
            };
            // premultiplied src = vertex colour * texel
            let sr = c[0] * t[0] / 255.0;
            let sg = c[1] * t[1] / 255.0;
            let sb = c[2] * t[2] / 255.0;
            let sa = c[3] * t[3] / 255.0;
            if sa <= 0.0 && sr <= 0.0 && sg <= 0.0 && sb <= 0.0 {
                continue;
            }
            let d = &mut buf[y * w + x];
            let k = 1.0 - sa / 255.0;
            let db = (*d & 0xff) as f32;
            let dg = ((*d >> 8) & 0xff) as f32;
            let dr = ((*d >> 16) & 0xff) as f32;
            let da = ((*d >> 24) & 0xff) as f32;
            let ob = (sb + db * k).min(255.0) as u32;
            let og = (sg + dg * k).min(255.0) as u32;
            let or = (sr + dr * k).min(255.0) as u32;
            let oa = (sa + da * k).min(255.0) as u32;
            // keep it valid premultiplied (colour <= alpha) for UpdateLayeredWindow
            *d = (oa << 24) | (or.min(oa) << 16) | (og.min(oa) << 8) | ob.min(oa);
        }
    }
}

/// bilinear sample, returns premultiplied RGBA as f32 0..255
#[inline]
fn sample(t: &Tex, u: f32, v: f32) -> [f32; 4] {
    let fx = (u * t.w as f32 - 0.5).clamp(0.0, (t.w - 1) as f32);
    let fy = (v * t.h as f32 - 0.5).clamp(0.0, (t.h - 1) as f32);
    let (ix, iy) = (fx as usize, fy as usize);
    let (ax, ay) = (fx - ix as f32, fy - iy as f32);
    let ix1 = (ix + 1).min(t.w - 1);
    let iy1 = (iy + 1).min(t.h - 1);
    let p00 = t.px[iy * t.w + ix];
    let p10 = t.px[iy * t.w + ix1];
    let p01 = t.px[iy1 * t.w + ix];
    let p11 = t.px[iy1 * t.w + ix1];
    let mut o = [0f32; 4];
    for i in 0..4 {
        let top = p00[i] as f32 * (1.0 - ax) + p10[i] as f32 * ax;
        let bot = p01[i] as f32 * (1.0 - ax) + p11[i] as f32 * ax;
        o[i] = top * (1.0 - ay) + bot * ay;
    }
    o
}
