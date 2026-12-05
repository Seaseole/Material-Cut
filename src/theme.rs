//! Design tokens: the single source of truth for colour, spacing, type and shape.
//!
//! Nothing in the UI should name a colour, a pixel gap or a font size directly.
//! Before this module existed the app had eight font sizes within five pixels of
//! each other, ten ad-hoc spacing values and two radii, which is why the result
//! read as "almost aligned" rather than deliberate. One scale, applied everywhere,
//! is what makes a UI look designed instead of assembled.
//!
//! The contrast tests at the bottom are the part that makes this verifiable
//! without looking at a screenshot: every text token is asserted against the
//! surface it is actually drawn on, at the WCAG AA threshold.

use eframe::egui;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------- theme mode

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeMode::Dark => Palette::dark(),
            ThemeMode::Light => Palette::light(),
        }
    }
}

// ---------------------------------------------------------------- colour

/// Brand constants. These are the identity, not the system: they are used to
/// derive the semantic roles below, and directly only by the brand mark.
pub mod brand {
    use eframe::egui::Color32;

    pub const CRIMSON: Color32 = Color32::from_rgb(0xC2, 0x22, 0x3A);
    pub const CRIMSON_BRIGHT: Color32 = Color32::from_rgb(0xE0, 0x32, 0x4B);
    pub const CRIMSON_DEEP: Color32 = Color32::from_rgb(0x8F, 0x10, 0x24);
    pub const SILVER: Color32 = Color32::from_rgb(0xAB, 0xAD, 0xB5);
    pub const INK: Color32 = Color32::from_rgb(0x17, 0x18, 0x1C);
}

/// Canvas plot colours.
///
/// These are the one place where colours are deliberately *not* semantic roles.
/// A part fill, a waste hatch and an offcut green identify a physical outcome of
/// a cut job, and the same sheet is drawn by the canvas, the legend, the SVG, the
/// PDF and the HTML report. If those five disagree the user cannot trust any of
/// them, so these stay fixed across themes - the reader learns "green is
/// reusable" once and it holds everywhere, including on paper.
///
/// What *is* theme-dependent is the waste band, because its fill is translucent
/// and the composite depends on the surface underneath. Those roles live on
/// `Palette` instead, and `waste_over` makes the composite explicit rather than
/// leaving it to whatever panel the canvas happens to sit in.
pub mod canvas {
    use super::brand;
    use eframe::egui::Color32;

    /// Cut-part fills, in the order the packer assigns them by index. Trimmed
    /// hex so `from_hex` parses (trailing spaces broke this once).
    ///
    /// This array used to exist three times - here for the canvas, and again in
    /// the SVG and PDF exporters - which is exactly how a brand colour drifts.
    /// The exporters read it from here.
    pub const PART_PALETTE: [&str; 8] = [
        "#CBBEEB", "#FFDFBA", "#FFFFBA", "#C7CEEA", "#E2D5F1", "#BAE1FF", "#D0C4DF", "#F2C6E7",
    ];

    /// Fill for part `i`. A malformed token is a bug to surface, not to swallow,
    /// so the fallback is a loud visible blue rather than something transparent.
    pub fn part_color(i: usize) -> Color32 {
        let hex = PART_PALETTE[i % PART_PALETTE.len()];
        Color32::from_hex(hex).unwrap_or(Color32::LIGHT_BLUE)
    }

    /// Entry `i` as raw RGB bytes, for callers that paint pixels instead of
    /// widgets - the `.hgb` thumbnail renderer, which writes a PNG directly and
    /// must not pull `egui` into the format module.
    ///
    /// This exists so the thumbnail reads the same array the canvas and the
    /// exporters do. It previously carried its own fifth copy of the palette as
    /// byte triples, and the accompanying background colour had already drifted
    /// one step off the card token - invisible, but exactly the decay a single
    /// source of truth is supposed to prevent.
    pub fn part_rgb(i: usize) -> [u8; 3] {
        rgb_from_hex(PART_PALETTE[i % PART_PALETTE.len()]).unwrap_or([0x88, 0x88, 0x88])
    }

