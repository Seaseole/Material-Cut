//! Generates the app icon assets — a Rust port of `installer/tools/make_icon.py`
//! (kept for machines that have Python). Run with:
//!
//!   cargo run --example make_icon
//!
//! Outputs (project root):
//!   assets/app.ico          multi-size Windows icon (16..256, PNG payloads)
//!   assets/icon_64.rgba     raw RGBA buffer used for the egui window icon
//!   assets/icon_preview.png 256px preview for humans
//!
//! The artwork is the HighBlossom brand mark from the splash screen: two
//! rounded outline diamonds (silver left, crimson right) on an ink tile.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};
use std::fs;
use std::path::PathBuf;

const MASTER: usize = 256;

// --- palette -----------------------------------------------------------------
const INK_TOP: [f32; 3] = [0x26 as f32, 0x27 as f32, 0x30 as f32];
const INK_BOTTOM: [f32; 3] = [0x10 as f32, 0x11 as f32, 0x16 as f32];
const SILVER: [f32; 3] = [0xAB as f32, 0xAD as f32, 0xB5 as f32];
const CRIMSON: [f32; 3] = [0xC2 as f32, 0x22 as f32, 0x3A as f32];

struct Canvas {
    size: usize,
    buf: Vec<[f32; 4]>, // straight-alpha RGBA, unpremultiplied
}

impl Canvas {
    fn new(size: usize) -> Self {
        Self {
            size,
            buf: vec![[0.0; 4]; size * size],
        }
    }

    fn blend(&mut self, idx: usize, rgb: [f32; 3], a: f32) {
        if a <= 0.0 {
            return;
        }
        let d = &mut self.buf[idx];
        let da = d[3];
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            d[c] = (rgb[c] * a + d[c] * da * (1.0 - a)) / out_a;
        }
        d[3] = out_a;
    }

    #[allow(clippy::too_many_arguments)]
    fn vertical_gradient(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        top: [f32; 3],
        bottom: [f32; 3],
    ) {
        let cx = (x0 + x1) / 2.0;
        let cy = (y0 + y1) / 2.0;
        let hw = (x1 - x0) / 2.0;
        let hh = (y1 - y0) / 2.0;
        let r = radius.min(hw).min(hh);
        for y in (y0 as i32 - 2)..=(y1 as i32 + 2) {
            if !(0..self.size as i32).contains(&y) {
                continue;
            }
            let py = y as f32 + 0.5;
            let t = (py - y0) / (y1 - y0).max(1e-6);
            let rgb = [
                top[0] + (bottom[0] - top[0]) * t,
                top[1] + (bottom[1] - top[1]) * t,
                top[2] + (bottom[2] - top[2]) * t,
            ];
            for x in (x0 as i32 - 2)..=(x1 as i32 + 2) {
                if !(0..self.size as i32).contains(&x) {
                    continue;
                }
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - hw + r;
                let qy = (py - cy).abs() - hh + r;
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                let cov = 0.5 - d;
                if cov <= 0.0 {
                    continue;
                }
                self.blend(y as usize * self.size + x as usize, rgb, cov.min(1.0));
            }
        }
    }

    fn stroke_polyline(&mut self, pts: &[(f32, f32)], width: f32, rgb: [f32; 3], alpha: f32) {
        let n = pts.len();
        let half_w = width / 2.0;
        let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &(x, y) in pts {
            minx = minx.min(x);
            maxx = maxx.max(x);
            miny = miny.min(y);
            maxy = maxy.max(y);
        }
        let lo_x = (minx - width - 2.0).max(0.0) as usize;
        let hi_x = ((maxx + width + 3.0) as usize).min(self.size);
        let lo_y = (miny - width - 2.0).max(0.0) as usize;
        let hi_y = ((maxy + width + 3.0) as usize).min(self.size);

        for i in 0..n {
            let (x1, y1) = pts[i];
            let (x2, y2) = pts[(i + 1) % n];
            let (sx, sy) = (x2 - x1, y2 - y1);
            let seg_len_sq = sx * sx + sy * sy;
            let bx0 = ((x1.min(x2) - width - 2.0).max(0.0) as usize).max(lo_x);
            let bx1 = (((x1.max(x2) + width + 3.0) as usize).min(self.size)).min(hi_x);
            let by0 = ((y1.min(y2) - width - 2.0).max(0.0) as usize).max(lo_y);
            let by1 = (((y1.max(y2) + width + 3.0) as usize).min(self.size)).min(hi_y);
            for y in by0..by1 {
                let py = y as f32 + 0.5;
                for x in bx0..bx1 {
                    let px = x as f32 + 0.5;
                    let t = if seg_len_sq > 0.0 {
                        (((px - x1) * sx + (py - y1) * sy) / seg_len_sq).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let dx = px - (x1 + t * sx);
                    let dy = py - (y1 + t * sy);
                    let d = dx.hypot(dy);
                    let cov = half_w + 0.5 - d;
                    if cov <= 0.0 {
                        continue;
                    }
                    self.blend(y * self.size + x, rgb, cov.min(1.0) * alpha);
                }
            }
        }
    }

    fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.size * self.size * 4);
        for p in &self.buf {
            out.extend(p[..3].iter().map(|c| c.round().clamp(0.0, 255.0) as u8));
            out.push((p[3] * 255.0).round().clamp(0.0, 255.0) as u8);
        }
        out
    }
}

