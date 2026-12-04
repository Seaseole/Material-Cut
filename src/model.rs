use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Unit system for measurements
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnitSystem {
    #[default]
    Metric,
    Imperial,
}

impl UnitSystem {
    pub fn label(self) -> &'static str {
        match self {
            UnitSystem::Metric => "mm",
            UnitSystem::Imperial => "in",
        }
    }
}

/// How the optimizer chooses which stock line to cut the next sheet from
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SheetPolicy {
    /// Try every stock line that has sheets left and keep the best yield
    /// (ties go to the smaller sheet, so remnants get used first)
    #[default]
    BestYield,
    /// Use up the smallest sheets (remnants) first
    SmallestFirst,
    /// Use the largest sheets first
    LargestFirst,
}

impl SheetPolicy {
    pub fn label(self) -> &'static str {
        match self {
            SheetPolicy::BestYield => "Best yield",
            SheetPolicy::SmallestFirst => "Smallest first",
            SheetPolicy::LargestFirst => "Largest first",
        }
    }
}

/// One line of stock inventory: a sheet size with a sheet number and a quantity on hand
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StockSheet {
    pub id: Uuid,
    /// User-visible sheet number / code, e.g. "S-001" or "R-014"
    pub sheet_no: String,
    pub width: f64,
    pub height: f64,
    /// Number of sheets of this size available in stock
    pub qty_available: u32,
    /// Whether more sheets of this size can be ordered when stock runs out.
    /// Turn off for remnants and one-off offcuts.
    #[serde(default = "default_true")]
    pub orderable: bool,
}

impl StockSheet {
    pub fn new(sheet_no: String, width: f64, height: f64, qty_available: u32) -> Self {
        Self {
            id: Uuid::new_v4(),
            sheet_no,
            width,
            height,
            qty_available,
            orderable: true,
        }
    }

    pub fn area(&self) -> f64 {
        self.width * self.height
    }

    /// Positive finite size (a line with zero or negative size is ignored by the packer)
    pub fn is_valid(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }
}

/// A single rectangular cut part
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: Uuid,
    pub label: String,
    pub width: f64,
    pub height: f64,
    pub quantity: u32,
    pub lock_rotation: bool,
}

impl Part {
    pub fn new(label: String, width: f64, height: f64, quantity: u32) -> Self {
        Self {
            id: Uuid::new_v4(),
            label,
            width,
            height,
            quantity,
            lock_rotation: false,
        }
    }
}

/// A placed cut on a sheet
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlacedCut {
    pub part_id: Uuid,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub color_index: usize,
}

/// A rectangle in 2D space
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn area(&self) -> f64 {
        self.width * self.height
    }
}

/// Result for a single sheet
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetResult {
    pub sheet_index: u32,
    pub stock_id: Uuid,
    /// Sheet number of the stock line this sheet is cut from
    pub sheet_no: String,
    /// 1-based position of this sheet within its stock line (e.g. S-002 #2)
    pub line_unit_no: u32,
    /// True when this sheet is beyond the quantity in stock (has to be ordered)
    pub from_order: bool,
    pub sheet_width: f64,
    pub sheet_height: f64,
    pub placed_cuts: Vec<PlacedCut>,
    pub waste_rects: Vec<Rect>,
    pub offcut_rects: Vec<Rect>,
    pub used_area: f64,
    pub waste_area: f64,
    pub offcut_area: f64,
}

/// Summary across all sheets
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    /// Total physical sheets in the layout (from stock + to order)
    pub sheets_needed: u32,
    pub sheets_from_stock: u32,
    pub sheets_to_order: u32,
    pub unplaced_units: u32,
    /// Totals across every (valid) stock line: sheets on hand and sheets left over
    pub stock_sheets_total: u32,
    pub stock_sheets_remaining: u32,
    pub stock_area_total: f64,
    pub stock_area_remaining: f64,
    pub total_waste_percent: f64,
    pub offcut_area: f64,
    pub used_area: f64,
    pub waste_area: f64,
}

/// Per stock line: how many sheets are on hand, required, left over, or missing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockUsage {
    pub stock_id: Uuid,
    pub sheet_no: String,
    pub width: f64,
    pub height: f64,
    pub in_stock: u32,
    /// Sheets of this line the layout uses (can exceed `in_stock`)
    pub required: u32,
    /// `in_stock - required`, never negative
    pub remaining: u32,
    /// Sheets that must be ordered because demand exceeds stock
    pub shortfall: u32,
    pub used_area: f64,
    pub sheet_area: f64,
}

impl StockUsage {
    /// Share of the used sheets' area covered by parts, in percent
    pub fn yield_percent(&self) -> f64 {
        if self.sheet_area > 0.0 {
            100.0 * self.used_area / self.sheet_area
        } else {
            0.0
        }
    }
}

/// Why a part (or some of its units) could not be placed
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnplacedReason {
    /// Larger than every stock sheet
    TooLarge,
    /// Width, height or quantity is zero or negative
    InvalidSize,
    /// Fits a sheet, but stock ran out and ordering extra sheets is off
    NoStock,
}