    /// Parse `#RRGGBB` without egui, so the byte form and the `Color32` form
    /// come from one token rather than from two hand-maintained lists.
    fn rgb_from_hex(hex: &str) -> Option<[u8; 3]> {
        let byte = |hi: u8, lo: u8| {
            let d = |c: u8| match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            };
            Some(d(hi)? * 16 + d(lo)?)
        };
        let b = hex.as_bytes();
        if b.len() != 7 || b[0] != b'#' {
            return None;
        }
        Some([byte(b[1], b[2])?, byte(b[3], b[4])?, byte(b[5], b[6])?])
    }

    /// Waste: scrap too small to reuse. Brand crimson at ~10% alpha, so it reads
    /// as negative space in the sheet rather than as another part.
    pub const WASTE_TINT: Color32 = brand::CRIMSON;
    pub const WASTE_ALPHA: u8 = 26;

    /// Reusable remnant: large enough to be cut from again.
    pub const OFFCUT_FILL: Color32 = Color32::from_rgb(0xCC, 0xFF, 0xCC);
    /// Deep green on the pale fill: 6.6:1, comfortably over AA.
    pub const OFFCUT_LABEL: Color32 = Color32::from_rgb(0x00, 0x64, 0x00);

    /// Text and dimension lines drawn on top of a part fill. The palette is all
    /// light pastels in both themes, so one near-black serves everywhere; the
    /// test at the bottom of this file is what keeps that true if a future
    /// palette entry gets darker.
    pub const CUT_INK: Color32 = Color32::from_gray(30);

    /// Stroke around a placed part: the scribed edge.
    pub const CUT_STROKE: Color32 = brand::INK;

    /// `tint` at `alpha` laid over opaque `bg`, as the single colour it looks
    /// like. Painting the composite instead of the translucent original makes
    /// the canvas independent of whatever is behind it, and lets the contrast
    /// tests assert against the exact pixels the user reads.
    pub fn alpha_over(tint: Color32, alpha: u8, bg: Color32) -> Color32 {
        let a = f32::from(alpha) / 255.0;
        let mix = |t: u8, b: u8| (a * f32::from(t) + (1.0 - a) * f32::from(b)).round() as u8;
        Color32::from_rgb(
            mix(tint.r(), bg.r()),
            mix(tint.g(), bg.g()),
            mix(tint.b(), bg.b()),
        )
    }

    /// The waste fill as it actually appears on the card the canvas is drawn in.
    ///
    /// `surface_raised`, not `surface_sunken`: `section_card` paints the sheet
    /// area with `window_fill`, so that is the colour the tint really lands on.
    pub fn waste_over(card: Color32) -> Color32 {
        alpha_over(WASTE_TINT, WASTE_ALPHA, card)
    }

    /// Background plate for a dimension label: a small opaque patch so the
    /// figure stays readable where it crosses a cut edge or a part fill.
    pub const DIM_PLATE_HEIGHT: f32 = 13.0;

    /// Width of that plate for a label of `chars` characters.
    ///
    /// An estimate rather than a layout, because the canvas draws through a
    /// `Painter` that has no access to the font registry. The factor is
    /// calibrated to `text::MICRO` and deliberately errs wide: a plate a pixel
    /// or two wider than the text is invisible, while a narrower one clips the
    /// figure. It used to be a literal `5.8` repeated at two call sites, which
    /// meant the horizontal and vertical labels could drift apart.
    pub fn dim_plate_width(chars: usize) -> f32 {
        chars as f32 * 5.6 + 6.0
    }
}

