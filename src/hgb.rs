//! The `.hgb` project container (HighBlossom Glass Build).
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! 8 bytes   magic  89 'H' 'G' 'B' 0D 0A 1A 0A   (PNG-style: catches text-mode mangling)
//! u16       format version
//! u16       flags (reserved, 0)
//! repeat:   [tag: 4 bytes][len: u32][payload: len bytes][crc32 of payload: u32]
//! ```
//!
//! Sections written today:
//! * `META` - small RON record (`PreviewMeta`) so a file browser or the recent-projects
//!   gallery can show a summary without decompressing the project
//! * `THMB` - PNG thumbnail of the first sheet layout
//! * `PROJ` - zlib-compressed RON of the `Project`
//!
//! Readers skip unknown tags, so later versions can add sections (audit log, embedded
//! logo, ...) without breaking older builds. A file with a newer *format version* is
//! rejected with a clear message instead of being half-read.

use crate::model::{CalculationResult, Project, UnitSystem};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const EXTENSION: &str = "hgb";
pub const MAGIC: [u8; 8] = [0x89, b'H', b'G', b'B', 0x0D, 0x0A, 0x1A, 0x0A];
pub const FORMAT_VERSION: u16 = 1;

pub const THUMB_W: u32 = 320;
pub const THUMB_H: u32 = 240;

const TAG_META: [u8; 4] = *b"META";
const TAG_THMB: [u8; 4] = *b"THMB";
const TAG_PROJ: [u8; 4] = *b"PROJ";

/// Guard against corrupt length fields (project files are KB to a few MB).
const MAX_SECTION: usize = 256 * 1024 * 1024;

/// Summary stored next to the project so it can be previewed cheaply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewMeta {
    pub app_version: String,
    pub saved_at: DateTime<Utc>,
    pub unit_system: UnitSystem,
    pub stock_lines: u32,
    pub part_types: u32,
    /// Sheets in the last calculated layout (0 when nothing was calculated)
    pub sheets: u32,
    pub waste_percent: Option<f64>,
}

/// What a gallery card needs: the summary plus the PNG thumbnail bytes.
#[derive(Debug, Clone)]
pub struct Preview {
    pub meta: PreviewMeta,
    pub thumbnail_png: Option<Vec<u8>>,
}

/// A fully decoded project file.
#[derive(Debug)]
pub struct Decoded {
    pub project: Project,
    pub migrated: bool,
}

// ---------------------------------------------------------------- container

fn put_section(out: &mut Vec<u8>, tag: [u8; 4], payload: &[u8]) {
    out.extend_from_slice(&tag);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(&crc32fast::hash(payload).to_le_bytes());
}

/// True when the bytes start with the `.hgb` magic number.
pub fn is_hgb(bytes: &[u8]) -> bool {
    bytes.len() >= MAGIC.len() && bytes[..MAGIC.len()] == MAGIC
}

/// Serialize a project (and an optional calculated layout, used only for the
/// thumbnail and summary) into `.hgb` bytes.
pub fn encode(project: &Project, result: Option<&CalculationResult>) -> Result<Vec<u8>, String> {
    let ron_text = ron::ser::to_string_pretty(project, ron::ser::PrettyConfig::default())
        .map_err(|e| format!("Serialization error: {}", e))?;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(ron_text.as_bytes())
        .map_err(|e| format!("Compression error: {}", e))?;
    let proj = z
        .finish()
        .map_err(|e| format!("Compression error: {}", e))?;

    let meta = PreviewMeta {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        saved_at: Utc::now(),
        unit_system: project.unit_system,
        stock_lines: project.stock.len() as u32,
        part_types: project.parts.len() as u32,
        sheets: result.map_or(0, |r| r.sheets.len() as u32),
        waste_percent: result.map(|r| r.summary.total_waste_percent),
    };
    let meta_text =
        ron::ser::to_string(&meta).map_err(|e| format!("Serialization error: {}", e))?;

    let (w, h, rgba) = render_thumbnail(project, result);
    let png = encode_png(w, h, &rgba)?;

    let mut out = Vec::with_capacity(proj.len() + png.len() + 256);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    put_section(&mut out, TAG_META, meta_text.as_bytes());
    put_section(&mut out, TAG_THMB, &png);
    put_section(&mut out, TAG_PROJ, &proj);
    Ok(out)
}

/// One section: its four-byte tag and the payload it carries.
type Section<'a> = ([u8; 4], &'a [u8]);

