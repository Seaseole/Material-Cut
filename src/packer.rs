use crate::model::{
    CalculationResult, PartUsage, PlacedCut, Project, Rect, SheetPolicy, SheetResult, StockSheet,
    StockUsage, Summary, UnplacedReason,
};
use std::time::Instant;

const EPS: f64 = 1e-6;

/// A flattened cut ready for packing
#[derive(Debug, Clone)]
struct CutToPlace {
    pub part_id: uuid::Uuid,
    pub part_idx: usize,
    pub label: String,
    pub width: f64,
    pub height: f64,
    pub color_index: usize,
}

/// Normalized rectangle with x1, y1, x2, y2 for internal geometry math
#[derive(Debug, Clone, Copy)]
struct NormRect {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

fn fits(width: f64, height: f64, stock: &StockSheet) -> bool {
    width <= stock.width + EPS && height <= stock.height + EPS
}

fn part_label(label: &str, part_idx: usize) -> String {
    if label.is_empty() {
        format!("Part {}", part_idx + 1)
    } else {
        label.to_string()
    }
}

/// Run the complete packing calculation against the project's stock inventory.
///
/// Sheets are cut from stock lines according to `sheet_policy`, never using more
/// sheets of a line than `qty_available`. When stock runs out and
/// `allow_extra_sheets` is on, extra sheets are taken from orderable lines and show
/// up as shortfall; otherwise the remaining parts are reported as unplaced.
pub fn calculate(project: &Project) -> CalculationResult {
    let start = Instant::now();
    let min_offcut = project.min_offcut_size;
    let kerf = project.kerf.max(0.0);
    let stock = &project.stock;

    // Per-part bookkeeping
    let mut part_usage: Vec<PartUsage> = project
        .parts
        .iter()
        .enumerate()
        .map(|(idx, p)| PartUsage {
            part_id: p.id,
            label: part_label(&p.label, idx),
            required: p.quantity,
            placed: 0,
            unplaced: 0,
            reason: None,
        })
        .collect();

    // Flatten parts by quantity; parts that can never be placed are reported, not clamped
    let mut cuts: Vec<CutToPlace> = Vec::new();
    for (part_idx, part) in project.parts.iter().enumerate() {
        if part.quantity == 0 {
            continue;
        }
        if part.width <= 0.0 || part.height <= 0.0 {
            part_usage[part_idx].reason = Some(UnplacedReason::InvalidSize);
            continue;
        }
        if !stock
            .iter()
            .any(|s| s.is_valid() && fits(part.width, part.height, s))
        {
            part_usage[part_idx].reason = Some(UnplacedReason::TooLarge);
            continue;
        }
        for i in 0..part.quantity {
            cuts.push(CutToPlace {
                part_id: part.id,
                part_idx,
                label: if part.label.is_empty() {
                    format!("Part {}", part_idx + 1)
                } else if part.quantity > 1 {
                    format!("{} ({})", part.label, i + 1)
                } else {
                    part.label.clone()
                },
                width: part.width,
                height: part.height,
                color_index: part_idx % 8,
            });
        }
    }

    // Tallest first (shelf heuristic); width breaks ties so the order is deterministic
    cuts.sort_by(|a, b| {
        b.height
            .partial_cmp(&a.height)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                b.width
                    .partial_cmp(&a.width)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });

    let mut left: Vec<u32> = stock.iter().map(|s| s.qty_available).collect();
    let mut used_count: Vec<u32> = vec![0; stock.len()];
    let mut line_used_area: Vec<f64> = vec![0.0; stock.len()];
    let mut sheets: Vec<SheetResult> = Vec::new();
    let mut remaining = cuts;

    while !remaining.is_empty() {
        // 1) a sheet from stock on hand, 2) otherwise an orderable extra sheet
        let (line, from_order) =
            match choose_sheet(&remaining, stock, Some(&left), project.sheet_policy, kerf) {
                Some(i) => (i, false),
                None if project.allow_extra_sheets => {
                    match choose_sheet(&remaining, stock, None, project.sheet_policy, kerf) {
                        Some(i) => (i, true),
                        None => break,
                    }
                }
                None => break,
            };

        let line_stock = &stock[line];
        let (placed, taken) = pack_sheet(&remaining, line_stock.width, line_stock.height, kerf);
        if placed.is_empty() {
            break; // cannot happen (choose_sheet checks), but never loop forever
        }

        for &idx in &taken {
            part_usage[remaining[idx].part_idx].placed += 1;
        }
        let mut is_taken = vec![false; remaining.len()];
        for &idx in &taken {
            is_taken[idx] = true;
        }
        let mut k = 0;
        remaining.retain(|_| {
            let keep = !is_taken[k];
            k += 1;
            keep
        });

        used_count[line] += 1;
        if !from_order {
            left[line] -= 1;
        }

        let sheet = build_sheet_result(
            placed,
            line_stock,
            sheets.len() as u32,
            used_count[line],
            from_order,
            min_offcut,
        );
        line_used_area[line] += sheet.used_area;
        sheets.push(sheet);
    }

    // Whatever is left could not be placed
    for cut in &remaining {
        part_usage[cut.part_idx]
            .reason
            .get_or_insert(UnplacedReason::NoStock);
    }
    for pu in &mut part_usage {
        pu.unplaced = pu.required.saturating_sub(pu.placed);
    }

    // Per-line stock usage: on hand, required, remaining, shortfall
    let stock_usage: Vec<StockUsage> = stock
        .iter()
        .enumerate()
        .map(|(i, s)| StockUsage {
            stock_id: s.id,
            sheet_no: s.sheet_no.clone(),
            width: s.width,
            height: s.height,
            in_stock: s.qty_available,
            required: used_count[i],
            remaining: s.qty_available.saturating_sub(used_count[i]),
            shortfall: used_count[i].saturating_sub(s.qty_available),
            used_area: line_used_area[i],
            sheet_area: used_count[i] as f64 * s.area().max(0.0),
        })
        .collect();

    let calculation_time_ms = start.elapsed().as_millis() as u64;

    let sheets_needed = sheets.len() as u32;
    let sheets_to_order: u32 = stock_usage.iter().map(|u| u.shortfall).sum();
    let total_used_area: f64 = sheets.iter().map(|s| s.used_area).sum();
    let total_waste_area: f64 = sheets.iter().map(|s| s.waste_area).sum();
    let total_offcut_area: f64 = sheets.iter().map(|s| s.offcut_area).sum();
    let total_sheet_area: f64 = sheets.iter().map(|s| s.sheet_width * s.sheet_height).sum();
    let total_waste_percent = if total_sheet_area > 0.0 {
        (total_waste_area / total_sheet_area) * 100.0
    } else {
        0.0
    };

    // Totals across all usable stock lines
    let mut stock_sheets_total = 0u32;
    let mut stock_sheets_remaining = 0u32;
    let mut stock_area_total = 0.0f64;
    let mut stock_area_remaining = 0.0f64;
    for (s, u) in stock.iter().zip(stock_usage.iter()) {
        if !s.is_valid() {
            continue;
        }
        stock_sheets_total += u.in_stock;
        stock_sheets_remaining += u.remaining;
        stock_area_total += u.in_stock as f64 * s.area();
        stock_area_remaining += u.remaining as f64 * s.area();
    }

    let summary = Summary {
        sheets_needed,
        sheets_from_stock: sheets_needed - sheets_to_order.min(sheets_needed),
        sheets_to_order,
        unplaced_units: part_usage.iter().map(|p| p.unplaced).sum(),
        stock_sheets_total,
        stock_sheets_remaining,
        stock_area_total,
        stock_area_remaining,
        total_waste_percent,
        offcut_area: total_offcut_area,
        used_area: total_used_area,
        waste_area: total_waste_area,
    };

    CalculationResult {
        sheets,
        stock_usage,
        part_usage,
        summary,
        calculation_time_ms,
    }
}

/// Pick the stock line to cut the next sheet from.
///
/// `left` = Some(quantities left) restricts to lines that still have sheets in stock;
/// `None` considers orderable lines regardless of quantity (extra sheets to order).
/// Only lines where at least one remaining part fits are candidates.
fn choose_sheet(
    remaining: &[CutToPlace],
    stock: &[StockSheet],
    left: Option<&[u32]>,
    policy: SheetPolicy,
    kerf: f64,
) -> Option<usize> {
    let candidates: Vec<usize> = (0..stock.len())
        .filter(|&i| {
            let s = &stock[i];
            s.is_valid()
                && match left {
                    Some(l) => l[i] > 0,
                    None => s.orderable,
                }
                && remaining.iter().any(|c| fits(c.width, c.height, s))
        })
        .collect();

    match policy {
        SheetPolicy::SmallestFirst => candidates
            .into_iter()
            .min_by(|&a, &b| stock[a].area().total_cmp(&stock[b].area()).then(a.cmp(&b))),
        SheetPolicy::LargestFirst => candidates
            .into_iter()
            .max_by(|&a, &b| stock[a].area().total_cmp(&stock[b].area()).then(b.cmp(&a))),
        SheetPolicy::BestYield => {
            // Simulate each candidate; best yield wins, smaller sheet breaks ties
            let mut best: Option<(usize, f64)> = None;
            for i in candidates {
                let s = &stock[i];
                let (placed, _) = pack_sheet(remaining, s.width, s.height, kerf);
                let placed_area: f64 = placed.iter().map(|p| p.width * p.height).sum();
                let y = placed_area / s.area();
                best = match best {
                    None => Some((i, y)),
                    Some((bi, by)) => {
                        let better = y > by + 1e-9
                            || ((y - by).abs() <= 1e-9 && s.area() < stock[bi].area());
                        if better {
                            Some((i, y))
                        } else {
                            Some((bi, by))
                        }
                    }
                };
            }
            best.map(|(i, _)| i)
        }
    }
}

/// Fill one sheet with shelves from `remaining` (sorted tallest first).
/// A shelf starts with the first part that fits below the previous shelf, then every
/// later part that fits the shelf's height and leftover width joins it.
/// Returns the placements and the indices (into `remaining`) that were placed.
fn pack_sheet(
    remaining: &[CutToPlace],
    sheet_w: f64,
    sheet_h: f64,
    kerf: f64,
) -> (Vec<PlacedCut>, Vec<usize>) {
    let mut taken = vec![false; remaining.len()];
    let mut placed: Vec<PlacedCut> = Vec::new();
    let mut taken_idx: Vec<usize> = Vec::new();
    let mut y = 0.0;

    loop {
        let first = (0..remaining.len()).find(|&i| {
            !taken[i]
                && remaining[i].width <= sheet_w + EPS
                && y + remaining[i].height <= sheet_h + EPS
        });
        let Some(first) = first else { break };
        let shelf_h = remaining[first].height;
        let mut x = 0.0;

        for i in first..remaining.len() {
            if taken[i] {
                continue;
            }
            let c = &remaining[i];
            if c.height <= shelf_h + EPS && x + c.width <= sheet_w + EPS {
                placed.push(PlacedCut {
                    part_id: c.part_id,
                    label: c.label.clone(),
                    x,
                    y,
                    width: c.width,
                    height: c.height,
                    color_index: c.color_index,
                });
                taken[i] = true;
                taken_idx.push(i);
                x += c.width + kerf;
            }
        }
        y += shelf_h + kerf;
    }

    (placed, taken_idx)
}

/// Build the per-sheet result: classify the empty space as waste or reusable offcut
fn build_sheet_result(
    placed: Vec<PlacedCut>,
    stock: &StockSheet,
    sheet_index: u32,
    line_unit_no: u32,
    from_order: bool,
    min_offcut: f64,
) -> SheetResult {
    let all_cuts: Vec<Rect> = placed
        .iter()
        .map(|c| Rect {
            x: c.x,
            y: c.y,
            width: c.width,
            height: c.height,
        })
        .collect();
    let used_area: f64 = placed.iter().map(|c| c.width * c.height).sum();

    // Keep ALL empty areas (down to a sub-mm epsilon) so small strips are classified
    // as waste rather than silently dropped.
    let empty_rects = find_empty_rectangles(&all_cuts, stock.width, stock.height, 0.5);

    let mut offcut_rects = Vec::new();
    let mut waste_rects = Vec::new();
    let mut offcut_area = 0.0;
    let mut waste_area = 0.0;
    for rect in empty_rects {
        let area = rect.area();
        if rect.width >= min_offcut && rect.height >= min_offcut {
            offcut_rects.push(rect);
            offcut_area += area;
        } else {
            waste_rects.push(rect);
            waste_area += area;
        }
    }

    SheetResult {
        sheet_index,
        stock_id: stock.id,
        sheet_no: stock.sheet_no.clone(),
        line_unit_no,
        from_order,
        sheet_width: stock.width,
        sheet_height: stock.height,
        placed_cuts: placed,
        waste_rects,
        offcut_rects,
        used_area,
        waste_area,
        offcut_area,
    }
}

/// First column whose right edge lies strictly past `x1`.
///
/// The left half of the cell-overlap test, solved by binary search instead of by
/// walking every column: `xs[r + 1] > x1 + 1e-9`. `xs` is ascending, so the count
/// of leading entries that are still at or below `x1` is exactly that index.
fn first_column_past(xs: &[f64], x1: f64) -> usize {
    xs[1..].partition_point(|v| *v <= x1 + 1e-9)
}

/// Last column whose left edge lies strictly before `x2`, or `None` if there is
/// no such column. The right half of the same overlap test.
fn last_column_before(xs: &[f64], x2: f64) -> Option<usize> {
    xs.partition_point(|v| *v < x2 - 1e-9).checked_sub(1)
}

/// Find empty rectangles in a stock sheet given placed cuts
/// Ported from CutWize's findEmptyRectangles JavaScript function
///
/// Coordinate compression plus a greedy tiling: the sheet is cut into a grid at
/// every cut boundary, the covered cells are marked, and the remaining cells are
/// merged into axis-aligned rectangles top-to-bottom, left-to-right. The tiling
/// is the product's definition of "waste" and "offcut", so any rewrite must
/// reproduce it exactly - see the differential test against
/// `find_empty_rectangles_reference`.
fn find_empty_rectangles(
    cuts: &[Rect],
    stock_width: f64,
    stock_height: f64,
    min_dimension: f64,
) -> Vec<Rect> {
    // Collect all x and y coordinates from cut boundaries (coordinate compression)
    // f64 isn't Hash/Eq, so use Vec + sort + dedup instead of HashSet.
    let mut xs: Vec<f64> = vec![0.0, stock_width];
    let mut ys: Vec<f64> = vec![0.0, stock_height];

    for cut in cuts {
        let x1 = cut.x.max(0.0).min(stock_width);
        let x2 = (cut.x + cut.width).max(0.0).min(stock_width);
        let y1 = cut.y.max(0.0).min(stock_height);
        let y2 = (cut.y + cut.height).max(0.0).min(stock_height);
        xs.push(x1);
        xs.push(x2);
        ys.push(y1);
        ys.push(y2);
    }

    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    let c = ys.len();
    let l = xs.len();

    if c <= 1 || l <= 1 {
        return Vec::new();
    }

    // Grid: c-1 rows, l-1 columns
    let mut occupied: Vec<Vec<bool>> = vec![vec![false; l - 1]; c - 1];

    // Normalize cut rectangles
    let normalized: Vec<NormRect> = cuts
        .iter()
        .map(|cut| NormRect {
            x1: cut.x.max(0.0).min(stock_width),
            y1: cut.y.max(0.0).min(stock_height),
            x2: (cut.x + cut.width).max(0.0).min(stock_width),
            y2: (cut.y + cut.height).max(0.0).min(stock_height),
        })
        .collect();

    // Mark occupied cells.
    //
    // A cell is occupied when a cut strictly overlaps its open interior. The
    // obvious way to decide that is one test per cell per cut, which is O(n^3)
    // and was the algorithm's whole scalability wall. Instead, for each band,
    // collect the column range every cut covering that band spans and resolve
    // them with a difference array: one pass per band, O(n^2) overall.
    let cols = l - 1;
    let mut diff = vec![0i32; cols + 1];
    for e in 0..c - 1 {
        let (band_top, band_bottom) = (ys[e], ys[e + 1]);
        if (band_bottom - band_top) <= 1e-9 {
            occupied[e].fill(true);
            continue;
        }
        diff.fill(0);
        for cut in &normalized {
            // The band must be strictly inside the cut's vertical span, with the
            // same slack the per-cell test used.
            if cut.y1 >= band_bottom - 1e-9 || cut.y2 <= band_top + 1e-9 {
                continue;
            }
            let lo = first_column_past(&xs, cut.x1);
            let Some(hi) = last_column_before(&xs, cut.x2) else {
                continue;
            };
            let (lo, hi) = (lo.min(cols), hi.min(cols - 1));
            if lo > hi {
                continue;
            }
            diff[lo] += 1;
            diff[hi + 1] -= 1;
        }
        let row = &mut occupied[e];
        let mut run = 0i32;
        for r in 0..cols {
            run += diff[r];
            // Zero-width cells are occupied outright: there is no open interior.
            row[r] = run > 0 || (xs[r + 1] - xs[r]) <= 1e-9;
        }
    }

    // Greedy tiling of remaining free space into axis-aligned rectangles
    let mut covered: Vec<Vec<bool>> = vec![vec![false; l - 1]; c - 1];
    let mut merged: Vec<Rect> = Vec::new();

    for e in 0..c - 1 {
        let mut t: i32 = -1;
        for n in 0..l {
            if n < l - 1 && !occupied[e][n] && !covered[e][n] {
                if t == -1 {
                    t = n as i32;
                }
            } else if t != -1 {
                let r_start = t as usize;
                let c_end = n - 1;

                // Try to extend downward
                let mut a = e;
                for tt in (e + 1)..(c - 1) {
                    let mut all_free = true;
                    for nn in r_start..=c_end {
                        if occupied[tt][nn] || covered[tt][nn] {
                            all_free = false;
                            break;
                        }
                    }
                    if !all_free {
                        break;
                    }
                    a = tt;
                }

                merged.push(Rect {
                    x: xs[r_start],
                    y: ys[e],
                    width: xs[c_end + 1] - xs[r_start],
                    height: ys[a + 1] - ys[e],
                });

                for row in &mut covered[e..=a] {
                    row[r_start..=c_end].fill(true);
                }
                t = -1;
            }
        }
    }

    // Filter by minimum dimension
    let mut result: Vec<Rect> = Vec::new();
    for rect in merged {
        if rect.width >= min_dimension && rect.height >= min_dimension {
            result.push(rect);
        }
    }

    result
}

/// The original O(n^3) occupancy build, kept as the oracle for the differential
/// test.
///
/// The tiling below it is the product's definition of waste and offcut, so the
/// optimisation is only allowed to change the cost, never the answer. Comparing
/// against a preserved copy is a stronger check than a hand-written expectation:
/// it covers every layout the generator can produce, including the degenerate
/// ones, without anyone having to reason about them.
#[cfg(test)]
fn find_empty_rectangles_reference(
    cuts: &[Rect],
    stock_width: f64,
    stock_height: f64,
    min_dimension: f64,
) -> Vec<Rect> {
    let mut xs: Vec<f64> = vec![0.0, stock_width];
    let mut ys: Vec<f64> = vec![0.0, stock_height];

    for cut in cuts {
        let x1 = cut.x.max(0.0).min(stock_width);
        let x2 = (cut.x + cut.width).max(0.0).min(stock_width);
        let y1 = cut.y.max(0.0).min(stock_height);
        let y2 = (cut.y + cut.height).max(0.0).min(stock_height);
        xs.push(x1);
        xs.push(x2);
        ys.push(y1);
        ys.push(y2);
    }

    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    let c = ys.len();
    let l = xs.len();

    if c <= 1 || l <= 1 {
        return Vec::new();
    }

    let mut occupied: Vec<Vec<bool>> = vec![vec![false; l - 1]; c - 1];

    let normalized: Vec<NormRect> = cuts
        .iter()
        .map(|cut| NormRect {
            x1: cut.x.max(0.0).min(stock_width),
            y1: cut.y.max(0.0).min(stock_height),
            x2: (cut.x + cut.width).max(0.0).min(stock_width),
            y2: (cut.y + cut.height).max(0.0).min(stock_height),
        })
        .collect();

    for e in 0..c - 1 {
        let t = ys[e];
        let n = ys[e + 1];
        if (n - t) <= 1e-9 {
            occupied[e].fill(true);
            continue;
        }
        for r in 0..l - 1 {
            let i = xs[r];
            let a = xs[r + 1];
            if (a - i) <= 1e-9 {
                occupied[e][r] = true;
                continue;
            }
            let mut s = false;
            for cut in &normalized {
                if cut.x1 < a - 1e-9 && cut.x2 > i + 1e-9 && cut.y1 < n - 1e-9 && cut.y2 > t + 1e-9
                {
                    s = true;
                    break;
                }
            }
            occupied[e][r] = s;
        }
    }

    let mut covered: Vec<Vec<bool>> = vec![vec![false; l - 1]; c - 1];
    let mut merged: Vec<Rect> = Vec::new();

    for e in 0..c - 1 {
        let mut t: i32 = -1;
        for n in 0..l {
            if n < l - 1 && !occupied[e][n] && !covered[e][n] {
                if t == -1 {
                    t = n as i32;
                }
            } else if t != -1 {
                let r_start = t as usize;
                let c_end = n - 1;

                let mut a = e;
                for tt in (e + 1)..(c - 1) {
                    let mut all_free = true;
                    for nn in r_start..=c_end {
                        if occupied[tt][nn] || covered[tt][nn] {
                            all_free = false;
                            break;
                        }
                    }
                    if !all_free {
                        break;
                    }
                    a = tt;
                }

                merged.push(Rect {
                    x: xs[r_start],
                    y: ys[e],
                    width: xs[c_end + 1] - xs[r_start],
                    height: ys[a + 1] - ys[e],
                });

                for row in &mut covered[e..=a] {
                    row[r_start..=c_end].fill(true);
                }
                t = -1;
            }
        }
    }

    let mut result: Vec<Rect> = Vec::new();
    for rect in merged {
        if rect.width >= min_dimension && rect.height >= min_dimension {
            result.push(rect);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Part, StockSheet};

    fn project(stock: Vec<StockSheet>, parts: Vec<Part>) -> Project {
        let mut p = Project::default();
        p.stock = stock;
        p.parts = parts;
        p.kerf = 0.0;
        p.min_offcut_size = 100.0;
        p
    }

    fn line<'a>(r: &'a CalculationResult, no: &str) -> &'a StockUsage {
        r.stock_usage.iter().find(|u| u.sheet_no == no).unwrap()
    }

