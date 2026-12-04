//! HighBlossom PTY (Ltd) — animated brand splash for Material Cut.
//!
//! Opens with the brand mark drawing itself on: the silver diamond, then the
//! crimson diamond, then the HighBlossom PTY (Ltd) wordmark wiping in across the
//! center band — exactly the geometry of the supplied logo asset, rendered as
//! live vector strokes so it can animate. Real startup tasks run underneath
//! (color system, cutting-engine warm-up), then the splash cross-fades into the
//! fresh, empty workspace. Click anywhere or press any key to skip.

use crate::model::{Part, Project, StockSheet};
use crate::packer::calculate;
use crate::ui::MaterialCutApp;
use eframe::egui;

// ---------------------------------------------------------------- palette
// Derived from the brand asset: crimson + silver diamonds, ink wordmark,
// porcelain glass field, steel-blue technical grid, molten amber sparks.

const PORCELAIN_TOP: egui::Color32 = egui::Color32::from_rgb(0xFC, 0xFC, 0xFE);
const PORCELAIN_MID: egui::Color32 = egui::Color32::from_rgb(0xF3, 0xF4, 0xF8);
const PORCELAIN_BOT: egui::Color32 = egui::Color32::from_rgb(0xE8, 0xEA, 0xF1);

const CRIMSON: egui::Color32 = egui::Color32::from_rgb(0xC2, 0x22, 0x3A);
const CRIMSON_BRIGHT: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x32, 0x4B);
const CRIMSON_DEEP: egui::Color32 = egui::Color32::from_rgb(0x8F, 0x10, 0x24);

const SILVER: egui::Color32 = egui::Color32::from_rgb(0xAB, 0xAD, 0xB5);
const SILVER_LIGHT: egui::Color32 = egui::Color32::from_rgb(0xD8, 0xDA, 0xE1);

const INK: egui::Color32 = egui::Color32::from_rgb(0x17, 0x18, 0x1C);
const SLATE: egui::Color32 = egui::Color32::from_rgb(0x5A, 0x5F, 0x6B);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x8A, 0x8F, 0x9C);
const STEEL: egui::Color32 = egui::Color32::from_rgb(0x7C, 0x8A, 0xA0);

const GREEN: egui::Color32 = egui::Color32::from_rgb(0x1F, 0xA4, 0x63);

// ---------------------------------------------------------------- timeline

const RUN_TIME: f64 = 2.4;
const HOLD_TIME: f64 = 0.45;
const FADE_TIME: f64 = 0.55;
const TASK_AT: [f64; 4] = [0.55, 1.15, 1.85, 2.4];
const TASK_LABELS: [&str; 4] = [
    "Preparing workspace",
    "Loading color system",
    "Warming cutting engine",
    "Ready",
];

const WORDMARK: &str = "HighBlossom PTY (Ltd)";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Running,
    Fading,
}

struct Task {
    label: &'static str,
    done: bool,
}

// ---------------------------------------------------------------- helpers

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn ease_out_cubic(x: f32) -> f32 {
    let x = clamp01(x);
    1.0 - (1.0 - x).powi(3)
}

fn smoothstep(x: f32) -> f32 {
    let x = clamp01(x);
    x * x * (3.0 - 2.0 * x)
}

/// Global fade multiplier applied to every splash color.
fn ca(c: egui::Color32, a: f32) -> egui::Color32 {
    c.gamma_multiply(clamp01(a))
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = clamp01(t);
    let (x, y) = (a.to_array(), b.to_array());
    egui::Color32::from_rgba_premultiplied(
        (x[0] as f32 + (y[0] as f32 - x[0] as f32) * t) as u8,
        (x[1] as f32 + (y[1] as f32 - x[1] as f32) * t) as u8,
        (x[2] as f32 + (y[2] as f32 - x[2] as f32) * t) as u8,
        (x[3] as f32 + (y[3] as f32 - x[3] as f32) * t) as u8,
    )
}