/// Walk the sections of an `.hgb` file, verifying each CRC. Unknown tags are
/// returned too so the caller can ignore them.
fn sections(bytes: &[u8]) -> Result<Vec<Section<'_>>, String> {
    if !is_hgb(bytes) {
        return Err("Not a HighBlossom .hgb project file".to_string());
    }
    if bytes.len() < 12 {
        return Err("File is truncated".to_string());
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version > FORMAT_VERSION {
        return Err(format!(
            "This project was saved by a newer version of Material Cut (file format {}, this build reads up to {}). Please update the application.",
            version, FORMAT_VERSION
        ));
    }
    let mut pos = 12usize;
    let mut found = Vec::new();
    while pos < bytes.len() {
        if bytes.len() - pos < 8 {
            return Err("File is truncated".to_string());
        }
        let tag = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if len > MAX_SECTION || bytes.len() - pos < len + 4 {
            return Err("File is truncated or corrupt".to_string());
        }
        let payload = &bytes[pos..pos + len];
        pos += len;
        let crc = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        pos += 4;
        if crc != crc32fast::hash(payload) {
            return Err(format!(
                "File is corrupt (checksum mismatch in section {})",
                String::from_utf8_lossy(&tag)
            ));
        }
        found.push((tag, payload));
    }
    Ok(found)
}

/// Decode a project from `.hgb` bytes and run the schema migration.
pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let secs = sections(bytes)?;
    let proj = secs
        .iter()
        .find(|(t, _)| *t == TAG_PROJ)
        .map(|(_, p)| *p)
        .ok_or_else(|| "File has no project data".to_string())?;
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(proj)
        .take(MAX_SECTION as u64)
        .read_to_string(&mut text)
        .map_err(|e| format!("Decompression error: {}", e))?;
    let mut project: Project =
        ron::de::from_str(&text).map_err(|e| format!("Deserialization error: {}", e))?;
    let migrated = project.migrate();
    // The CRC proves the bytes arrived intact; it says nothing about what they claim.
    // Everything downstream assumes quantities and counts are sane, so refuse here.
    project
        .validate()
        .map_err(|e| format!("This project file is not valid: {}", e))?;
    Ok(Decoded { project, migrated })
}

/// Read only the summary and thumbnail. Cheap enough for a recent-files gallery.
pub fn decode_preview(bytes: &[u8]) -> Result<Preview, String> {
    let secs = sections(bytes)?;
    let meta_bytes = secs
        .iter()
        .find(|(t, _)| *t == TAG_META)
        .map(|(_, p)| *p)
        .ok_or_else(|| "File has no preview data".to_string())?;
    let meta: PreviewMeta = ron::de::from_str(&String::from_utf8_lossy(meta_bytes))
        .map_err(|e| format!("Preview error: {}", e))?;
    let thumbnail_png = secs
        .iter()
        .find(|(t, _)| *t == TAG_THMB)
        .map(|(_, p)| p.to_vec());
    Ok(Preview {
        meta,
        thumbnail_png,
    })
}

// ---------------------------------------------------------------- PNG

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc
            .write_header()
            .map_err(|e| format!("PNG error: {}", e))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("PNG error: {}", e))?;
    }
    Ok(out)
}

/// Decode an RGBA8 PNG (the format this module writes) to `(width, height, pixels)`.
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut reader = png::Decoder::new(bytes)
        .read_info()
        .map_err(|e| format!("PNG error: {}", e))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG error: {}", e))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("Unsupported thumbnail format".to_string());
    }
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}

// ---------------------------------------------------------------- thumbnail

/// Thumbnail backdrop: the dark theme's card surface, so a recent-project card
/// looks like the canvas it previews.
///
/// This used to be a hand-written copy of that token and had drifted one step
/// off in the green channel. `matches_the_theme_it_previews` below pins it.
const BG: [u8; 3] = [0x23, 0x24, 0x2B];
const GLASS: [u8; 3] = [0xCF, 0xE3, 0xEE];
const EDGE: [u8; 3] = [0x7C, 0x8A, 0xA0];
const OUTLINE: [u8; 3] = [0x3A, 0x3E, 0x4A];
const CRIMSON: [u8; 3] = [0xC2, 0x22, 0x3A];

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32, bg: [u8; 3]) -> Self {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            px.extend_from_slice(&[bg[0], bg[1], bg[2], 255]);
        }
        Self {
            w: w as usize,
            h: h as usize,
            px,
        }
    }

    fn put(&mut self, x: usize, y: usize, c: [u8; 3]) {
        if x < self.w && y < self.h {
            let i = (y * self.w + x) * 4;
            self.px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }

    fn fill_rect(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3]) {
        let xa = x0.max(0.0).round() as usize;
        let ya = y0.max(0.0).round() as usize;
        let xb = x1.min(self.w as f64).round() as usize;
        let yb = y1.min(self.h as f64).round() as usize;
        for y in ya..yb {
            for x in xa..xb {
                self.put(x, y, c);
            }
        }
    }

    fn stroke_rect(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3]) {
        let (xa, ya) = (x0.round() as usize, y0.round() as usize);
        let (xb, yb) = (
            (x1.round() as usize).max(xa + 1),
            (y1.round() as usize).max(ya + 1),
        );
        for x in xa..xb {
            self.put(x, ya, c);
            self.put(x, yb - 1, c);
        }
        for y in ya..yb {
            self.put(xa, y, c);
            self.put(xb - 1, y, c);
        }
    }
}