/// Semantic colour roles. Every colour the UI draws is one of these; the role
/// says *why* it is that colour, so a change of mind is one edit, not forty.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// The main window background behind panels.
    pub surface: egui::Color32,
    /// Cards, dialogs, popups: one step above `surface`. The canvas is drawn
    /// inside one of these, so this is also the sheet's background.
    pub surface_raised: egui::Color32,
    /// Sunken areas: text-edit wells, the status bar.
    pub surface_sunken: egui::Color32,
    /// Hover/pressed fill for neutral controls.
    pub surface_hover: egui::Color32,
    pub surface_pressed: egui::Color32,

    pub border: egui::Color32,
    pub border_strong: egui::Color32,

    pub text: egui::Color32,
    /// Secondary text: units, counts, hints. Still AA against `surface`.
    pub text_weak: egui::Color32,
    /// Text drawn on top of `accent_fill`.
    pub text_on_accent: egui::Color32,

    /// Fill for primary buttons and selection. Always paired with
    /// `text_on_accent`, so it is chosen for that contrast, not for text on a
    /// panel.
    pub accent_fill: egui::Color32,
    pub accent_hover: egui::Color32,
    pub accent_pressed: egui::Color32,
    /// Accent used as *text* or a thin stroke on `surface`. A different value
    /// from `accent_fill`, because the two have opposite contrast requirements.
    pub accent_text: egui::Color32,

    pub danger: egui::Color32,
    pub warning: egui::Color32,
    pub success: egui::Color32,

    /// The "WASTE" label on the canvas. The fill beneath it is translucent, so
    /// the composite - and therefore the label that clears AA on it - differs
    /// by theme.
    pub canvas_waste_label: egui::Color32,
    /// The dashed boundary of the waste band. At 10% alpha the fill is nearly
    /// invisible on a dark card (1.05:1), so this stroke is what actually makes
    /// the region legible, and it has to clear the UI threshold on its own.
    pub canvas_waste_stroke: egui::Color32,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            surface: egui::Color32::from_rgb(0x1C, 0x1D, 0x23),
            surface_raised: egui::Color32::from_rgb(0x23, 0x24, 0x2B),
            surface_sunken: egui::Color32::from_rgb(0x14, 0x15, 0x1A),
            surface_hover: egui::Color32::from_rgb(0x35, 0x36, 0x40),
            surface_pressed: egui::Color32::from_rgb(0x40, 0x41, 0x4D),

            border: egui::Color32::from_rgb(0x3B, 0x3C, 0x46),
            border_strong: egui::Color32::from_rgb(0x55, 0x57, 0x63),

            text: egui::Color32::from_rgb(0xED, 0xEE, 0xF1),
            text_weak: egui::Color32::from_rgb(0x9A, 0xA0, 0xAC),
            text_on_accent: egui::Color32::from_rgb(0xFF, 0xFF, 0xFF),

            // Crimson, not the bright variant: white text on the bright one is
            // 4.4:1, just under AA, and this is the fill that carries labels.
            accent_fill: brand::CRIMSON,
            accent_hover: egui::Color32::from_rgb(0xD4, 0x2A, 0x42),
            accent_pressed: brand::CRIMSON_DEEP,
            // On a dark surface the bright crimson is only 3.8:1, so accent text
            // is lifted until it clears AA.
            accent_text: egui::Color32::from_rgb(0xF0, 0x6A, 0x7C),

            danger: egui::Color32::from_rgb(0xFF, 0x7A, 0x88),
            warning: egui::Color32::from_rgb(0xF5, 0xB8, 0x4A),
            success: egui::Color32::from_rgb(0x4A, 0xDE, 0x80),

            // 10% crimson over the dark card composites to something darker than
            // the deep crimson this label used to be, which put the text at
            // 1.6:1 - effectively invisible. On a dark card the waste label is
            // the danger token instead, at 5.9:1, and the boundary uses the
            // bright crimson: 3.3:1 against the composite and 3.5:1 against the
            // card, both above the 3.0 UI floor.
            canvas_waste_label: egui::Color32::from_rgb(0xFF, 0x7A, 0x88),
            canvas_waste_stroke: brand::CRIMSON_BRIGHT,
        }
    }

    pub fn light() -> Self {
        Self {
            surface: egui::Color32::from_rgb(0xF4, 0xF4, 0xF7),
            surface_raised: egui::Color32::from_rgb(0xFF, 0xFF, 0xFF),
            surface_sunken: egui::Color32::from_rgb(0xE8, 0xE9, 0xEE),
            surface_hover: egui::Color32::from_rgb(0xE5, 0xE5, 0xEB),
            surface_pressed: egui::Color32::from_rgb(0xD8, 0xD9, 0xE1),

            border: egui::Color32::from_rgb(0xD9, 0xDA, 0xE1),
            border_strong: egui::Color32::from_rgb(0xB6, 0xB8, 0xC2),

            text: brand::INK,
            text_weak: egui::Color32::from_rgb(0x5F, 0x63, 0x6E),
            text_on_accent: egui::Color32::from_rgb(0xFF, 0xFF, 0xFF),

            accent_fill: brand::CRIMSON,
            accent_hover: egui::Color32::from_rgb(0xA8, 0x1B, 0x31),
            accent_pressed: brand::CRIMSON_DEEP,
            // On porcelain the brand crimson itself clears AA as text.
            accent_text: brand::CRIMSON,

            danger: egui::Color32::from_rgb(0xB3, 0x12, 0x2A),
            warning: egui::Color32::from_rgb(0x8A, 0x5A, 0x00),
            success: egui::Color32::from_rgb(0x12, 0x70, 0x4A),

            // On white the composite is a pale pink: deep crimson reads clearly
            // on it (7.9:1) and the brand crimson boundary sits at 5.0:1 against
            // the composite and 5.9:1 against the card, so light mode keeps the
            // identity colours.
            canvas_waste_label: brand::CRIMSON_DEEP,
            canvas_waste_stroke: brand::CRIMSON,
        }
    }
}