impl UnplacedReason {
    pub fn label(self) -> &'static str {
        match self {
            UnplacedReason::TooLarge => "Larger than every stock sheet",
            UnplacedReason::InvalidSize => "Invalid size",
            UnplacedReason::NoStock => "Out of stock",
        }
    }
}

/// Per part: required quantity versus what was placed
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartUsage {
    pub part_id: Uuid,
    pub label: String,
    pub required: u32,
    pub placed: u32,
    pub unplaced: u32,
    pub reason: Option<UnplacedReason>,
}

/// Complete calculation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalculationResult {
    pub sheets: Vec<SheetResult>,
    pub stock_usage: Vec<StockUsage>,
    pub part_usage: Vec<PartUsage>,
    pub summary: Summary,
    pub calculation_time_ms: u64,
}

/// Project metadata
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectMetadata {
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
    pub version: String,
}

impl Default for ProjectMetadata {
    fn default() -> Self {
        let now = Utc::now();
        Self {
            created_at: now,
            modified_at: now,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

// ---------------------------------------------------------------- limits

/// Hard limits on what a project may contain.
///
/// These exist because a `.hgb` file is not a trusted input. The container has a magic
/// number, a version and a CRC per section, which catches corruption but says nothing
/// about intent: a hand-edited file can declare a part with a quantity of four billion
/// and the packer will try to materialise it. The UI clamps what a person can type; this
/// is the boundary that clamps what a file can claim.
///
/// Every limit matches or exceeds what the UI allows, so a project created in the app can
/// never fail its own validation.
pub const MAX_STOCK_LINES: usize = 1_000;
pub const MAX_PARTS: usize = 10_000;
pub const MAX_PART_QUANTITY: u32 = 10_000;
pub const MAX_STOCK_QUANTITY: u32 = 100_000;
/// Largest accepted dimension, in the project's own unit (100 m in millimetres).
pub const MAX_DIMENSION: f64 = 100_000.0;
/// Longest accepted label or sheet number, in characters.
pub const MAX_TEXT_LEN: usize = 4_096;

fn check_dimension(what: &str, field: &str, value: f64) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("{what} has a non-numeric {field}."));
    }
    // Negative sizes are legal here: the packer reports them as "invalid size" rather
    // than pretending they are zero. Only the magnitude is bounded.
    if value.abs() > MAX_DIMENSION {
        return Err(format!(
            "{what} {field} of {value} is beyond the {MAX_DIMENSION} limit."
        ));
    }
    Ok(())
}

fn check_text(what: &str, text: &str) -> Result<(), String> {
    let len = text.chars().count();
    if len > MAX_TEXT_LEN {
        return Err(format!(
            "{what} is {len} characters long; the limit is {MAX_TEXT_LEN}."
        ));
    }
    Ok(())
}

/// A cutting optimization project
///
/// `PartialEq` is what lets the editor tell a real edit from a redraw, and what
/// decides whether an undo brought the project back to its saved state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub unit_system: UnitSystem,
    /// Stock inventory: sheet numbers, sizes and quantities on hand
    #[serde(default)]
    pub stock: Vec<StockSheet>,
    /// If demand exceeds stock, open extra sheets (reported as "to order")
    /// instead of leaving parts unplaced
    #[serde(default = "default_true")]
    pub allow_extra_sheets: bool,
    #[serde(default)]
    pub sheet_policy: SheetPolicy,
    pub kerf: f64,
    pub min_offcut_size: f64,
    pub parts: Vec<Part>,
    pub metadata: ProjectMetadata,
    /// Read only from project files saved before the stock table existed;
    /// `migrate()` turns them into a stock line. Never written back out.
    #[serde(default, rename = "sheet_width", skip_serializing)]
    legacy_sheet_width: f64,
    #[serde(default, rename = "sheet_height", skip_serializing)]
    legacy_sheet_height: f64,
}

fn default_true() -> bool {
    true
}

/// A project with no stock lines, no parts and zero cutting settings.
/// The user defines every value, either in the "New Project" dialog or by
/// editing the tables in the main window.
impl Default for Project {
    fn default() -> Self {
        Self {
            unit_system: UnitSystem::default(),
            stock: Vec::new(),
            allow_extra_sheets: true,
            sheet_policy: SheetPolicy::default(),
            kerf: 0.0,
            min_offcut_size: 0.0,
            parts: Vec::new(),
            metadata: ProjectMetadata::default(),
            legacy_sheet_width: 0.0,
            legacy_sheet_height: 0.0,
        }
    }
}