    /// Invariants every result must satisfy
    fn assert_valid(project: &Project, r: &CalculationResult) {
        let placed_total: u32 = r.sheets.iter().map(|s| s.placed_cuts.len() as u32).sum();
        let placed_by_usage: u32 = r.part_usage.iter().map(|p| p.placed).sum();
        assert_eq!(placed_total, placed_by_usage);
        for s in &r.sheets {
            for (i, a) in s.placed_cuts.iter().enumerate() {
                assert!(a.x >= -EPS && a.y >= -EPS, "outside sheet");
                assert!(a.x + a.width <= s.sheet_width + EPS, "right edge");
                assert!(a.y + a.height <= s.sheet_height + EPS, "bottom edge");
                for b in &s.placed_cuts[i + 1..] {
                    let overlap = a.x < b.x + b.width - EPS
                        && b.x < a.x + a.width - EPS
                        && a.y < b.y + b.height - EPS
                        && b.y < a.y + a.height - EPS;
                    assert!(!overlap, "parts overlap on sheet {}", s.sheet_index);
                }
            }
        }
        for u in &r.stock_usage {
            assert_eq!(u.remaining, u.in_stock.saturating_sub(u.required));
            assert_eq!(u.shortfall, u.required.saturating_sub(u.in_stock));
        }
        for p in &r.part_usage {
            assert_eq!(p.placed + p.unplaced, p.required);
        }
        assert_eq!(
            r.summary.sheets_from_stock + r.summary.sheets_to_order,
            r.summary.sheets_needed
        );
        let _ = project;
    }