// ---------------------------------------------------------------- scales

/// Spacing, on a 4 pt grid. Named by role rather than by size so the intent
/// survives a redesign: "gaps between related things" is stable, "6" is not.
pub mod space {
    /// Between a label and its own value.
    pub const HAIRLINE: f32 = 2.0;
    /// Between tightly related items in a row.
    pub const TIGHT: f32 = 4.0;
    /// Between rows inside a group.
    pub const SNUG: f32 = 8.0;
    /// Between groups.
    pub const GROUP: f32 = 12.0;
    /// Between sections.
    pub const SECTION: f32 = 20.0;
    /// Outer page margin.
    pub const PAGE: f32 = 16.0;

    pub const PANEL_MARGIN_X: f32 = 16.0;
    pub const PANEL_MARGIN_Y: f32 = 10.0;
}

/// Type scale: six steps, roughly a 1.2 ratio, no two within a pixel.
pub mod text {
    /// Canvas labels only: part dimensions, WASTE, OFFCUT. Below `CAPTION`
    /// because a densely packed sheet has no room for 11 px, but a real step on
    /// the scale rather than the 9-and-10 px pair it replaced - two sizes one
    /// pixel apart is precisely the drift this module exists to prevent.
    pub const MICRO: f32 = 10.0;
    pub const CAPTION: f32 = 11.0;
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const SUBHEAD: f32 = 15.0;
    pub const TITLE: f32 = 24.0;
}

/// Corner radii. Two steps plus a pill; anything else reads as a mistake.
pub mod radius {
    pub const DEFAULT: f32 = 6.0;
    pub const CARD: f32 = 10.0;
}

/// Minimum interactive height. 18 px (the egui default) is a hairline target;
/// 26 px is the smallest that is comfortable with a mouse and honest about
/// being clickable.
pub const INTERACT_HEIGHT: f32 = 26.0;

// ---------------------------------------------------------------- style