/// Closed polyline of a rounded diamond: four 90-degree corner arcs joined by
/// straight 45-degree edges. Mirrors `diamond_path` in src/splash.rs —
/// screen coords, y grows downward.
fn diamond_path(center: (f32, f32), half: f32, corner: f32) -> Vec<(f32, f32)> {
    const DIRS: [(f32, f32); 4] = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)];
    let inset = corner * SQRT_2;
    let mut pts = Vec::with_capacity(36);
    for &(ux, uy) in &DIRS {
        let vertex = (center.0 + ux * half, center.1 + uy * half);
        let c = (vertex.0 - ux * inset, vertex.1 - uy * inset);
        let base = uy.atan2(ux);
        for s in 0..=8 {
            let a = base - FRAC_PI_4 + (s as f32 / 8.0) * FRAC_PI_2;
            pts.push((c.0 + a.cos() * corner, c.1 + a.sin() * corner));
        }
    }
    pts
}

fn render_master() -> Canvas {
    let mut c = Canvas::new(MASTER);
    // Ink tile
    c.vertical_gradient(
        8.0,
        8.0,
        (MASTER - 8) as f32,
        (MASTER - 8) as f32,
        56.0,
        INK_TOP,
        INK_BOTTOM,
    );

    // Brand mark geometry (proportions of the splash logo, fitted to 256px):
    // two overlapping rounded outline diamonds — silver left, crimson right.
    let cx = MASTER as f32 / 2.0;
    let cy = MASTER as f32 / 2.0 + 2.0;
    let half = 63.0;
    let corner = 10.5;
    let off = 16.5;
    let stroke_w = 7.0;

    let silver = diamond_path((cx - off, cy), half, corner);
    let crimson = diamond_path((cx + off, cy), half, corner);

    // Faint wider underlay = the glow the splash draws behind each stroke.
    c.stroke_polyline(&silver, stroke_w + 6.0, SILVER, 0.18);
    c.stroke_polyline(&crimson, stroke_w + 6.0, CRIMSON, 0.22);
    // Silver diamond (behind, left), then crimson (in front, right).
    c.stroke_polyline(&silver, stroke_w, SILVER, 1.0);
    c.stroke_polyline(&crimson, stroke_w, CRIMSON, 1.0);
    c
}

fn downsample(rgba: &[u8], src: usize, dst: usize) -> Vec<u8> {
    if dst == src {
        return rgba.to_vec();
    }
    let factor = src / dst;
    let mut out = vec![0u8; dst * dst * 4];
    for y in 0..dst {
        for x in 0..dst {
            let mut acc = [0u32; 4];
            for sy in 0..factor {
                for sx in 0..factor {
                    let i = ((y * factor + sy) * src + (x * factor + sx)) * 4;
                    for c in 0..4 {
                        acc[c] += rgba[i + c] as u32;
                    }
                }
            }
            let n = (factor * factor) as u32;
            let o = (y * dst + x) * 4;
            for c in 0..4 {
                out[o + c] = (acc[c] / n) as u8;
            }
        }
    }
    out
}

// --- minimal PNG encoder (zlib stored blocks, no dependencies) ----------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(tag);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn zlib_store(raw: &[u8]) -> Vec<u8> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

fn png_encode(size: usize, rgba: &[u8]) -> Vec<u8> {
    let stride = size * 4;
    let mut raw = Vec::with_capacity(size * (stride + 1));
    for y in 0..size {
        raw.push(0); // filter: none
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    png_chunk(&mut out, b"IHDR", &ihdr);
    let idat = zlib_store(&raw);
    png_chunk(&mut out, b"IDAT", &idat);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn ico_encode(images: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let count = images.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    let mut payload = Vec::new();
    for &(size, ref png) in images {
        let dim = if size >= 256 { 0u8 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
        payload.extend_from_slice(png);
    }
    out.extend_from_slice(&payload);
    out
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let assets = root.join("assets");
    fs::create_dir_all(&assets).unwrap();

    let master = render_master().to_rgba();
    let sizes = [16usize, 20, 24, 32, 40, 48, 64, 128, 256];
    let images: Vec<(usize, Vec<u8>)> = sizes
        .iter()
        .map(|&s| (s, png_encode(s, &downsample(&master, MASTER, s))))
        .collect();

    let ico = ico_encode(&images);
    fs::write(assets.join("app.ico"), &ico).unwrap();
    println!("wrote assets/app.ico ({} bytes)", ico.len());

    let icon64 = downsample(&master, MASTER, 64);
    fs::write(assets.join("icon_64.rgba"), &icon64).unwrap();
    println!("wrote assets/icon_64.rgba (64x64 RGBA)");

    let preview = png_encode(MASTER, &master);
    fs::write(assets.join("icon_preview.png"), &preview).unwrap();
    println!("wrote assets/icon_preview.png");
}