    #[test]
    fn every_part_placed_exactly_its_quantity() {
        let p = project(
            vec![StockSheet::new("S-001".into(), 2440.0, 1220.0, 10)],
            vec![
                Part::new("A".into(), 300.0, 200.0, 7),
                Part::new("B".into(), 200.0, 100.0, 11),
                Part::new("C".into(), 1200.0, 900.0, 3),
            ],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(r.summary.unplaced_units, 0);
        for pu in &r.part_usage {
            assert_eq!(pu.placed, pu.required, "{}", pu.label);
        }
    }

    #[test]
    fn required_and_remaining_sheets() {
        // 600x600 parts: one per 1000x1000 sheet, so 3 parts need 3 of the 5 sheets
        let p = project(
            vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, 5)],
            vec![Part::new("A".into(), 600.0, 600.0, 3)],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        let u = line(&r, "S-001");
        assert_eq!(
            (u.in_stock, u.required, u.remaining, u.shortfall),
            (5, 3, 2, 0)
        );
        assert_eq!(r.summary.sheets_needed, 3);
        assert_eq!(r.summary.sheets_to_order, 0);
        assert!(r.sheets.iter().all(|s| !s.from_order));
        assert_eq!(r.summary.stock_sheets_total, 5);
        assert_eq!(r.summary.stock_sheets_remaining, 2);
        assert_eq!(r.sheets[2].line_unit_no, 3);
    }