/// Deterministic pseudo-random in [0, 1) — no rand dependency.
fn hash(i: usize, salt: f64) -> f64 {
    let x = ((i as f64 + 1.0) * 12.9898 + salt * 78.233).sin() * 43758.5453;
    x - x.floor()
}

/// Rounded rectangle with a true per-vertex gradient (triangle-fan mesh).
fn gradient_rounded_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    c0: egui::Color32,
    c1: egui::Color32,
    horizontal: bool,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let (l, t, rr, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let corners = [
        (egui::pos2(rr - r, t + r), -90.0f32),
        (egui::pos2(rr - r, b - r), 0.0),
        (egui::pos2(l + r, b - r), 90.0),
        (egui::pos2(l + r, t + r), 180.0),
    ];
    let mut pts = Vec::with_capacity(36);
    for (c, a0) in corners {
        for s in 0..=8 {
            let a = (a0 + s as f32 * 11.25).to_radians();
            pts.push(egui::pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    let frac = |p: egui::Pos2| -> f32 {
        if horizontal {
            (p.x - l) / rect.width()
        } else {
            (p.y - t) / rect.height()
        }
    };
    let mut vertices = Vec::with_capacity(pts.len() + 1);
    vertices.push(egui::epaint::Vertex {
        pos: rect.center(),
        uv: egui::epaint::WHITE_UV,
        color: lerp_color(c0, c1, 0.5),
    });
    for p in &pts {
        vertices.push(egui::epaint::Vertex {
            pos: *p,
            uv: egui::epaint::WHITE_UV,
            color: lerp_color(c0, c1, frac(*p)),
        });
    }
    let n = pts.len() as u32;
    let mut indices = Vec::with_capacity(pts.len() * 3);
    for i in 1..=n {
        indices.extend_from_slice(&[0, i, if i == n { 1 } else { i + 1 }]);
    }
    painter.add(egui::Shape::Mesh(egui::epaint::Mesh {
        indices,
        vertices,
        ..Default::default()
    }));
}

/// Letter-spaced text. Paints when `paint` is set; always returns (width, height)
/// so callers can measure first and center precisely.
// Eight geometric arguments, each used exactly once and named at the call site;
// a parameter struct would add a layer without making the drawing clearer.
#[allow(clippy::too_many_arguments)]
fn tracked(
    painter: &egui::Painter,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    tracking: f32,
    color_fn: impl Fn(usize) -> egui::Color32,
    paint: bool,
) -> (f32, f32) {
    let mut cx = x;
    let mut h: f32 = 0.0;
    for (i, ch) in text.chars().enumerate() {
        if ch == ' ' {
            cx += size * 0.34 + tracking;
            continue;
        }
        let g = painter.layout_no_wrap(
            ch.to_string(),
            egui::FontId::proportional(size),
            color_fn(i),
        );
        let w = g.size().x;
        h = h.max(g.size().y);
        if paint {
            painter.galley(egui::pos2(cx, y), g, color_fn(i));
        }
        cx += w + tracking;
    }
    ((cx - x - tracking).max(0.0), h)
}

// ---------------------------------------------------------------- brand mark
// The supplied asset: two rounded diamonds (silver left, crimson right)
// overlapping, with the wordmark on a white band across their center.

/// Closed polyline of a rounded diamond: four 90° corner arcs joined by the
/// straight 45° edges, sampled so the stroke can be revealed progressively.
fn diamond_path(center: egui::Pos2, half: f32, corner: f32) -> Vec<egui::Pos2> {
    let dirs = [
        egui::vec2(0.0, -1.0),
        egui::vec2(1.0, 0.0),
        egui::vec2(0.0, 1.0),
        egui::vec2(-1.0, 0.0),
    ];
    let inset = corner * std::f32::consts::SQRT_2;
    let mut pts = Vec::with_capacity(36);
    for u in dirs {
        let vertex = center + u * half;
        let c = vertex - u * inset;
        let base = u.y.atan2(u.x);
        for s in 0..=8 {
            let a =
                base - std::f32::consts::FRAC_PI_4 + (s as f32 / 8.0) * std::f32::consts::FRAC_PI_2;
            pts.push(c + egui::vec2(a.cos(), a.sin()) * corner);
        }
    }
    pts
}

/// Cumulative length at each vertex of a closed polyline, plus its total.
fn path_cumulative(pts: &[egui::Pos2]) -> (Vec<f32>, f32) {
    let mut cum = Vec::with_capacity(pts.len());
    let mut acc = 0.0;
    for i in 0..pts.len() {
        cum.push(acc);
        acc += (pts[(i + 1) % pts.len()] - pts[i]).length();
    }
    (cum, acc)
}

/// Draw the first `upto` units of a closed polyline.
fn stroke_partial(
    painter: &egui::Painter,
    pts: &[egui::Pos2],
    total: f32,
    upto: f32,
    stroke: egui::Stroke,
) {
    if upto <= 0.0 {
        return;
    }
    let mut remaining = upto.min(total);
    for i in 0..pts.len() {
        if remaining <= 0.0 {
            break;
        }
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let len = (b - a).length();
        let f = (remaining / len).min(1.0);
        painter.line_segment([a, a.lerp(b, f)], stroke);
        remaining -= len;
    }
}

/// Point at arc-length `d` along a closed polyline (wraps).
fn path_point(pts: &[egui::Pos2], cum: &[f32], total: f32, d: f32) -> egui::Pos2 {
    if total <= 0.0 {
        return pts[0];
    }
    let d = d.rem_euclid(total);
    for i in 0..pts.len() {
        let len = (pts[(i + 1) % pts.len()] - pts[i]).length();
        if d <= cum[i] + len {
            let f = if len > 0.0 { (d - cum[i]) / len } else { 0.0 };
            return pts[i].lerp(pts[(i + 1) % pts.len()], f);
        }
    }
    pts[0]
}

/// A short bright glint traveling along the stroke — light moving over glass.
// Eight geometric arguments, each used exactly once and named at the call site;
// a parameter struct would add a layer without making the drawing clearer.
#[allow(clippy::too_many_arguments)]
fn glint(
    painter: &egui::Painter,
    pts: &[egui::Pos2],
    cum: &[f32],
    total: f32,
    head: f32,
    color: egui::Color32,
    width: f32,
    ga: f32,
) {
    let steps = 7;
    let span = 26.0;
    for s in 0..steps {
        let d0 = head - span * s as f32 / steps as f32;
        let d1 = head - span * (s as f32 + 1.0) / steps as f32;
        let a = path_point(pts, cum, total, d0);
        let b = path_point(pts, cum, total, d1);
        let fade = 1.0 - s as f32 / steps as f32;
        painter.line_segment(
            [a, b],
            egui::Stroke::new(width + 3.0, ca(color, ga * 0.22 * fade)),
        );
        painter.line_segment(
            [a, b],
            egui::Stroke::new(
                (width - 1.5).max(1.0),
                ca(egui::Color32::WHITE, ga * 0.85 * fade),
            ),
        );
    }
}

/// Real work: run the packer once on a representative job so the first user
/// calculation hits warm code paths. Returns the measured engine time.
fn warmup_engine() -> u64 {
    let mut p = Project::new();
    p.stock = vec![
        StockSheet::new("W-001".into(), 2440.0, 1220.0, 4),
        StockSheet::new("W-002".into(), 800.0, 600.0, 2),
    ];
    p.kerf = 4.0;
    p.min_offcut_size = 200.0;
    for (i, (w, h)) in [
        (600.0, 400.0),
        (450.0, 300.0),
        (300.0, 200.0),
        (1200.0, 900.0),
        (250.0, 150.0),
        (500.0, 500.0),
    ]
    .iter()
    .enumerate()
    {
        p.parts.push(Part::new(format!("W{}", i + 1), *w, *h, 6));
    }
    calculate(&p).calculation_time_ms
}

// ---------------------------------------------------------------- wrapper app

pub struct SplashApp {
    inner: MaterialCutApp,
    start: Option<f64>,
    phase: Phase,
    fade_start: f64,
    fade_t: f64,
    finished: bool,
    engine_ms: u64,
    tasks: Vec<Task>,
}

impl SplashApp {
    pub fn new(inner: MaterialCutApp) -> Self {
        Self {
            inner,
            start: None,
            phase: Phase::Running,
            fade_start: 0.0,
            fade_t: RUN_TIME,
            finished: false,
            engine_ms: 0,
            tasks: TASK_LABELS
                .iter()
                .map(|&label| Task { label, done: false })
                .collect(),
        }
    }

    fn run_task(&mut self, i: usize) {
        if i == 2 {
            self.engine_ms = warmup_engine();
        }
        self.tasks[i].done = true;
    }

    fn advance(&mut self, t: f64) {
        for i in 0..self.tasks.len() {
            if !self.tasks[i].done && t >= TASK_AT[i] {
                self.run_task(i);
            }
        }
    }

    fn complete_all(&mut self) {
        for i in 0..self.tasks.len() {
            if !self.tasks[i].done {
                self.run_task(i);
            }
        }
    }

    // ---------------------------------------------------------------- paint

    fn paint_splash(&self, ctx: &egui::Context, t: f64, ga: f32) {
        let rect = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("high_blossom_splash"),
        ));
        let (w, h) = (rect.width(), rect.height());
        let cx = rect.center().x;

        // ---- Porcelain glass field: three-stop vertical gradient ----
        let bands = 56;
        for i in 0..bands {
            let f = i as f32 / bands as f32;
            let color = if f < 0.5 {
                lerp_color(PORCELAIN_TOP, PORCELAIN_MID, f * 2.0)
            } else {
                lerp_color(PORCELAIN_MID, PORCELAIN_BOT, (f - 0.5) * 2.0)
            };
            let y0 = rect.top() + h * f;
            let y1 = rect.top() + h * (i as f32 + 1.0) / bands as f32 + 0.5;
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(rect.left(), y0), egui::pos2(rect.right(), y1)),
                0.0,
                ca(color, ga),
            );
        }

        // ---- Technical grid in steel blue ----
        let spacing = 56.0;
        let mut k = 0;
        let mut x = rect.left();
        while x <= rect.right() {
            let a = if k % 4 == 0 { 16.0 } else { 9.0 };
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(
                    1.0_f32,
                    ca(
                        egui::Color32::from_rgba_unmultiplied(124, 138, 160, a as u8),
                        ga,
                    ),
                ),
            );
            x += spacing;
            k += 1;
        }
        let mut k = 0;
        let mut y = rect.top();
        while y <= rect.bottom() {
            let a = if k % 4 == 0 { 16.0 } else { 9.0 };
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                egui::Stroke::new(
                    1.0_f32,
                    ca(
                        egui::Color32::from_rgba_unmultiplied(124, 138, 160, a as u8),
                        ga,
                    ),
                ),
            );
            y += spacing;
            k += 1;
        }

        // ---- Film grain ----
        for i in 0..110 {
            let px = rect.left() + hash(i, 7.0) as f32 * w;
            let py = rect.top() + hash(i, 13.0) as f32 * h;
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(px, py), egui::vec2(1.0, 1.0)),
                0.0,
                ca(egui::Color32::from_rgba_unmultiplied(23, 24, 28, 3), ga),
            );
        }

        // ---- Drifting light streaks ----
        for k in 0..3 {
            let speed = 26.0 + k as f64 * 14.0;
            let bw = 90.0 + k as f32 * 60.0;
            let phase = k as f64 * 430.0;
            let sx = (((t * speed + phase) % (w as f64 + 600.0)) - 300.0) as f32 + rect.left();
            let skew = h * 0.35;
            let color = match k {
                0 => egui::Color32::from_rgba_unmultiplied(255, 255, 255, 60),
                1 => egui::Color32::from_rgba_unmultiplied(171, 173, 181, 12),
                _ => egui::Color32::from_rgba_unmultiplied(194, 34, 58, 5),
            };
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(sx, rect.top()),
                    egui::pos2(sx + bw, rect.top()),
                    egui::pos2(sx + bw - skew, rect.bottom()),
                    egui::pos2(sx - skew, rect.bottom()),
                ],
                ca(color, ga),
                egui::Stroke::NONE,
            ));
        }

        // ---- Floating glass shards in brand hues ----
        let shard_colors = [SILVER, CRIMSON, STEEL, INK];
        for i in 0..18 {
            let r1 = hash(i, 1.0);
            let r2 = hash(i, 2.0);
            let r3 = hash(i, 3.0);
            let size = 3.0 + 6.0 * r1 as f32;
            let span = h as f64 + 60.0;
            let py = rect.bottom() + 30.0 - ((t * (12.0 + 26.0 * r3) + r1 * span) % span) as f32;
            let px = rect.left() + r2 as f32 * w + ((t * 0.4 + i as f64).sin() as f32) * 18.0;
            let ang = (t * (0.3 + r3 * 0.6) + i as f64) as f32;
            let (s, c) = (ang.sin(), ang.cos());
            let rot = |v: egui::Vec2| egui::vec2(v.x * c - v.y * s, v.x * s + v.y * c);
            let center = egui::pos2(px, py);
            let color = shard_colors[i % shard_colors.len()];
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + rot(egui::vec2(-size, -size * 0.6)),
                    center + rot(egui::vec2(size, -size * 0.6)),
                    center + rot(egui::vec2(size * 0.7, size * 0.6)),
                    center + rot(egui::vec2(-size * 0.7, size * 0.6)),
                ],
                ca(
                    egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 16),
                    ga,
                ),
                egui::Stroke::NONE,
            ));
        }

        // ---- Brand mark: the two diamonds draw themselves on ----
        let logo_t = ease_out_cubic(((t - 0.05) / 0.55) as f32);
        let la = ga * logo_t;
        let scale = 0.92 + 0.08 * logo_t;
        let half = 105.0 * scale;
        let corner = 18.0 * scale;
        let stroke_w = 5.5 * scale;
        let breathe = (t * 0.9).sin() as f32 * 1.5;
        let lcy = rect.center().y - 96.0 + (t * 1.2).sin() as f32 * 2.0;
        let gray_c = egui::pos2(cx - 27.0 * scale - breathe, lcy);
        let red_c = egui::pos2(cx + 27.0 * scale + breathe, lcy);

        // Warm crimson halo behind the mark
        let pulse = 1.0 + 0.03 * (t * 2.1).sin() as f32;
        for (r, a) in [(150.0, 6.0), (110.0, 8.0), (74.0, 10.0)] {
            painter.circle_filled(
                egui::pos2(cx, lcy),
                r * pulse,
                ca(
                    egui::Color32::from_rgba_unmultiplied(194, 34, 58, a as u8),
                    la,
                ),
            );
        }

        let gray_pts = diamond_path(gray_c, half, corner);
        let red_pts = diamond_path(red_c, half, corner);
        let (gray_cum, gray_total) = path_cumulative(&gray_pts);
        let (red_cum, red_total) = path_cumulative(&red_pts);

        let gray_p = smoothstep(((t - 0.15) / 1.1) as f32);
        let red_p = smoothstep(((t - 0.40) / 1.2) as f32);

        // Silver diamond (behind, left)
        stroke_partial(
            &painter,
            &gray_pts,
            gray_total,
            gray_p * gray_total,
            egui::Stroke::new(
                stroke_w + 4.0,
                ca(egui::Color32::from_rgba_unmultiplied(171, 173, 181, 40), la),
            ),
        );
        stroke_partial(
            &painter,
            &gray_pts,
            gray_total,
            gray_p * gray_total,
            egui::Stroke::new(stroke_w, ca(SILVER, la)),
        );

        // Crimson diamond (in front, right)
        stroke_partial(
            &painter,
            &red_pts,
            red_total,
            red_p * red_total,
            egui::Stroke::new(
                stroke_w + 4.0,
                ca(egui::Color32::from_rgba_unmultiplied(194, 34, 58, 46), la),
            ),
        );
        stroke_partial(
            &painter,
            &red_pts,
            red_total,
            red_p * red_total,
            egui::Stroke::new(stroke_w, ca(CRIMSON, la)),
        );

        // Cutting-head glow while each stroke is being drawn
        for (pts, cum, total, p, color) in [
            (&gray_pts, &gray_cum, gray_total, gray_p, SILVER),
            (&red_pts, &red_cum, red_total, red_p, CRIMSON_BRIGHT),
        ] {
            if p > 0.0 && p < 1.0 {
                let head = path_point(pts, cum, total, p * total);
                painter.circle_filled(
                    head,
                    8.0,
                    ca(
                        egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 50),
                        la,
                    ),
                );
                painter.circle_filled(
                    head,
                    4.0,
                    ca(
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 160),
                        la,
                    ),
                );
                painter.circle_filled(head, 2.0, ca(egui::Color32::WHITE, la));
                let spark =
                    egui::vec2((t * 31.0).sin() as f32 * 4.0, (t * 27.0).cos() as f32 * 4.0);
                painter.circle_filled(
                    head + spark,
                    1.2,
                    ca(egui::Color32::from_rgba_unmultiplied(245, 158, 11, 170), la),
                );
                painter.circle_filled(
                    head - spark * 0.7,
                    1.0,
                    ca(egui::Color32::from_rgba_unmultiplied(245, 158, 11, 120), la),
                );
            }
        }

        // Idle: specular glints travel the finished strokes
        if gray_p >= 1.0 {
            let d = ((t - 1.25) * 150.0) as f32 + gray_total * 0.35;
            glint(
                &painter, &gray_pts, &gray_cum, gray_total, d, SILVER, stroke_w, la,
            );
        }
        if red_p >= 1.0 {
            let d = ((t - 1.6) * 170.0) as f32;
            glint(
                &painter,
                &red_pts,
                &red_cum,
                red_total,
                d,
                CRIMSON_BRIGHT,
                stroke_w,
                la,
            );
        }

        // ---- Wordmark band wipes in across the center, like the asset ----
        let (wm_w, wm_h) = tracked(&painter, WORDMARK, 0.0, 0.0, 25.0, 5.5, |_| INK, false);
        let band_t = ease_out_cubic(((t - 1.05) / 0.4) as f32);
        let band_w = (wm_w + 48.0) * band_t;
        let band_h = wm_h + 16.0;
        if band_w > 1.0 {
            let band =
                egui::Rect::from_center_size(egui::pos2(cx, lcy), egui::vec2(band_w, band_h));
            painter.rect_filled(
                band.translate(egui::vec2(0.0, 2.0)),
                3.0,
                ca(
                    egui::Color32::from_rgba_unmultiplied(23, 24, 28, 8),
                    ga * band_t,
                ),
            );
            painter.rect_filled(band, 3.0, ca(egui::Color32::WHITE, ga * band_t));
        }

        // Letters reveal left to right with a small settle
        {
            let mut lx = cx - wm_w / 2.0;
            let base_y = lcy - wm_h / 2.0;
            for (i, ch) in WORDMARK.chars().enumerate() {
                if ch == ' ' {
                    lx += 25.0 * 0.34 + 5.5;
                    continue;
                }
                let a = ease_out_cubic(((t - 1.15 - i as f64 * 0.03) / 0.3) as f32);
                let g = painter.layout_no_wrap(
                    ch.to_string(),
                    egui::FontId::proportional(25.0),
                    ca(INK, ga * a),
                );
                let cw = g.size().x;
                if a > 0.0 {
                    painter.galley(egui::pos2(lx, base_y + (1.0 - a) * 6.0), g, ca(INK, ga * a));
                }
                lx += cw + 5.5;
            }
        }

        // ---- Product line ----
        let tag_t = ease_out_cubic(((t - 1.7) / 0.5) as f32);
        let tag = "MATERIAL CUT · GLASS CUTTING OPTIMIZER";
        let (tw, th) = tracked(&painter, tag, 0.0, 0.0, 9.5, 3.0, |_| SLATE, false);
        let tag_y = lcy + half + 26.0 + (1.0 - tag_t) * 8.0;
        tracked(
            &painter,
            tag,
            cx - tw / 2.0,
            tag_y,
            9.5,
            3.0,
            |_| ca(SLATE, ga * tag_t),
            true,
        );

        // ---- Progress bar ----
        let pr_t = ease_out_cubic(((t - 0.55) / 0.5) as f32);
        let pa = ga * pr_t;
        let bar_w = 340.0f32.min(w - 80.0);
        let bar_x = cx - bar_w / 2.0;
        let bar_y = tag_y + th + 26.0;
        let pe = smoothstep((t / RUN_TIME) as f32);
        let fill_w = bar_w * pe;

        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(bar_x, bar_y), egui::vec2(bar_w, 6.0)),
            3.0,
            ca(SILVER_LIGHT, pa),
        );
        if fill_w > 1.0 {
            let fill_rect =
                egui::Rect::from_min_size(egui::pos2(bar_x, bar_y), egui::vec2(fill_w, 6.0));
            gradient_rounded_rect(
                &painter,
                fill_rect,
                3.0,
                ca(CRIMSON_BRIGHT, pa),
                ca(CRIMSON_DEEP, pa),
                true,
            );
            let clip = painter.with_clip_rect(fill_rect);
            let sx = bar_x + (((t * 140.0) % (bar_w as f64 + 120.0)) as f32) - 60.0;
            clip.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(sx, bar_y),
                    egui::pos2(sx + 34.0, bar_y),
                    egui::pos2(sx + 28.0, bar_y + 6.0),
                    egui::pos2(sx - 6.0, bar_y + 6.0),
                ],
                ca(egui::Color32::from_rgba_unmultiplied(255, 255, 255, 60), pa),
                egui::Stroke::NONE,
            ));
            if pe < 1.0 {
                let tip = egui::pos2(bar_x + fill_w, bar_y + 3.0);
                painter.circle_filled(
                    tip,
                    6.0,
                    ca(egui::Color32::from_rgba_unmultiplied(224, 50, 75, 60), pa),
                );
                painter.circle_filled(
                    tip,
                    2.5,
                    ca(
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 230),
                        pa,
                    ),
                );
            }
        }

        // ---- Task line + percent ----
        let line_y = bar_y + 18.0;
        let done_count = self.tasks.iter().filter(|t| t.done).count();
        let all_done = done_count == self.tasks.len();
        let task_label = if all_done {
            if self.engine_ms == 0 {
                "Ready — cutting engine warmed in under 1 ms".to_string()
            } else {
                format!("Ready — cutting engine warmed in {} ms", self.engine_ms)
            }
        } else {
            self.tasks[done_count].label.to_string()
        };

        let spin_c = egui::pos2(bar_x + 5.0, line_y + 6.0);
        if all_done {
            let p1 = spin_c + egui::vec2(-4.0, 0.0);
            let p2 = spin_c + egui::vec2(-1.0, 3.0);
            let p3 = spin_c + egui::vec2(5.0, -4.0);
            let s = egui::Stroke::new(2.0_f32, ca(GREEN, pa));
            painter.line_segment([p1, p2], s);
            painter.line_segment([p2, p3], s);
        } else {
            let rot = (t * 4.2) as f32;
            for s in 0..14 {
                let a0 = rot + s as f32 / 14.0 * 4.537;
                let a1 = rot + (s as f32 + 1.0) / 14.0 * 4.537;
                let p0 = spin_c + egui::vec2(a0.cos(), a0.sin()) * 5.5;
                let p1 = spin_c + egui::vec2(a1.cos(), a1.sin()) * 5.5;
                let a = 30.0 + 180.0 * s as f32 / 13.0;
                painter.line_segment(
                    [p0, p1],
                    egui::Stroke::new(
                        1.8_f32,
                        ca(
                            egui::Color32::from_rgba_unmultiplied(194, 34, 58, a as u8),
                            pa,
                        ),
                    ),
                );
            }
        }
        painter.text(
            egui::pos2(bar_x + 16.0, line_y),
            egui::Align2::LEFT_TOP,
            &task_label,
            egui::FontId::proportional(11.0),
            ca(if all_done { GREEN } else { SLATE }, pa),
        );
        painter.text(
            egui::pos2(bar_x + bar_w, line_y),
            egui::Align2::RIGHT_TOP,
            format!("{}%", (pe * 100.0).round() as u32),
            egui::FontId::proportional(11.0),
            ca(CRIMSON_DEEP, pa),
        );

        // ---- Version chip ----
        let chip_y = line_y + 42.0;
        let vtext = format!("v{}", env!("CARGO_PKG_VERSION"));
        let vg = painter.layout_no_wrap(
            vtext.clone(),
            egui::FontId::proportional(10.0),
            ca(CRIMSON_DEEP, pa),
        );
        let chip = egui::Rect::from_center_size(
            egui::pos2(cx, chip_y + 10.0),
            egui::vec2(vg.size().x + 18.0, 20.0),
        );
        painter.rect_filled(
            chip,
            10.0,
            ca(egui::Color32::from_rgba_unmultiplied(194, 34, 58, 10), pa),
        );
        painter.rect_stroke(
            chip,
            10.0,
            egui::Stroke::new(
                1.0_f32,
                ca(egui::Color32::from_rgba_unmultiplied(194, 34, 58, 90), pa),
            ),
        );
        painter.galley(chip.center() - vg.size() * 0.5, vg, ca(CRIMSON_DEEP, pa));

        // ---- Footer ----
        let foot_t = ease_out_cubic(((t - 0.6) / 0.5) as f32);
        painter.text(
            egui::pos2(rect.left() + 18.0, rect.bottom() - 14.0),
            egui::Align2::LEFT_BOTTOM,
            "© 2026 HighBlossom PTY (Ltd)",
            egui::FontId::proportional(10.0),
            ca(MUTED, ga * foot_t),
        );
        let skip_t = ease_out_cubic(((t - 1.0) / 0.5) as f32);
        painter.text(
            egui::pos2(rect.right() - 18.0, rect.bottom() - 14.0),
            egui::Align2::RIGHT_BOTTOM,
            "Click anywhere or press any key to skip",
            egui::FontId::proportional(10.0),
            ca(MUTED, ga * skip_t),
        );
    }
}