/// Build the whole egui style from the tokens.
///
/// Interaction states are the part worth understanding: egui resolves a widget
/// to `widgets.active` when it is either **pressed or keyboard-focused**, so
/// painting `active` with the accent - which this app used to do - turned every
/// focused button solid crimson and made focus indistinguishable from a click.
/// `active` is now a neutral pressed surface carrying a 2 px accent outline,
/// which gives keyboard users a visible focus ring for free.
pub fn style(mode: ThemeMode) -> egui::Style {
    let p = mode.palette();
    let mut style = egui::Style::default();

    let mut v = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => egui::Visuals::light(),
    };

    // Text colour is set per widget state rather than through
    // `override_text_color`, which flattens every semantic colour (weak, strong,
    // hyperlink, warn) into one value.
    v.override_text_color = None;

    v.panel_fill = p.surface;
    v.window_fill = p.surface_raised;
    v.extreme_bg_color = p.surface_sunken;
    v.faint_bg_color = p.surface_hover;
    v.code_bg_color = p.surface_sunken;
    v.window_stroke = egui::Stroke::new(1.0_f32, p.border);
    v.window_rounding = egui::Rounding::same(radius::CARD);
    v.menu_rounding = egui::Rounding::same(radius::DEFAULT);
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;

    v.selection.bg_fill = p.accent_fill;
    v.selection.stroke = egui::Stroke::new(1.0_f32, p.text_on_accent);
    v.hyperlink_color = p.accent_text;

    let muted = egui::Stroke::new(1.0_f32, p.border);
    let strong = egui::Stroke::new(1.0_f32, p.border_strong);
    let focus = egui::Stroke::new(2.0_f32, p.accent_text);

    // Non-interactive: labels, separators, table headers.
    v.widgets.noninteractive.bg_fill = p.surface;
    v.widgets.noninteractive.weak_bg_fill = p.surface;
    v.widgets.noninteractive.bg_stroke = muted;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    v.widgets.noninteractive.rounding = egui::Rounding::same(radius::DEFAULT);

    // Inactive: a control at rest.
    v.widgets.inactive.bg_fill = p.surface_raised;
    v.widgets.inactive.weak_bg_fill = p.surface_raised;
    v.widgets.inactive.bg_stroke = muted;
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    v.widgets.inactive.rounding = egui::Rounding::same(radius::DEFAULT);

    // Hovered: the pointer is over it.
    v.widgets.hovered.bg_fill = p.surface_hover;
    v.widgets.hovered.weak_bg_fill = p.surface_hover;
    v.widgets.hovered.bg_stroke = strong;
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    v.widgets.hovered.rounding = egui::Rounding::same(radius::DEFAULT);
    v.widgets.hovered.expansion = 0.0;

    // Active: pressed *or* keyboard-focused. Hence the focus ring.
    v.widgets.active.bg_fill = p.surface_pressed;
    v.widgets.active.weak_bg_fill = p.surface_pressed;
    v.widgets.active.bg_stroke = focus;
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    v.widgets.active.rounding = egui::Rounding::same(radius::DEFAULT);
    v.widgets.active.expansion = 0.0;

    // Open: a menu or combo box that is showing its contents.
    v.widgets.open.bg_fill = p.surface_hover;
    v.widgets.open.weak_bg_fill = p.surface_hover;
    v.widgets.open.bg_stroke = strong;
    v.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    v.widgets.open.rounding = egui::Rounding::same(radius::DEFAULT);

    style.visuals = v;

    style.spacing.item_spacing = egui::vec2(space::SNUG, space::TIGHT + 2.0);
    style.spacing.button_padding = egui::vec2(space::GROUP, 5.0);
    style.spacing.menu_margin = egui::Margin::symmetric(space::SNUG, 6.0);
    style.spacing.window_margin = egui::Margin::same(space::PAGE);
    style.spacing.interact_size = egui::vec2(40.0, INTERACT_HEIGHT);
    style.spacing.indent = 18.0;
    style.spacing.slider_width = 120.0;
    style.spacing.combo_width = 120.0;

    style.text_styles = [
        (
            egui::TextStyle::Heading,
            egui::FontId::proportional(text::SUBHEAD),
        ),
        (
            egui::TextStyle::Body,
            egui::FontId::proportional(text::BODY),
        ),
        (
            egui::TextStyle::Button,
            egui::FontId::proportional(text::BODY),
        ),
        (
            egui::TextStyle::Small,
            egui::FontId::proportional(text::CAPTION),
        ),
        (
            egui::TextStyle::Monospace,
            egui::FontId::monospace(text::SMALL),
        ),
    ]
    .into();

    style
}

// ---------------------------------------------------------------- contrast