    #[test]
    fn totals_across_all_stock_lines() {
        // 600x600 parts only fit S-001, so S-002 stays untouched
        let p = project(
            vec![
                StockSheet::new("S-001".into(), 1000.0, 1000.0, 5),
                StockSheet::new("S-002".into(), 500.0, 500.0, 3),
            ],
            vec![Part::new("A".into(), 600.0, 600.0, 2)],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        let s = &r.summary;
        assert_eq!(s.stock_sheets_total, 8);
        assert_eq!(s.stock_sheets_remaining, 6); // 3 left of S-001 + all 3 of S-002
        assert!((s.stock_area_total - 5_750_000.0).abs() < 1e-6);
        assert!((s.stock_area_remaining - 3_750_000.0).abs() < 1e-6);
    }

    #[test]
    fn totals_ignore_invalid_lines_and_shortfall_never_goes_negative() {
        let p = project(
            vec![
                StockSheet::new("S-001".into(), 1000.0, 1000.0, 1),
                StockSheet::new("BAD".into(), 0.0, 500.0, 9),
            ],
            vec![Part::new("A".into(), 600.0, 600.0, 3)],
        );
        let r = calculate(&p);
        let s = &r.summary;
        assert_eq!(s.stock_sheets_total, 1);
        assert_eq!(s.stock_sheets_remaining, 0);
        assert_eq!(s.sheets_to_order, 2);
    }

    #[test]
    fn shortfall_when_demand_exceeds_stock() {
        let p = project(
            vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, 2)],
            vec![Part::new("A".into(), 600.0, 600.0, 3)],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        let u = line(&r, "S-001");
        assert_eq!(
            (u.in_stock, u.required, u.remaining, u.shortfall),
            (2, 3, 0, 1)
        );
        assert_eq!(r.summary.sheets_needed, 3);
        assert_eq!(r.summary.sheets_from_stock, 2);
        assert_eq!(r.summary.sheets_to_order, 1);
        assert_eq!(r.summary.unplaced_units, 0);
        assert!(r.sheets[2].from_order && !r.sheets[1].from_order);
    }