// ---------------------------------------------------------------- eframe glue

impl eframe::App for SplashApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.finished {
            self.inner.update(ctx, frame);
            return;
        }

        let now = ctx.input(|i| i.time);
        let start = *self.start.get_or_insert(now);
        let t = now - start;
        self.advance(t);

        match self.phase {
            Phase::Running => {
                let skip = ctx.input(|i| {
                    i.pointer.any_click()
                        || i.events
                            .iter()
                            .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
                });
                if skip || t >= RUN_TIME + HOLD_TIME {
                    self.complete_all();
                    self.phase = Phase::Fading;
                    self.fade_start = now;
                    self.fade_t = RUN_TIME;
                    self.inner.update(ctx, frame);
                    self.paint_splash(ctx, self.fade_t, 1.0);
                } else {
                    self.paint_splash(ctx, t, 1.0);
                }
                ctx.request_repaint();
            }
            Phase::Fading => {
                self.inner.update(ctx, frame);
                let ft = ((now - self.fade_start) / FADE_TIME).clamp(0.0, 1.0);
                if ft >= 1.0 {
                    self.finished = true;
                } else {
                    self.paint_splash(ctx, self.fade_t, 1.0 - smoothstep(ft as f32));
                    ctx.request_repaint();
                }
            }
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.finished {
            self.inner.clear_color(visuals)
        } else {
            let [r, g, b, _] = PORCELAIN_TOP.to_array();
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.inner.save(storage);
    }
}