/// Draw the first calculated sheet (or, before any calculation, the first valid
/// stock sheet) into an RGBA buffer. Pure software rendering: no GPU or egui needed,
/// so it works on a worker thread and in unit tests.
pub fn render_thumbnail(
    project: &Project,
    result: Option<&CalculationResult>,
) -> (u32, u32, Vec<u8>) {
    let mut cv = Canvas::new(THUMB_W, THUMB_H, BG);
    // Brand strip along the top edge.
    cv.fill_rect(0.0, 0.0, THUMB_W as f64, 4.0, CRIMSON);

    let sheet = result.and_then(|r| r.sheets.first());
    let (sw, sh) = match sheet {
        Some(s) => (s.sheet_width, s.sheet_height),
        None => project
            .stock
            .iter()
            .find(|s| s.is_valid())
            .map(|s| (s.width, s.height))
            // Nothing to draw yet: a neutral landscape pane
            .unwrap_or((4.0, 3.0)),
    };

    let margin = 18.0;
    let avail_w = THUMB_W as f64 - 2.0 * margin;
    let avail_h = THUMB_H as f64 - 2.0 * margin - 4.0;
    let scale = (avail_w / sw).min(avail_h / sh);
    let (dw, dh) = (sw * scale, sh * scale);
    let ox = (THUMB_W as f64 - dw) / 2.0;
    let oy = 4.0 + (THUMB_H as f64 - 4.0 - dh) / 2.0;

    cv.fill_rect(ox, oy, ox + dw, oy + dh, GLASS);
    if let Some(s) = sheet {
        for c in &s.placed_cuts {
            let (x0, y0) = (ox + c.x * scale, oy + c.y * scale);
            let (x1, y1) = (x0 + c.width * scale, y0 + c.height * scale);
            cv.fill_rect(
                x0,
                y0,
                x1,
                y1,
                crate::theme::canvas::part_rgb(c.color_index),
            );
            cv.stroke_rect(x0, y0, x1, y1, OUTLINE);
        }
    } else {
        // Soft diagonal glints so an empty pane still reads as glass.
        for k in 0..3 {
            let off = dw * (0.2 + 0.18 * k as f64);
            let mut t = 0.0;
            while t < dh.min(off) {
                cv.put(
                    (ox + off - t) as usize,
                    (oy + t) as usize,
                    [0xEE, 0xF6, 0xFA],
                );
                t += 1.0;
            }
        }
    }
    cv.stroke_rect(ox, oy, ox + dw, oy + dh, EDGE);
    (THUMB_W, THUMB_H, cv.px)
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Part, StockSheet};
    use crate::packer::calculate;

    fn sample() -> (Project, CalculationResult) {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 3000.0, 2000.0, 4)];
        p.parts = vec![
            Part::new("A".into(), 1000.0, 800.0, 3),
            Part::new("B".into(), 600.0, 600.0, 2),
        ];
        let r = calculate(&p);
        (p, r)
    }

    #[test]
    fn roundtrip_preserves_project_and_summary() {
        let (p, r) = sample();
        let bytes = encode(&p, Some(&r)).unwrap();
        assert!(is_hgb(&bytes));
        let d = decode(&bytes).unwrap();
        assert!(!d.migrated);
        assert_eq!(d.project.stock[0].sheet_no, "S-001");
        assert_eq!(d.project.parts.len(), 2);
        let prev = decode_preview(&bytes).unwrap();
        assert_eq!(prev.meta.stock_lines, 1);
        assert_eq!(prev.meta.part_types, 2);
        assert_eq!(prev.meta.sheets as usize, r.sheets.len());
    }

    #[test]
    fn thumbnail_is_a_valid_png_with_content() {
        let (p, r) = sample();
        let bytes = encode(&p, Some(&r)).unwrap();
        let png = decode_preview(&bytes).unwrap().thumbnail_png.unwrap();
        let (w, h, px) = decode_png(&png).unwrap();
        assert_eq!((w, h), (THUMB_W, THUMB_H));
        assert_eq!(px.len(), (w * h * 4) as usize);
        let first = &px[0..4];
        assert!(
            px.chunks(4).any(|c| c != first),
            "thumbnail must not be a flat colour"
        );
        // A cut colour from the palette must appear
        assert!(px
            .chunks(4)
            .any(|c| c[..3] == crate::theme::canvas::part_rgb(0)));
    }

    /// The thumbnail backdrop is a hand-written copy of the dark theme's card
    /// surface, because this module renders pixels and must not pull `egui`
    /// into the file-format path. A copy is only safe if something checks it:
    /// it had already drifted one step off in the green channel, unnoticed.
    #[test]
    fn matches_the_theme_it_previews() {
        let surface = crate::theme::Palette::dark().surface_raised;
        assert_eq!(
            BG,
            [surface.r(), surface.g(), surface.b()],
            "the thumbnail background must equal the dark card token"
        );
    }

    #[test]
    fn empty_project_still_gets_a_thumbnail() {
        let bytes = encode(&Project::new(), None).unwrap();
        let prev = decode_preview(&bytes).unwrap();
        assert_eq!(prev.meta.sheets, 0);
        assert!(prev.meta.waste_percent.is_none());
        assert!(decode_png(&prev.thumbnail_png.unwrap()).is_ok());
    }

    #[test]
    fn corruption_is_detected() {
        let (p, r) = sample();
        let mut bytes = encode(&p, Some(&r)).unwrap();
        let last = bytes.len() - 10;
        bytes[last] ^= 0xFF;
        let err = decode(&bytes).unwrap_err();
        assert!(err.contains("corrupt"), "{}", err);
        assert!(decode(&bytes[..bytes.len() - 3]).is_err());
        assert!(decode(b"hello").is_err());
    }

    /// The CRC proves the bytes are intact, not that they are reasonable. A crafted
    /// file must be refused before the packer tries to materialise it.
    #[test]
    fn a_hostile_quantity_is_refused_at_the_boundary() {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 3000.0, 2000.0, 4)];
        p.parts = vec![Part::new("A".into(), 100.0, 100.0, u32::MAX)];

        // Encoding does not validate: it is the writer, and it must stay able to
        // round-trip whatever the model holds.
        let bytes = encode(&p, None).expect("encode");
        let err = decode(&bytes).unwrap_err();
        assert!(err.contains("not valid"), "{err}");
        assert!(err.contains("quantity"), "{err}");
        assert!(
            err.contains(&crate::model::MAX_PART_QUANTITY.to_string()),
            "{err}"
        );
    }

    /// Wrap arbitrary project RON in a container with *correct* checksums, the way a
    /// hand-editor or a malicious generator would.
    fn container_with_ron(ron_text: &str) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(ron_text.as_bytes()).expect("compress");
        let payload = z.finish().expect("compress");

        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        put_section(&mut out, TAG_PROJ, &payload);
        out
    }

    /// The point of validation: the CRC only proves the bytes arrived intact. A file
    /// with a perfect checksum and an impossible quantity must still be refused.
    #[test]
    fn a_hand_edited_payload_with_valid_checksums_is_still_refused() {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 3000.0, 2000.0, 4)];
        let honest = ron::ser::to_string_pretty(&p, Default::default()).expect("serialize");

        let hostile = honest.replace("qty_available: 4", "qty_available: 4_000_000");
        assert_ne!(hostile, honest, "the edit must actually change the payload");

        let bytes = container_with_ron(&hostile);
        let err = decode(&bytes).unwrap_err();
        assert!(err.contains("not valid"), "{err}");
        assert!(err.contains("Stock line 1"), "{err}");
    }

    fn xorshift(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    /// Not coverage-guided fuzzing, but it runs on every `cargo xtask ci` and catches
    /// the class of bug that matters here: a panic or an unbounded allocation on input
    /// that was never written by this app.
    #[test]
    fn corrupted_truncated_and_random_bytes_never_panic() {
        let (p, r) = sample();
        let base = encode(&p, Some(&r)).expect("encode");
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;

        for _ in 0..300 {
            let mut bytes = base.clone();
            for _ in 0..=(xorshift(&mut seed) % 4) {
                let i = (xorshift(&mut seed) as usize) % bytes.len();
                bytes[i] ^= (xorshift(&mut seed) as u8) | 1;
            }
            let _ = decode(&bytes);
            let _ = decode_preview(&bytes);
        }

        for cut in (0..base.len()).step_by(61) {
            let _ = decode(&base[..cut]);
        }

        for _ in 0..200 {
            let len = (xorshift(&mut seed) % 512) as usize;
            let garbage: Vec<u8> = (0..len).map(|_| xorshift(&mut seed) as u8).collect();
            let _ = decode(&garbage);
        }
    }

    #[test]
    fn newer_format_is_rejected_and_unknown_sections_skipped() {
        let (p, r) = sample();
        let bytes = encode(&p, Some(&r)).unwrap();

        let mut newer = bytes.clone();
        newer[8..10].copy_from_slice(&(FORMAT_VERSION + 1).to_le_bytes());
        assert!(decode(&newer).unwrap_err().contains("newer version"));

        let mut extra = bytes.clone();
        put_section(&mut extra, *b"XTRA", b"future data");
        assert!(decode(&extra).is_ok());
    }
}