    #[test]
    fn no_extra_sheets_leaves_parts_unplaced() {
        let mut p = project(
            vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, 2)],
            vec![Part::new("A".into(), 600.0, 600.0, 3)],
        );
        p.allow_extra_sheets = false;
        let r = calculate(&p);
        assert_valid(&p, &r);
        let u = line(&r, "S-001");
        assert_eq!((u.required, u.remaining, u.shortfall), (2, 0, 0));
        assert_eq!(r.summary.sheets_needed, 2);
        assert_eq!(r.summary.unplaced_units, 1);
        assert_eq!(r.part_usage[0].reason, Some(UnplacedReason::NoStock));
    }

    #[test]
    fn oversized_part_is_reported_not_clamped() {
        let p = project(
            vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, 5)],
            vec![
                Part::new("Huge".into(), 3000.0, 500.0, 2),
                Part::new("Ok".into(), 400.0, 400.0, 1),
            ],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(r.part_usage[0].placed, 0);
        assert_eq!(r.part_usage[0].unplaced, 2);
        assert_eq!(r.part_usage[0].reason, Some(UnplacedReason::TooLarge));
        assert_eq!(r.part_usage[1].placed, 1);
        assert!(r
            .sheets
            .iter()
            .flat_map(|s| &s.placed_cuts)
            .all(|c| c.width <= 1000.0));
    }

    #[test]
    fn invalid_size_is_reported() {
        let p = project(
            vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, 5)],
            vec![Part::new("Zero".into(), 0.0, 500.0, 2)],
        );
        let r = calculate(&p);
        assert_eq!(r.part_usage[0].reason, Some(UnplacedReason::InvalidSize));
        assert_eq!(r.summary.sheets_needed, 0);
    }

    #[test]
    fn best_yield_uses_remnant_before_full_sheet() {
        let p = project(
            vec![
                StockSheet::new("S-001".into(), 2440.0, 1220.0, 5),
                StockSheet::new("R-014".into(), 700.0, 500.0, 1),
            ],
            vec![Part::new("A".into(), 600.0, 400.0, 1)],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(r.sheets[0].sheet_no, "R-014");
        assert_eq!(line(&r, "R-014").remaining, 0);
        assert_eq!(line(&r, "S-001").required, 0);
        assert_eq!(line(&r, "S-001").remaining, 5);
    }

    #[test]
    fn policies_pick_expected_line() {
        let stock = vec![
            StockSheet::new("BIG".into(), 2000.0, 1000.0, 3),
            StockSheet::new("SMALL".into(), 1000.0, 600.0, 3),
        ];
        let parts = vec![Part::new("A".into(), 500.0, 500.0, 1)];
        let mut p = project(stock, parts);
        p.sheet_policy = SheetPolicy::LargestFirst;
        assert_eq!(calculate(&p).sheets[0].sheet_no, "BIG");
        p.sheet_policy = SheetPolicy::SmallestFirst;
        assert_eq!(calculate(&p).sheets[0].sheet_no, "SMALL");
    }

    #[test]
    fn non_orderable_lines_are_not_used_for_extra_sheets() {
        let mut remnant = StockSheet::new("R-001".into(), 1000.0, 1000.0, 1);
        remnant.orderable = false;
        let p = project(vec![remnant], vec![Part::new("A".into(), 600.0, 600.0, 2)]);
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(r.summary.sheets_needed, 1);
        assert_eq!(r.summary.unplaced_units, 1);
        assert_eq!(line(&r, "R-001").shortfall, 0);
    }

    #[test]
    fn extra_sheets_come_from_orderable_line() {
        let mut remnant = StockSheet::new("R-001".into(), 1000.0, 1000.0, 1);
        remnant.orderable = false;
        let p = project(
            vec![remnant, StockSheet::new("S-001".into(), 2440.0, 1220.0, 0)],
            vec![Part::new("A".into(), 900.0, 900.0, 3)],
        );
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(line(&r, "R-001").required, 1);
        assert_eq!(line(&r, "S-001").shortfall, r.summary.sheets_to_order);
        assert_eq!(r.summary.unplaced_units, 0);
    }

    #[test]
    fn kerf_is_respected() {
        let parts = vec![Part::new("A".into(), 500.0, 100.0, 2)];
        let stock = vec![StockSheet::new("S-001".into(), 1000.0, 100.0, 5)];
        let mut p = project(stock, parts);
        p.kerf = 0.0;
        assert_eq!(calculate(&p).summary.sheets_needed, 1);
        p.kerf = 4.0;
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert_eq!(r.summary.sheets_needed, 2);
    }

    #[test]
    fn empty_stock_gives_unplaced_parts() {
        let p = project(vec![], vec![Part::new("A".into(), 100.0, 100.0, 2)]);
        let r = calculate(&p);
        assert_eq!(r.summary.sheets_needed, 0);
        assert_eq!(r.part_usage[0].reason, Some(UnplacedReason::TooLarge));
    }

    #[test]
    fn sample_project_packs_and_classifies_waste() {
        // Default is now fully empty; build a representative project instead
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 2440.0, 1220.0, 10)];
        p.parts = vec![
            Part::new("P1".into(), 1200.0, 900.0, 2),
            Part::new("P2".into(), 600.0, 300.0, 2),
        ];
        p.kerf = 4.0;
        p.min_offcut_size = 300.0;
        let r = calculate(&p);
        assert_valid(&p, &r);
        assert!(r.summary.waste_area > 0.0, "expected non-zero waste area");
    }

    #[test]
    fn empty_project_yields_empty_result() {
        let p = Project::default();
        let r = calculate(&p);
        assert_eq!(r.sheets.len(), 0);
        assert_eq!(r.summary.sheets_needed, 0);
        assert_eq!(r.summary.unplaced_units, 0);
        assert_eq!(r.summary.total_waste_percent, 0.0);
    }

    #[test]
    fn large_job_stays_valid() {
        // 1,500 parts across mixed sizes, limited stock, extras allowed
        let mut parts = Vec::new();
        for k in 0..30 {
            let w = 150.0 + (k as f64 * 37.0) % 700.0;
            let h = 120.0 + (k as f64 * 53.0) % 500.0;
            parts.push(Part::new(format!("P{}", k), w, h, 50));
        }
        let p = project(
            vec![
                StockSheet::new("S-001".into(), 2440.0, 1220.0, 8),
                StockSheet::new("S-002".into(), 3210.0, 2250.0, 2),
            ],
            parts,
        );
        let t = std::time::Instant::now();
        let r = calculate(&p);
        eprintln!(
            "large job: {} sheets, {} to order, {} ms",
            r.summary.sheets_needed,
            r.summary.sheets_to_order,
            t.elapsed().as_millis()
        );
        assert_valid(&p, &r);
        assert_eq!(r.summary.unplaced_units, 0);
        assert_eq!(
            r.summary.sheets_to_order,
            r.stock_usage.iter().map(|u| u.shortfall).sum::<u32>()
        );
    }

    #[test]
    fn test_find_empty_rectangles() {
        let cuts = vec![Rect {
            x: 100.0,
            y: 100.0,
            width: 200.0,
            height: 200.0,
        }];
        let empty = find_empty_rectangles(&cuts, 1000.0, 1000.0, 50.0);
        assert!(!empty.is_empty());
    }

    // ---- differential test: the optimisation may change the cost, not the answer

    /// Deterministic xorshift; a seed reproduces a failure exactly.
    fn rng(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    fn rng_f64(state: &mut u64, lo: f64, hi: f64) -> f64 {
        let unit = (rng(state) >> 11) as f64 / (1u64 << 53) as f64;
        lo + unit * (hi - lo)
    }

    /// Layouts that are legal, and layouts that are not.
    ///
    /// The degenerate cases are the point: zero-size cuts, cuts touching or
    /// crossing the sheet edge, cuts sharing an edge exactly, duplicates, and
    /// cuts that overlap each other. A packer never produces overlapping cuts,
    /// but `find_empty_rectangles` is a geometry function and must not care.
    fn adversarial_layout(seed: u64) -> (Vec<Rect>, f64, f64) {
        let mut st = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let w = rng_f64(&mut st, 100.0, 3000.0);
        let h = rng_f64(&mut st, 100.0, 3000.0);
        let count = (rng(&mut st) % 12) as usize;
        let mut cuts = Vec::with_capacity(count);
        for _ in 0..count {
            let x = rng_f64(&mut st, -50.0, w + 50.0);
            let y = rng_f64(&mut st, -50.0, h + 50.0);
            // Occasionally snap a coordinate onto the sheet edge or onto zero, to
            // hit the touching-and-straddling cases that plain noise never does.
            let x = match rng(&mut st) % 6 {
                0 => 0.0,
                1 => w,
                _ => x,
            };
            let y = match rng(&mut st) % 6 {
                0 => 0.0,
                1 => h,
                _ => y,
            };
            let cw = match rng(&mut st) % 8 {
                0 => 0.0, // zero width
                _ => rng_f64(&mut st, 0.0, w),
            };
            let ch = match rng(&mut st) % 8 {
                0 => 0.0,
                _ => rng_f64(&mut st, 0.0, h),
            };
            cuts.push(Rect {
                x,
                y,
                width: cw,
                height: ch,
            });
        }
        if count > 1 && rng(&mut st).is_multiple_of(4) {
            // A duplicate, so the dedup path is exercised too.
            cuts.push(cuts[0]);
        }
        (cuts, w, h)
    }

    #[test]
    fn the_optimised_scan_agrees_with_the_original_on_random_layouts() {
        for seed in 0..2_000u64 {
            let (cuts, w, h) = adversarial_layout(seed);
            let fast = find_empty_rectangles(&cuts, w, h, 0.5);
            let slow = find_empty_rectangles_reference(&cuts, w, h, 0.5);
            assert_eq!(
                fast,
                slow,
                "seed {} disagreed: {} cuts on {}x{}",
                seed,
                cuts.len(),
                w,
                h
            );
        }
    }

    #[test]
    fn the_optimised_scan_agrees_with_the_original_on_a_dense_shelf() {
        // The shape the packer actually produces: full shelves, kerf gaps, one
        // part size. Random layouts rarely cover this, and it is the case that
        // decides what users see.
        for seed in 0..200u64 {
            let mut st = seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1;
            let (w, h) = (2440.0, 1220.0);
            let kerf = [0.0, 3.0, 4.0][(rng(&mut st) % 3) as usize];
            let mut cuts = Vec::new();
            let mut y = 0.0;
            while y < h {
                let ph = 50.0 + rng_f64(&mut st, 0.0, 400.0);
                if y + ph > h {
                    break;
                }
                let mut x = 0.0;
                while x < w {
                    let pw = 50.0 + rng_f64(&mut st, 0.0, 700.0);
                    if x + pw > w {
                        break;
                    }
                    cuts.push(Rect {
                        x,
                        y,
                        width: pw,
                        height: ph,
                    });
                    x += pw + kerf;
                }
                y += ph + kerf;
            }
            let fast = find_empty_rectangles(&cuts, w, h, 0.5);
            let slow = find_empty_rectangles_reference(&cuts, w, h, 0.5);
            assert_eq!(fast, slow, "seed {} disagreed on a shelf layout", seed);
        }
    }

    /// Where the scan stops being usable. Not part of the gate - run it by hand
    /// after touching `find_empty_rectangles`:
    /// `cargo test --release benchmark_empty_rectangle_scan -- --ignored --nocapture`
    #[test]
    #[ignore = "timing probe, run by hand"]
    fn benchmark_empty_rectangle_scan() {
        let (w, h) = (2440.0, 1220.0);
        for (label, n, make) in [
            // Realistic: full shelves of ordinary parts. The old loop exits on the
            // first covering cut for most cells, so this is its good case.
            (
                "dense shelf",
                4_000usize,
                &(|i: usize| Rect {
                    x: (i % 40) as f64 * 60.0,
                    y: (i / 40) as f64 * 40.0,
                    width: 55.0,
                    height: 35.0,
                }) as &dyn Fn(usize) -> Rect,
            ),
            // Its bad case: many small cuts at all-distinct coordinates, so the
            // compressed grid really is (2n)^2 and most cells are free.
            (
                "scattered",
                1_000usize,
                &(|i: usize| {
                    let scatter =
                        |k: usize| ((k.wrapping_mul(2_654_435_761) % 100_003) as f64) / 100_003.0;
                    Rect {
                        x: scatter(i) * (2440.0 - 8.0),
                        y: scatter(i + 7919) * (1220.0 - 8.0),
                        width: 4.0,
                        height: 4.0,
                    }
                }) as &dyn Fn(usize) -> Rect,
            ),
        ] {
            let cuts: Vec<Rect> = (0..n).map(make).collect();

            let t = Instant::now();
            let fast = find_empty_rectangles(&cuts, w, h, 0.5);
            let fast_ms = t.elapsed().as_secs_f64() * 1000.0;

            let t = Instant::now();
            let slow = find_empty_rectangles_reference(&cuts, w, h, 0.5);
            let slow_ms = t.elapsed().as_secs_f64() * 1000.0;

            assert_eq!(fast.len(), slow.len(), "{} n={} disagreed", label, n);
            eprintln!(
                "{:<13} n={:>5}  new={:>9.2} ms  old={:>10.2} ms  speedup={:>8.1}x",
                label,
                n,
                fast_ms,
                slow_ms,
                slow_ms / fast_ms.max(0.000_001)
            );
        }
    }
}