/// WCAG relative luminance of an sRGB colour.
#[cfg(test)]
fn luminance(c: egui::Color32) -> f64 {
    let channel = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio between two opaque colours, 1.0..=21.0.
#[cfg(test)]
pub fn contrast(a: egui::Color32, b: egui::Color32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AA for normal-size text. This is the threshold the app is held to.
    const AA_TEXT: f64 = 4.5;
    /// AA for large text, icons and control outlines.
    const AA_UI: f64 = 3.0;

    /// Every text token against the surface it is drawn on, both themes.
    ///
    /// Written as a test rather than checked by eye because contrast is exactly
    /// the kind of thing a screenshot review misses and a user notices as
    /// "hard to read" without being able to say why.
    #[test]
    fn text_tokens_clear_wcag_aa_on_every_surface() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            for (name, surface) in [
                ("surface", p.surface),
                ("surface_raised", p.surface_raised),
                ("surface_sunken", p.surface_sunken),
            ] {
                for (token, colour) in [
                    ("text", p.text),
                    ("text_weak", p.text_weak),
                    ("accent_text", p.accent_text),
                    ("danger", p.danger),
                    ("warning", p.warning),
                    ("success", p.success),
                ] {
                    let ratio = contrast(colour, surface);
                    assert!(
                        ratio >= AA_TEXT,
                        "{:?}: {} on {} is {:.2}:1, below {:.1}:1",
                        mode,
                        token,
                        name,
                        ratio,
                        AA_TEXT
                    );
                }
            }
        }
    }

    /// A filled accent control carries its own label, so the pair is what has
    /// to pass - not the accent against the panel.
    #[test]
    fn accent_fills_are_readable_with_their_own_label() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            for (name, fill) in [
                ("accent_fill", p.accent_fill),
                ("accent_hover", p.accent_hover),
                ("accent_pressed", p.accent_pressed),
            ] {
                let ratio = contrast(p.text_on_accent, fill);
                assert!(
                    ratio >= AA_TEXT,
                    "{:?}: label on {} is {:.2}:1",
                    mode,
                    name,
                    ratio
                );
            }
        }
    }

    /// Borders are not text, but a 1 px hairline that disappears is a real bug.
    #[test]
    fn borders_are_visible_against_their_surfaces() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            for (name, colour) in [("border", p.border), ("border_strong", p.border_strong)] {
                let ratio = contrast(colour, p.surface);
                assert!(
                    ratio >= 1.2,
                    "{:?}: {} is {:.2}:1 against the panel, effectively invisible",
                    mode,
                    name,
                    ratio
                );
            }
        }
    }

    /// The focus ring is the whole keyboard-accessibility story, so it must be
    /// unmistakable against the pressed surface it is drawn on.
    #[test]
    fn the_focus_ring_stands_out_from_the_pressed_surface() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            let ratio = contrast(p.accent_text, p.surface_pressed);
            assert!(
                ratio >= AA_UI,
                "{:?}: focus ring is {:.2}:1 on the pressed fill",
                mode,
                ratio
            );
        }
    }

    /// The canvas is the one place a translucent fill carries a label, so the
    /// assertion is against the composite, not the raw tint. This is the test
    /// that would have caught the old 1.6:1 "WASTE" label in dark mode; the
    /// chrome-side tests above could not see it because the fill underneath
    /// them is not a palette token.
    #[test]
    fn the_waste_label_is_readable_on_the_waste_it_labels() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            let fill = canvas::waste_over(p.surface_raised);
            let ratio = contrast(p.canvas_waste_label, fill);
            assert!(
                ratio >= AA_TEXT,
                "{:?}: waste label is {:.2}:1 on its own composite fill",
                mode,
                ratio
            );
        }
    }

    /// The waste band's fill is deliberately faint - 10% tint is a luminance
    /// difference of about 1.05:1 on a dark card, which no metric would call
    /// visible. That is fine *because* the dashed boundary carries the region,
    /// so the boundary is what has to clear the UI threshold, against both the
    /// card and the composite it encloses.
    #[test]
    fn the_waste_boundary_is_visible_without_help_from_the_fill() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            let fill = canvas::waste_over(p.surface_raised);
            for (name, bg) in [("card", p.surface_raised), ("composite", fill)] {
                let ratio = contrast(p.canvas_waste_stroke, bg);
                assert!(
                    ratio >= AA_UI,
                    "{:?}: waste stroke is {:.2}:1 against {}, below the {:.1}:1 UI floor",
                    mode,
                    ratio,
                    name,
                    AA_UI
                );
            }
        }
    }

    /// Part labels are fixed plot colours, so they are tested once against the
    /// whole palette rather than per theme. The point is to fail if anyone
    /// lightens a palette entry far enough to strand the ink.
    ///
    /// Only `CUT_INK` is in this loop. An earlier version also asserted
    /// `OFFCUT_LABEL` against every part colour, which measured nothing real:
    /// that ink labels the offcut rectangle and is never drawn on a part fill.
    /// It failed at 4.3:1 on the first palette entry and the failure was pure
    /// noise - the trap of writing a test as a sweep over tokens instead of over
    /// the pairs the interface actually produces.
    #[test]
    fn the_cut_ink_is_readable_on_every_part_colour() {
        for hex in canvas::PART_PALETTE {
            let fill = egui::Color32::from_hex(hex)
                .unwrap_or_else(|e| panic!("palette token {hex:?} is not valid hex: {e:?}"));
            let ratio = contrast(canvas::CUT_INK, fill);
            assert!(
                ratio >= AA_TEXT,
                "cut ink on {} is {:.2}:1, below {:.1}:1",
                hex,
                ratio,
                AA_TEXT
            );
        }
    }

    /// The offcut is a positive region - glass you can cut from again - so its
    /// label has to clear AA on its own fill.
    #[test]
    fn the_offcut_label_is_readable_on_the_offcut_fill() {
        let ratio = contrast(canvas::OFFCUT_LABEL, canvas::OFFCUT_FILL);
        assert!(
            ratio >= AA_TEXT,
            "offcut label is {:.2}:1 on its fill",
            ratio
        );
    }

    /// The offcut region has to be perceivable in both themes, and *which* of
    /// its two edges carries it differs by theme:
    ///
    /// * light - pale green on white is 1.12:1, so the fill does nothing and the
    ///   deep-green boundary carries the region at 7.44:1;
    /// * dark - the same fill against the dark card is 13.8:1, unmistakable on
    ///   its own, while the boundary against the card is only 2.08:1.
    ///
    /// Asserting the boundary alone would fail dark mode for no reason; asserting
    /// the fill alone would fail light mode. The honest invariant is that at
    /// least one of the two separates the region from the card, which is what a
    /// reader actually perceives. An earlier version of this test checked only
    /// the boundary and was wrong in exactly that way.
    #[test]
    fn the_offcut_region_is_perceivable_in_both_themes() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            let by_fill = contrast(canvas::OFFCUT_FILL, p.surface_raised);
            let by_edge = contrast(canvas::OFFCUT_LABEL, p.surface_raised);
            assert!(
                by_fill.max(by_edge) >= AA_UI,
                "{:?}: offcut is {:.2}:1 by fill and {:.2}:1 by edge against the \
                 card - neither separates the region",
                mode,
                by_fill,
                by_edge
            );
        }
    }

    /// The part palette is read by the exporters as hex text, so a token that
    /// does not parse would silently change a printed report.
    #[test]
    fn every_part_token_parses_as_a_colour() {
        for hex in canvas::PART_PALETTE {
            assert!(
                egui::Color32::from_hex(hex).is_ok(),
                "palette token {hex:?} does not parse"
            );
        }
    }

    #[test]
    fn alpha_over_matches_the_blending_it_replaces() {
        // Fully transparent returns the background; fully opaque returns the tint.
        let bg = egui::Color32::from_rgb(10, 20, 30);
        let tint = egui::Color32::from_rgb(200, 100, 50);
        assert_eq!(canvas::alpha_over(tint, 0, bg), bg);
        assert_eq!(canvas::alpha_over(tint, 255, bg), tint);
        // Half alpha is a midpoint, within rounding.
        let mid = canvas::alpha_over(tint, 128, bg);
        assert!((i32::from(mid.r()) - 105).abs() <= 1);
        assert!((i32::from(mid.g()) - 60).abs() <= 1);
        assert!((i32::from(mid.b()) - 40).abs() <= 1);
    }

    #[test]
    fn the_two_themes_are_actually_different() {
        assert_ne!(
            ThemeMode::Dark.palette().surface,
            ThemeMode::Light.palette().surface
        );
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
    }
}