impl Project {
    /// Reject a project that could not have come from this app.
    ///
    /// Called on every file read, before the data reaches the packer. Errors name the
    /// limit so a legitimate user with a huge project can tell what happened.
    pub fn validate(&self) -> Result<(), String> {
        if self.stock.len() > MAX_STOCK_LINES {
            return Err(format!(
                "File declares {} stock lines; the limit is {MAX_STOCK_LINES}.",
                self.stock.len()
            ));
        }
        if self.parts.len() > MAX_PARTS {
            return Err(format!(
                "File declares {} cut lines; the limit is {MAX_PARTS}.",
                self.parts.len()
            ));
        }
        check_dimension("Cutting gap (kerf)", "value", self.kerf)?;
        check_dimension("Minimum offcut size", "value", self.min_offcut_size)?;

        for (i, sheet) in self.stock.iter().enumerate() {
            let what = format!("Stock line {}", i + 1);
            check_dimension(&what, "width", sheet.width)?;
            check_dimension(&what, "height", sheet.height)?;
            if sheet.qty_available > MAX_STOCK_QUANTITY {
                return Err(format!(
                    "{what} declares {} sheets; the limit is {MAX_STOCK_QUANTITY}.",
                    sheet.qty_available
                ));
            }
            check_text(&format!("{what} sheet number"), &sheet.sheet_no)?;
        }

        for (i, part) in self.parts.iter().enumerate() {
            let what = format!("Cut line {}", i + 1);
            check_dimension(&what, "width", part.width)?;
            check_dimension(&what, "height", part.height)?;
            if part.quantity > MAX_PART_QUANTITY {
                return Err(format!(
                    "{what} declares a quantity of {}; the limit is {MAX_PART_QUANTITY}.",
                    part.quantity
                ));
            }
            check_text(&format!("{what} label"), &part.label)?;
        }

        Ok(())
    }
}

impl Project {
    pub fn new() -> Self {
        Self::default()
    }

    /// Upgrade a project loaded from an older file. Returns true if anything changed.
    /// Older files had one unlimited sheet size; it becomes stock line S-001 with
    /// quantity 0, so the result reads "to order" until real quantities are entered.
    pub fn migrate(&mut self) -> bool {
        let mut changed = false;
        if self.stock.is_empty() && self.legacy_sheet_width > 0.0 && self.legacy_sheet_height > 0.0
        {
            self.stock.push(StockSheet::new(
                "S-001".to_string(),
                self.legacy_sheet_width,
                self.legacy_sheet_height,
                0,
            ));
            changed = true;
        }
        self.legacy_sheet_width = 0.0;
        self.legacy_sheet_height = 0.0;
        changed
    }

    /// Next unused sheet number like "S-003"
    pub fn next_sheet_no(&self) -> String {
        let mut n = self.stock.len() + 1;
        loop {
            let candidate = format!("S-{:03}", n);
            if !self.stock.iter().any(|s| s.sheet_no == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Sheet numbers used by more than one stock line (sheet numbers must be unique)
    pub fn duplicate_sheet_nos(&self) -> Vec<String> {
        let mut dups: Vec<String> = Vec::new();
        for (i, s) in self.stock.iter().enumerate() {
            let is_dup = self
                .stock
                .iter()
                .enumerate()
                .any(|(j, o)| i != j && o.sheet_no == s.sheet_no);
            if is_dup && !dups.contains(&s.sheet_no) {
                dups.push(s.sheet_no.clone());
            }
        }
        dups
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> Project {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 3000.0, 2000.0, 4)];
        p.parts = vec![Part::new("A".into(), 500.0, 400.0, 2)];
        p.kerf = 3.0;
        p.min_offcut_size = 100.0;
        p
    }

    #[test]
    fn a_project_from_the_ui_passes() {
        assert!(valid().validate().is_ok());
    }

    #[test]
    fn a_quantity_beyond_the_limit_is_refused() {
        let mut p = valid();
        p.parts[0].quantity = MAX_PART_QUANTITY + 1;
        let err = p.validate().unwrap_err();
        assert!(err.contains("quantity"), "{err}");
        assert!(err.contains(&MAX_PART_QUANTITY.to_string()), "{err}");
    }

    #[test]
    fn a_non_finite_dimension_is_refused() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut p = valid();
            p.parts[0].width = bad;
            assert!(p.validate().is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn an_absurd_dimension_is_refused_but_a_negative_one_is_not() {
        let mut p = valid();
        p.stock[0].width = MAX_DIMENSION * 2.0;
        assert!(p.validate().is_err());

        // A negative size is a legal, user-visible state: the packer reports it as
        // "invalid size" instead of silently treating it as zero.
        let mut p = valid();
        p.parts[0].width = -5.0;
        assert!(p.validate().is_ok());
    }

    #[test]
    fn too_many_lines_are_refused() {
        let mut p = valid();
        p.parts = (0..=MAX_PARTS)
            .map(|i| Part::new(format!("P{i}"), 10.0, 10.0, 1))
            .collect();
        assert!(p.validate().is_err());
    }

    #[test]
    fn an_overlong_label_is_refused() {
        let mut p = valid();
        p.parts[0].label = "x".repeat(MAX_TEXT_LEN + 1);
        assert!(p.validate().is_err());
    }
}
