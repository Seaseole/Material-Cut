use crate::model::{CalculationResult, Project, SheetResult, UnitSystem};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

// ---------------------------------------------------------------- brand

const BRAND_CRIMSON: &str = "#C2223A";
const BRAND_CRIMSON_DEEP: &str = "#8F1024";
const BRAND_INK: &str = "#17181C";
const BRAND_SILVER: &str = "#ABADB5";
const BRAND_PORCELAIN: &str = "#F4F4F7";
const BRAND_STEEL: &str = "#7C8AA0";
const BRAND_GREEN: &str = "#1FA463";

/// The brand mark as inline SVG: two rotated rounded squares (silver + crimson).
fn brand_logo_svg(size: f64) -> String {
    let c = size / 2.0;
    let d = size * 0.42;
    let r = d * 0.16;
    let sw = (size * 0.045).max(1.0);
    let off = size * 0.10;
    let (gcx, rcx) = (c - off, c + off);
    format!(
        r#"<svg width="{s}" height="{s}" viewBox="0 0 {s} {s}" xmlns="http://www.w3.org/2000/svg"><rect x="{gx}" y="{gy}" width="{d}" height="{d}" rx="{r}" fill="none" stroke="{silver}" stroke-width="{sw}" transform="rotate(45 {gcx} {c})"/><rect x="{rx}" y="{ry}" width="{d}" height="{d}" rx="{r}" fill="none" stroke="{crimson}" stroke-width="{sw}" transform="rotate(45 {rcx} {c})"/></svg>"#,
        s = size,
        gx = gcx - d / 2.0,
        gy = c - d / 2.0,
        rx = rcx - d / 2.0,
        ry = c - d / 2.0,
        d = d,
        r = r,
        sw = sw,
        silver = BRAND_SILVER,
        crimson = BRAND_CRIMSON,
        gcx = gcx,
        rcx = rcx,
        c = c,
    )
}

fn hex_rgb(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0);
    (
        ((v >> 16) & 255) as f64 / 255.0,
        ((v >> 8) & 255) as f64 / 255.0,
        (v & 255) as f64 / 255.0,
    )
}

// ---------------------------------------------------------------- files

/// Write `contents` to `path` so that a crash never leaves a half-written file.
///
/// The rename is atomic for the directory entry, but it is only *durable* once the
/// bytes are on the platter. Without the `sync_all` below, a power cut between the
/// write and the flush can leave a correctly-named, truncated file - the worst
/// possible outcome, because it looks like a valid project.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);

    let write_err = |e: std::io::Error| {
        let _ = fs::remove_file(&tmp);
        format!("File write error: {}", e)
    };

    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        // Windows refuses to rename over a file that is still open, so close it first.
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();

    written.map_err(write_err)?;

    // On POSIX the rename is only durable once the directory entry itself is flushed.
    // Windows has no equivalent (and no way to open a directory for sync), so this is
    // deliberately unix-only rather than pretending the guarantee is the same.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Ok(handle) = fs::File::open(dir) {
            let _ = handle.sync_all();
        }
    }

    Ok(())
}

/// Path of the backup kept beside a project file: `project.hgb` -> `project.hgb.bak`.
fn backup_path(path: &Path) -> std::path::PathBuf {
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    std::path::PathBuf::from(bak)
}

/// Keep the previous good version of a project beside the new one.
///
/// Best effort on purpose: a backup that cannot be written (read-only folder, a file
/// locked by a backup agent) must never block the save the user actually asked for.
fn rotate_backup(path: &Path) {
    if !path.exists() {
        return;
    }
    let bak = backup_path(path);
    if let Err(e) = fs::copy(path, &bak) {
        tracing::warn!(
            "Could not write backup {} for {}: {}",
            bak.display(),
            path.display(),
            e
        );
    }
}

/// Save as a `.hgb` container. The optional calculated layout feeds the embedded
/// thumbnail and summary; pass `None` before the first calculation.
///
/// The previous version is kept as `<name>.bak` first, so one bad save is recoverable.
/// Exports go through `write_atomic` directly and deliberately leave no backup: a
/// `.bak` beside every generated CSV or SVG would be noise, not safety.
pub fn save_project(
    project: &Project,
    result: Option<&CalculationResult>,
    path: &Path,
) -> Result<(), String> {
    let mut to_save = project.clone();
    to_save.metadata.modified_at = chrono::Utc::now();
    let bytes = crate::hgb::encode(&to_save, result)?;
    rotate_backup(path);
    write_atomic(path, &bytes)
}

/// Result of opening a project file.
pub struct LoadedProject {
    pub project: Project,
    /// Older schema upgraded in memory (see `Project::migrate`)
    pub migrated: bool,
    /// The file was a plain-text `.ron` project from before the `.hgb` format.
    /// Saving it writes a new `.hgb`, never overwrites the `.ron`.
    pub legacy_ron: bool,
}

/// Open an `.hgb` project, or a legacy `.ron` text project.
pub fn load_project(path: &Path) -> Result<LoadedProject, String> {
    let bytes = fs::read(path).map_err(|e| format!("File read error: {}", e))?;
    if crate::hgb::is_hgb(&bytes) {
        let d = crate::hgb::decode(&bytes)?;
        return Ok(LoadedProject {
            project: d.project,
            migrated: d.migrated,
            legacy_ron: false,
        });
    }
    let text =
        String::from_utf8(bytes).map_err(|_| "Not a Material Cut project file".to_string())?;
    let mut project: Project =
        ron::de::from_str(&text).map_err(|e| format!("Deserialization error: {}", e))?;
    let migrated = project.migrate();
    project
        .validate()
        .map_err(|e| format!("This project file is not valid: {}", e))?;
    Ok(LoadedProject {
        project,
        migrated,
        legacy_ron: true,
    })
}

/// Read only the summary and thumbnail of an `.hgb` file (for the recent gallery).
pub fn load_preview(path: &Path) -> Result<crate::hgb::Preview, String> {
    let bytes = fs::read(path).map_err(|e| format!("File read error: {}", e))?;
    crate::hgb::decode_preview(&bytes)
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn fmt_area(area: f64, unit: UnitSystem) -> String {
    match unit {
        UnitSystem::Metric => format!("{:.2} m2", area / 1_000_000.0),
        UnitSystem::Imperial => format!("{:.2} ft2", area / 144.0),
    }
}

fn fmt_len(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v)
    } else {
        format!("{:.1}", v)
    }
}

// ---------------------------------------------------------------- CSV

pub fn export_cut_list_csv(result: &CalculationResult, path: &Path) -> Result<(), String> {
    let mut writer =
        csv::Writer::from_path(path).map_err(|e| format!("CSV writer error: {}", e))?;
    writer
        .write_record([
            "Sheet",
            "Sheet No",
            "Stock Unit",
            "To Order",
            "Part Label",
            "X",
            "Y",
            "Width",
            "Length",
            "Area",
        ])
        .map_err(|e| format!("CSV header error: {}", e))?;
    for sheet in &result.sheets {
        for cut in &sheet.placed_cuts {
            writer
                .write_record(&[
                    (sheet.sheet_index + 1).to_string(),
                    sheet.sheet_no.clone(),
                    sheet.line_unit_no.to_string(),
                    if sheet.from_order { "yes" } else { "no" }.to_string(),
                    cut.label.clone(),
                    format!("{:.2}", cut.x),
                    format!("{:.2}", cut.y),
                    format!("{:.2}", cut.width),
                    format!("{:.2}", cut.height),
                    format!("{:.2}", cut.width * cut.height),
                ])
                .map_err(|e| format!("CSV write error: {}", e))?;
        }
    }
    writer
        .flush()
        .map_err(|e| format!("CSV flush error: {}", e))?;
    Ok(())
}

pub fn export_stock_summary_csv(result: &CalculationResult, path: &Path) -> Result<(), String> {
    let mut writer =
        csv::Writer::from_path(path).map_err(|e| format!("CSV writer error: {}", e))?;
    writer
        .write_record([
            "Sheet No",
            "Width",
            "Length",
            "In Stock",
            "Required",
            "Remaining",
            "To Order",
            "Yield %",
        ])
        .map_err(|e| format!("CSV header error: {}", e))?;
    for u in &result.stock_usage {
        writer
            .write_record(&[
                u.sheet_no.clone(),
                format!("{:.2}", u.width),
                format!("{:.2}", u.height),
                u.in_stock.to_string(),
                u.required.to_string(),
                u.remaining.to_string(),
                u.shortfall.to_string(),
                format!("{:.1}", u.yield_percent()),
            ])
            .map_err(|e| format!("CSV write error: {}", e))?;
    }
    let sm = &result.summary;
    writer
        .write_record(&[
            "TOTAL".to_string(),
            String::new(),
            String::new(),
            sm.stock_sheets_total.to_string(),
            result
                .stock_usage
                .iter()
                .map(|u| u.required)
                .sum::<u32>()
                .to_string(),
            sm.stock_sheets_remaining.to_string(),
            sm.sheets_to_order.to_string(),
            String::new(),
        ])
        .map_err(|e| format!("CSV write error: {}", e))?;
    writer
        .flush()
        .map_err(|e| format!("CSV flush error: {}", e))?;
    Ok(())
}

// ---------------------------------------------------------------- SVG

pub fn export_layout_svg(
    result: &CalculationResult,
    unit: &str,
    path: &Path,
) -> Result<(), String> {
    // The same eight plot colours the canvas draws, read from the token module,
    // so a printed layout and an on-screen layout cannot disagree about which
    // part is which. This array used to be a second copy here and a third in the
    // PDF engine, which is exactly how a brand colour drifts.
    let colors = crate::theme::canvas::PART_PALETTE;
    let max_w = result
        .sheets
        .iter()
        .map(|s| s.sheet_width)
        .fold(1.0f64, f64::max);
    let base = (max_w / 120.0).max(10.0);
    let margin_l = base * 6.0;
    let top_h = base * 5.4;
    let gap = base * 2.0;
    let total_w = margin_l + max_w + base;
    let total_h: f64 = result
        .sheets
        .iter()
        .map(|s| top_h + s.sheet_height + gap)
        .sum::<f64>()
        .max(1.0);
    let dim_stroke = base * 0.1;
    let dim_color = "#333333";
    let mut svg = String::new();
    svg.push_str(&format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}">"#,
        total_w, total_h, total_w, total_h
    ));
    svg.push_str("<!-- HighBlossom PTY (Ltd) - Material Cut Optimizer -->");
    svg.push_str(&format!(
        r##"<defs><marker id="arrow" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="8" markerHeight="8" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{}"/></marker></defs>"##,
        dim_color
    ));
    let dim_line = |x1: f64, y1: f64, x2: f64, y2: f64| -> String {
        format!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{}" marker-start="url(#arrow)" marker-end="url(#arrow)"/>"#,
            x1, y1, x2, y2, dim_color, dim_stroke
        )
    };
    let ext_line = |x1: f64, y1: f64, x2: f64, y2: f64| -> String {
        format!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{}"/>"#,
            x1,
            y1,
            x2,
            y2,
            dim_color,
            dim_stroke * 0.7
        )
    };
    let mut y_off = 0.0;
    for sheet in &result.sheets {
        let (sw, sh) = (sheet.sheet_width, sheet.sheet_height);
        svg.push_str(&format!(
            r#"<g id="sheet-{}" transform="translate(0,{})">"#,
            sheet.sheet_index + 1,
            y_off
        ));
        let order_note = if sheet.from_order { " - TO ORDER" } else { "" };
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" font-weight="bold" fill="black">Sheet #{} - {} #{} ({} x {} {}){}</text>"#,
            margin_l,
            base * 1.5,
            base * 1.3,
            sheet.sheet_index + 1,
            esc(&sheet.sheet_no),
            sheet.line_unit_no,
            fmt_len(sw),
            fmt_len(sh),
            esc(unit),
            order_note
        ));
        svg.push_str(&format!(
            r#"<g transform="translate({},{})">"#,
            margin_l, top_h
        ));
        svg.push_str(&ext_line(0.0, -base * 0.4, 0.0, -base * 2.4));
        svg.push_str(&ext_line(sw, -base * 0.4, sw, -base * 2.4));
        svg.push_str(&dim_line(0.0, -base * 2.0, sw, -base * 2.0));
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" text-anchor="middle" fill="{}">{} {}</text>"#,
            sw / 2.0, -base * 2.3, base * 0.95, dim_color, fmt_len(sw), esc(unit)
        ));
        svg.push_str(&ext_line(-base * 0.4, 0.0, -base * 2.4, 0.0));
        svg.push_str(&ext_line(-base * 0.4, sh, -base * 2.4, sh));
        svg.push_str(&dim_line(-base * 2.0, 0.0, -base * 2.0, sh));
        svg.push_str(&format!(
            r#"<text transform="translate({},{}) rotate(-90)" font-family="Arial" font-size="{}" text-anchor="middle" fill="{}">{} {}</text>"#,
            -base * 2.5, sh / 2.0, base * 0.95, dim_color, fmt_len(sh), esc(unit)
        ));
        svg.push_str(&format!(
            r#"<rect x="0" y="0" width="{}" height="{}" fill="none" stroke="black" stroke-width="{}"/>"#,
            sw, sh, base * 0.15
        ));
        let fs = base * 0.8;
        for cut in &sheet.placed_cuts {
            let color = colors[cut.color_index % colors.len()];
            svg.push_str(&format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="black" stroke-width="{}"/>"#,
                cut.x, cut.y, cut.width, cut.height, color, base * 0.08
            ));
            let halo = format!(
                r#"stroke="{}" stroke-width="{}" paint-order="stroke" stroke-linejoin="round""#,
                color,
                base * 0.35
            );
            if cut.width >= base * 14.0 && cut.height >= base * 9.0 {
                svg.push_str(&format!(
                    r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" text-anchor="middle" fill="black">{}</text>"#,
                    cut.x + cut.width / 2.0,
                    cut.y + cut.height / 2.0 + base * 0.35,
                    base,
                    esc(&cut.label)
                ));
                let wy = cut.y + base * 1.3;
                svg.push_str(&dim_line(
                    cut.x + base * 1.8,
                    wy,
                    cut.x + cut.width - base * 0.6,
                    wy,
                ));
                svg.push_str(&format!(
                    r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" text-anchor="middle" fill="{}" {}>{}</text>"#,
                    cut.x + (cut.width + base * 1.2) / 2.0, wy + fs * 0.33, fs, dim_color, halo,
                    fmt_len(cut.width)
                ));
                let hx = cut.x + base * 1.3;
                svg.push_str(&dim_line(
                    hx,
                    cut.y + base * 2.6,
                    hx,
                    cut.y + cut.height - base * 0.6,
                ));
                svg.push_str(&format!(
                    r#"<text transform="translate({},{}) rotate(-90)" font-family="Arial" font-size="{}" text-anchor="middle" fill="{}" {}>{}</text>"#,
                    hx + fs * 0.33, cut.y + (cut.height + base * 2.0) / 2.0, fs, dim_color, halo,
                    fmt_len(cut.height)
                ));
            } else {
                svg.push_str(&format!(
                    r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="black">{}</text>"#,
                    cut.x + base * 0.4, cut.y + base * 1.4, base, esc(&cut.label)
                ));
                svg.push_str(&format!(
                    r#"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="black">{} x {}</text>"#,
                    cut.x + base * 0.4, cut.y + base * 2.5, fs, fmt_len(cut.width), fmt_len(cut.height)
                ));
            }
        }
        for rect in &sheet.waste_rects {
            svg.push_str(&format!(
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#e0e0e0" stroke="#999999" stroke-width="{}" stroke-dasharray="{},{}"/>"##,
                rect.x, rect.y, rect.width, rect.height, base * 0.08, base * 0.4, base * 0.2
            ));
            if rect.width >= base * 5.0 && rect.height >= base * 1.8 {
                svg.push_str(&format!(
                    r##"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="#666666">WASTE</text>"##,
                    rect.x + base * 0.4, rect.y + base * 1.2, fs
                ));
            }
            if rect.width >= base * 8.0 && rect.height >= base * 3.2 {
                svg.push_str(&format!(
                    r##"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="#666666">{} x {}</text>"##,
                    rect.x + base * 0.4, rect.y + base * 2.2, fs, fmt_len(rect.width), fmt_len(rect.height)
                ));
            }
        }
        for rect in &sheet.offcut_rects {
            svg.push_str(&format!(
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#ccffcc" stroke="#00aa00" stroke-width="{}"/>"##,
                rect.x, rect.y, rect.width, rect.height, base * 0.08
            ));
            if rect.width >= base * 5.0 && rect.height >= base * 1.8 {
                svg.push_str(&format!(
                    r##"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="#006600">OFFCUT</text>"##,
                    rect.x + base * 0.4, rect.y + base * 1.2, fs
                ));
            }
            if rect.width >= base * 8.0 && rect.height >= base * 3.2 {
                svg.push_str(&format!(
                    r##"<text x="{}" y="{}" font-family="Arial" font-size="{}" fill="#006600">{} x {}</text>"##,
                    rect.x + base * 0.4, rect.y + base * 2.2, fs, fmt_len(rect.width), fmt_len(rect.height)
                ));
            }
        }
        svg.push_str("</g></g>");
        y_off += top_h + sh + gap;
    }
    svg.push_str("</svg>");
    write_atomic(path, svg.as_bytes())
}

// ---------------------------------------------------------------- HTML

pub fn export_report_html(
    result: &CalculationResult,
    project: &Project,
    path: &Path,
) -> Result<(), String> {
    let unit = project.unit_system;
    let u = unit.label();
    let mut html = String::new();
    html.push_str("<!DOCTYPE html>\n<html>\n<head>\n");
    html.push_str("<meta charset=\"UTF-8\">\n");
    html.push_str("<title>HighBlossom PTY (Ltd) - Cut Report</title>\n");
    html.push_str("<style>\n");
    html.push_str("body { font-family: Arial, sans-serif; margin: 24px; color: #17181C; }\n");
    html.push_str(
        ".brand { display: flex; align-items: center; gap: 14px; margin-bottom: 18px; }\n",
    );
    html.push_str(".brand-name { font-weight: 700; letter-spacing: 4px; font-size: 20px; }\n");
    html.push_str(".brand-sub { color: #7C8AA0; font-size: 12px; letter-spacing: 1px; }\n");
    html.push_str("h1 { color: #17181C; font-size: 22px; }\n");
    html.push_str("h2 { color: #8F1024; font-size: 16px; }\n");
    html.push_str("table { border-collapse: collapse; width: 100%; margin-bottom: 20px; }\n");
    html.push_str("th, td { border: 1px solid #D9DAE1; padding: 8px; text-align: left; }\n");
    html.push_str("th { background-color: #C2223A; color: #fff; }\n");
    html.push_str(".summary { background-color: #F4F4F7; border-left: 4px solid #C2223A; padding: 15px; border-radius: 5px; }\n");
    html.push_str(".sheet { margin-bottom: 30px; border: 1px solid #D9DAE1; padding: 15px; border-radius: 5px; }\n");
    html.push_str(".warn { color: #C2223A; font-weight: bold; }\n");
    html.push_str(".low { background-color: #FFF4D6; }\n");
    html.push_str(".short { background-color: #FBE9EC; }\n");
    html.push_str("</style>\n</head>\n<body>\n");
    html.push_str(&format!(
        "<div class=\"brand\">{}<div><div class=\"brand-name\">HighBlossom PTY (Ltd)</div><div class=\"brand-sub\">MATERIAL CUT &middot; GLASS CUTTING OPTIMIZER</div></div></div>\n",
        brand_logo_svg(52.0)
    ));
    html.push_str("<h1>Cut Optimization Report</h1>\n");
    html.push_str(&format!(
        "<p class=\"brand-sub\">Generated {}</p>\n",
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
    ));

    html.push_str("<h2>Project Settings</h2>\n<ul>\n");
    html.push_str(&format!("<li>Unit System: {:?}</li>\n", unit));
    html.push_str(&format!("<li>Kerf: {:.1} {}</li>\n", project.kerf, u));
    html.push_str(&format!(
        "<li>Min Offcut Size: {:.1} {}</li>\n",
        project.min_offcut_size, u
    ));
    html.push_str(&format!(
        "<li>Sheet choice: {} | Extra sheets allowed: {}</li>\n",
        project.sheet_policy.label(),
        if project.allow_extra_sheets {
            "yes"
        } else {
            "no"
        }
    ));
    html.push_str("</ul>\n");

    html.push_str("<h2>Summary</h2>\n<div class=\"summary\">\n<table>\n");
    html.push_str("<tr><th>Metric</th><th>Value</th></tr>\n");
    html.push_str(&format!(
        "<tr><td>Sheets Needed</td><td>{}</td></tr>\n",
        result.summary.sheets_needed
    ));
    html.push_str(&format!(
        "<tr><td>From Stock</td><td>{}</td></tr>\n",
        result.summary.sheets_from_stock
    ));
    html.push_str(&format!(
        "<tr><td>To Order</td><td>{}</td></tr>\n",
        result.summary.sheets_to_order
    ));
    html.push_str(&format!(
        "<tr><td>Sheets In Stock (all)</td><td>{} ({})</td></tr>\n",
        result.summary.stock_sheets_total,
        fmt_area(result.summary.stock_area_total, unit)
    ));
    html.push_str(&format!(
        "<tr><td>Sheets Remaining (all)</td><td>{} ({})</td></tr>\n",
        result.summary.stock_sheets_remaining,
        fmt_area(result.summary.stock_area_remaining, unit)
    ));
    html.push_str(&format!(
        "<tr><td>Unplaced Pieces</td><td>{}</td></tr>\n",
        result.summary.unplaced_units
    ));
    html.push_str(&format!(
        "<tr><td>Total Waste</td><td>{:.1}%</td></tr>\n",
        result.summary.total_waste_percent
    ));
    html.push_str(&format!(
        "<tr><td>Used Area</td><td>{}</td></tr>\n",
        fmt_area(result.summary.used_area, unit)
    ));
    html.push_str(&format!(
        "<tr><td>Waste Area</td><td>{}</td></tr>\n",
        fmt_area(result.summary.waste_area, unit)
    ));
    html.push_str(&format!(
        "<tr><td>Reusable Offcut</td><td>{}</td></tr>\n",
        fmt_area(result.summary.offcut_area, unit)
    ));
    html.push_str(&format!(
        "<tr><td>Calculation Time</td><td>{} ms</td></tr>\n",
        result.calculation_time_ms
    ));
    html.push_str("</table>\n</div>\n");

    html.push_str("<h2>Stock Usage</h2>\n<table>\n");
    html.push_str(&format!(
        "<tr><th>Sheet No</th><th>Size ({})</th><th>In Stock</th><th>Required</th><th>Remaining</th><th>To Order</th><th>Yield</th></tr>\n",
        u
    ));
    for line in &result.stock_usage {
        let class = if line.shortfall > 0 {
            " class=\"short\""
        } else if line.in_stock > 0 && line.remaining == 0 {
            " class=\"low\""
        } else {
            ""
        };
        html.push_str(&format!(
            "<tr{}><td>{}</td><td>{:.1} x {:.1}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{:.1}%</td></tr>\n",
            class, esc(&line.sheet_no), line.width, line.height,
            line.in_stock, line.required, line.remaining, line.shortfall, line.yield_percent()
        ));
    }
    let total_required: u32 = result.stock_usage.iter().map(|l| l.required).sum();
    let total_used: f64 = result.stock_usage.iter().map(|l| l.used_area).sum();
    let total_sheet_area: f64 = result.stock_usage.iter().map(|l| l.sheet_area).sum();
    html.push_str(&format!(
        "<tr><th>Total</th><th></th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr>\n",
        result.summary.stock_sheets_total,
        total_required,
        result.summary.stock_sheets_remaining,
        result.summary.sheets_to_order,
        if total_sheet_area > 0.0 {
            format!("{:.1}%", 100.0 * total_used / total_sheet_area)
        } else {
            "-".to_string()
        }
    ));
    html.push_str("</table>\n");

    html.push_str("<h2>Parts</h2>\n<table>\n");
    html.push_str(
        "<tr><th>Part</th><th>Required</th><th>Placed</th><th>Unplaced</th><th>Reason</th></tr>\n",
    );
    for p in &result.part_usage {
        html.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"warn\">{}</td></tr>\n",
            esc(&p.label),
            p.required,
            p.placed,
            p.unplaced,
            if p.unplaced > 0 {
                p.reason.map(|r| r.label()).unwrap_or("")
            } else {
                ""
            }
        ));
    }
    html.push_str("</table>\n");

    html.push_str("<h2>Sheet Details</h2>\n");
    for sheet in &result.sheets {
        html.push_str("<div class=\"sheet\">\n");
        html.push_str(&format!(
            "<h3>Sheet #{} - {} #{} ({:.1} x {:.1} {}){}</h3>\n",
            sheet.sheet_index + 1,
            esc(&sheet.sheet_no),
            sheet.line_unit_no,
            sheet.sheet_width,
            sheet.sheet_height,
            u,
            if sheet.from_order {
                " <span class=\"warn\">TO ORDER</span>"
            } else {
                ""
            }
        ));
        html.push_str("<table>\n");
        html.push_str("<tr><th>Part Label</th><th>X</th><th>Y</th><th>Width</th><th>Length</th><th>Area</th></tr>\n");
        for cut in &sheet.placed_cuts {
            html.push_str(&format!(
                "<tr><td>{}</td><td>{:.1}</td><td>{:.1}</td><td>{:.1}</td><td>{:.1}</td><td>{:.1}</td></tr>\n",
                esc(&cut.label), cut.x, cut.y, cut.width, cut.height, cut.width * cut.height
            ));
        }
        html.push_str("</table>\n");
        html.push_str(&format!(
            "<p>Used: {} | Waste: {} | Offcut: {}</p>\n",
            fmt_area(sheet.used_area, unit),
            fmt_area(sheet.waste_area, unit),
            fmt_area(sheet.offcut_area, unit)
        ));
        html.push_str("</div>\n");
    }
    html.push_str("</body>\n</html>\n");
    write_atomic(path, html.as_bytes())
}

// ---------------------------------------------------------------- PDF

const PW: f64 = 210.0;
const PH: f64 = 297.0;
const ML: f64 = 16.0;
const MR: f64 = 16.0;

/// printpdf 0.7 measures in `Mm(f32)`; layout math here stays in f64.
fn mm(v: f64) -> printpdf::Mm {
    printpdf::Mm(v as f32)
}

struct Pdf {
    doc: printpdf::PdfDocumentReference,
    page: printpdf::PdfPageIndex,
    layer: printpdf::PdfLayerIndex,
    font: printpdf::IndirectFontRef,
    bold: printpdf::IndirectFontRef,
    y: f64,
}

fn pdf_fit(text: &str, max_mm: f64, size: f64) -> String {
    let cw = size * 0.176;
    let max = (max_mm / cw).floor().max(1.0) as usize;
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max.saturating_sub(3)).collect();
        s.push_str("...");
        s
    }
}

impl Pdf {
    fn new(title: &str) -> Result<Self, String> {
        let (doc, page, layer) = printpdf::PdfDocument::new(title, mm(PW), mm(PH), "Layer 1");
        let font = doc
            .add_builtin_font(printpdf::BuiltinFont::Helvetica)
            .map_err(|e| format!("PDF font error: {}", e))?;
        let bold = doc
            .add_builtin_font(printpdf::BuiltinFont::HelveticaBold)
            .map_err(|e| format!("PDF font error: {}", e))?;
        let mut p = Self {
            doc,
            page,
            layer,
            font,
            bold,
            y: 16.0,
        };
        p.header();
        Ok(p)
    }

    fn with_layer(&mut self, f: impl FnOnce(&printpdf::PdfLayerReference)) {
        let pg = self.doc.get_page(self.page);
        let layer = pg.get_layer(self.layer);
        f(&layer);
    }

    fn rgb(c: (f64, f64, f64)) -> printpdf::Color {
        printpdf::Color::Rgb(printpdf::Rgb::new(c.0 as f32, c.1 as f32, c.2 as f32, None))
    }

    fn text(&mut self, x: f64, size: f64, bold: bool, color: (f64, f64, f64), s: &str) {
        let y = self.y;
        let font = if bold {
            self.bold.clone()
        } else {
            self.font.clone()
        };
        self.with_layer(|l| {
            l.set_fill_color(Self::rgb(color));
            l.use_text(s, size as f32, mm(x), mm(PH - y), &font);
        });
    }

    fn rect_fill(&mut self, x: f64, y: f64, w: f64, h: f64, color: (f64, f64, f64)) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.with_layer(|l| {
            l.set_fill_color(Self::rgb(color));
            l.add_polygon(printpdf::Polygon {
                rings: vec![vec![
                    (printpdf::Point::new(mm(x), mm(PH - y - h)), false),
                    (printpdf::Point::new(mm(x + w), mm(PH - y - h)), false),
                    (printpdf::Point::new(mm(x + w), mm(PH - y)), false),
                    (printpdf::Point::new(mm(x), mm(PH - y)), false),
                ]],
                ..Default::default()
            });
        });
    }

    fn rect_stroke(&mut self, x: f64, y: f64, w: f64, h: f64, color: (f64, f64, f64), th: f64) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.with_layer(|l| {
            l.set_outline_color(Self::rgb(color));
            l.set_outline_thickness(th as f32);
            l.add_line(printpdf::Line {
                points: vec![
                    (printpdf::Point::new(mm(x), mm(PH - y)), false),
                    (printpdf::Point::new(mm(x + w), mm(PH - y)), false),
                    (printpdf::Point::new(mm(x + w), mm(PH - y - h)), false),
                    (printpdf::Point::new(mm(x), mm(PH - y - h)), false),
                ],
                is_closed: true,
            });
        });
    }

    // ---- dimension helpers (all coords top-down mm, y grows downward) ----

    /// Thin straight segment.
    fn seg(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: (f64, f64, f64), th: f64) {
        self.with_layer(|l| {
            l.set_outline_color(Self::rgb(color));
            l.set_outline_thickness(th as f32);
            l.add_line(printpdf::Line {
                points: vec![
                    (printpdf::Point::new(mm(x1), mm(PH - y1)), false),
                    (printpdf::Point::new(mm(x2), mm(PH - y2)), false),
                ],
                is_closed: false,
            });
        });
    }

    /// Filled arrowhead at `tip`; (dx,dy) is the unit direction the arrow points.
    fn arrow_head(&mut self, tx: f64, ty: f64, dx: f64, dy: f64, color: (f64, f64, f64)) {
        let (bl, bw) = (1.6f64, 0.7f64);
        let bx = tx - dx * bl;
        let by = ty - dy * bl;
        let (px, py) = (-dy * bw, dx * bw);
        self.with_layer(|l| {
            l.set_fill_color(Self::rgb(color));
            l.add_polygon(printpdf::Polygon {
                rings: vec![vec![
                    (printpdf::Point::new(mm(tx), mm(PH - ty)), false),
                    (printpdf::Point::new(mm(bx + px), mm(PH - (by + py))), false),
                    (printpdf::Point::new(mm(bx - px), mm(PH - (by - py))), false),
                ]],
                ..Default::default()
            });
        });
    }

    /// Dimension line with arrowheads at both ends.
    fn dim(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: (f64, f64, f64)) {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.5 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        self.seg(x1, y1, x2, y2, color, 0.18);
        self.arrow_head(x1, y1, -ux, -uy, color);
        self.arrow_head(x2, y2, ux, uy, color);
    }

    /// Rough text width estimate (mm) — same char-width factor as `pdf_fit`.
    fn est_w(s: &str, size: f64) -> f64 {
        s.chars().count() as f64 * size * 0.176
    }

    /// `self.text` at an explicit baseline y (top-down mm) instead of `self.y`.
    fn text_at(&mut self, x: f64, y: f64, size: f64, bold: bool, color: (f64, f64, f64), s: &str) {
        self.y = y;
        self.text(x, size, bold, color, s);
    }

    /// Horizontally centered text; `cx` is the center x, `y` the baseline.
    fn text_centered(
        &mut self,
        cx: f64,
        y: f64,
        size: f64,
        bold: bool,
        color: (f64, f64, f64),
        s: &str,
    ) {
        let w = Self::est_w(s, size);
        self.text_at(cx - w / 2.0, y, size, bold, color, s);
    }

    /// Vertical text reading bottom-to-top. (x, y) is the bottom end of the
    /// baseline in top-down mm; glyphs extend to the left of `x`.
    fn text_v(&mut self, x: f64, y: f64, size: f64, bold: bool, color: (f64, f64, f64), s: &str) {
        let font = if bold {
            self.bold.clone()
        } else {
            self.font.clone()
        };
        self.with_layer(|l| {
            l.set_fill_color(Self::rgb(color));
            l.begin_text_section();
            l.set_font(&font, size as f32);
            l.set_text_matrix(printpdf::TextMatrix::TranslateRotate(
                mm(x).into_pt(),
                mm(PH - y).into_pt(),
                90.0,
            ));
            l.write_text(s, &font);
            l.end_text_section();
        });
    }

    fn header(&mut self) {
        let crimson = hex_rgb(BRAND_CRIMSON);
        let silver = hex_rgb(BRAND_SILVER);
        let steel = hex_rgb(BRAND_STEEL);
        // Brand mark: two small diamonds
        let (cx, cy) = (ML + 5.0, 20.0);
        for (off, col) in [(-1.6, silver), (1.6, crimson)] {
            let c = cx + off;
            let r = 4.2;
            self.with_layer(|l| {
                l.set_outline_color(Self::rgb(col));
                l.set_outline_thickness(0.9);
                l.add_line(printpdf::Line {
                    points: vec![
                        (printpdf::Point::new(mm(c), mm(PH - (cy - r))), false),
                        (printpdf::Point::new(mm(c + r), mm(PH - cy)), false),
                        (printpdf::Point::new(mm(c), mm(PH - (cy + r))), false),
                        (printpdf::Point::new(mm(c - r), mm(PH - cy)), false),
                    ],
                    is_closed: true,
                });
            });
        }
        self.y = 21.0;
        self.text(ML + 13.0, 13.0, true, crimson, "HighBlossom PTY (Ltd)");
        self.y = 26.0;
        self.text(
            ML + 13.0,
            7.5,
            false,
            steel,
            "MATERIAL CUT - GLASS CUTTING OPTIMIZER",
        );
        self.rect_fill(ML, 29.0, PW - ML - MR, 0.5, silver);
        self.y = 36.0;
    }

    fn ensure(&mut self, h: f64) {
        if self.y + h > PH - 16.0 {
            let (p, l) = self.doc.add_page(mm(PW), mm(PH), "Layer 1");
            self.page = p;
            self.layer = l;
            self.y = 16.0;
            self.header();
        }
    }

    fn heading(&mut self, s: &str) {
        self.ensure(14.0);
        self.text(ML, 12.0, true, hex_rgb(BRAND_CRIMSON_DEEP), s);
        self.y += 7.0;
    }

    fn table(
        &mut self,
        headers: &[&str],
        widths: &[f64],
        rows: &[Vec<String>],
        red_col: Option<usize>,
    ) {
        let row_h = 6.0;
        let total_w: f64 = widths.iter().sum();
        let ink = hex_rgb(BRAND_INK);
        let crimson = hex_rgb(BRAND_CRIMSON);
        let porcelain = hex_rgb(BRAND_PORCELAIN);
        let white = (1.0, 1.0, 1.0);
        self.ensure(row_h * 2.0);
        // header
        self.rect_fill(ML, self.y - 4.2, total_w, row_h, crimson);
        let mut x = ML;
        for (h, w) in headers.iter().zip(widths.iter()) {
            self.text(x + 1.5, 8.5, true, white, &pdf_fit(h, w - 3.0, 8.5));
            x += w;
        }
        self.y += row_h;
        for (ri, row) in rows.iter().enumerate() {
            self.ensure(row_h + 2.0);
            if ri % 2 == 0 {
                self.rect_fill(ML, self.y - 4.2, total_w, row_h, porcelain);
            }
            let mut x = ML;
            for (ci, (cell, w)) in row.iter().zip(widths.iter()).enumerate() {
                let red = red_col == Some(ci) && cell != "0" && !cell.is_empty();
                self.text(
                    x + 1.5,
                    8.5,
                    red,
                    if red { crimson } else { ink },
                    &pdf_fit(cell, w - 3.0, 8.5),
                );
                x += w;
            }
            self.y += row_h;
        }
        self.y += 5.0;
    }

    fn sheet(&mut self, sheet: &SheetResult, unit: &str) {
        let avail_w = PW - ML - MR;
        let max_h = 110.0;
        let scale = (avail_w / sheet.sheet_width).min(max_h / sheet.sheet_height);
        let dw = sheet.sheet_width * scale;
        let dh = sheet.sheet_height * scale;
        self.ensure(dh + 34.0);
        let ink = hex_rgb(BRAND_INK);
        let steel = hex_rgb(BRAND_STEEL);
        let crimson = hex_rgb(BRAND_CRIMSON);
        let green = hex_rgb(BRAND_GREEN);
        let order = if sheet.from_order {
            "  -  TO ORDER"
        } else {
            ""
        };
        self.text(
            ML,
            10.0,
            true,
            ink,
            &format!(
                "Sheet #{} - {} #{} ({} x {} {}){}",
                sheet.sheet_index + 1,
                sheet.sheet_no,
                sheet.line_unit_no,
                fmt_len(sheet.sheet_width),
                fmt_len(sheet.sheet_height),
                unit,
                order
            ),
        );
        self.y += 5.0;
        // Leave ~10mm above the sheet for the width dimension line.
        let (ox, oy) = (ML, self.y + 10.0);
        let colors = [
            "#CBBEEB", "#FFDFBA", "#FFFFBA", "#C7CEEA", "#E2D5F1", "#BAE1FF", "#D0C4DF", "#F2C6E7",
        ];
        for rect in &sheet.waste_rects {
            let (x, y) = (ox + rect.x * scale, oy + rect.y * scale);
            let (w, h) = (rect.width * scale, rect.height * scale);
            self.rect_fill(x, y, w, h, (0.97, 0.90, 0.91));
            self.rect_stroke(x, y, w, h, crimson, 0.25);
            if w > 20.0 && h > 8.0 {
                self.y = y + 4.0;
                let dims = format!(
                    "{} x {} {}",
                    fmt_len(rect.width),
                    fmt_len(rect.height),
                    unit
                );
                self.text(x + 0.8, 5.5, false, crimson, &pdf_fit(&dims, w - 1.6, 5.5));
            }
        }
        for rect in &sheet.offcut_rects {
            let (x, y) = (ox + rect.x * scale, oy + rect.y * scale);
            let (w, h) = (rect.width * scale, rect.height * scale);
            self.rect_fill(x, y, w, h, (0.86, 0.96, 0.88));
            self.rect_stroke(x, y, w, h, green, 0.25);
            if w > 20.0 && h > 8.0 {
                self.y = y + 4.0;
                let dims = format!(
                    "{} x {} {}",
                    fmt_len(rect.width),
                    fmt_len(rect.height),
                    unit
                );
                self.text(x + 0.8, 5.5, false, green, &pdf_fit(&dims, w - 1.6, 5.5));
            }
        }
        for cut in &sheet.placed_cuts {
            let (x, y) = (ox + cut.x * scale, oy + cut.y * scale);
            let (w, h) = (cut.width * scale, cut.height * scale);
            self.rect_fill(x, y, w, h, hex_rgb(colors[cut.color_index % colors.len()]));
            self.rect_stroke(x, y, w, h, ink, 0.3);
            if w > 30.0 && h > 18.0 {
                // Arrowed dimensions inside the cut: width on top, length on
                // the left (rotated, reading bottom-to-top), label at bottom.
                let wlbl = format!("Width: {} {}", fmt_len(cut.width), unit);
                let llbl = format!("Length: {} {}", fmt_len(cut.height), unit);
                let dy = y + 3.0;
                self.dim(x + 1.8, dy, x + w - 1.8, dy, steel);
                self.text_centered(x + w / 2.0, dy - 1.2, 4.5, false, steel, &wlbl);
                let dx = x + 3.0;
                self.dim(dx, y + 5.0, dx, y + h - 1.6, steel);
                let lw = Self::est_w(&llbl, 4.5);
                let lc = y + h / 2.0;
                self.text_v(dx - 0.7, lc + lw / 2.0, 4.5, false, steel, &llbl);
                self.text_at(
                    x + 1.0,
                    y + h - 2.6,
                    6.0,
                    false,
                    ink,
                    &pdf_fit(&cut.label, w - 2.0, 6.0),
                );
            } else if w > 10.0 && h > 6.0 {
                let dims = format!("{} x {} {}", fmt_len(cut.width), fmt_len(cut.height), unit);
                self.y = y + h / 2.0 + 1.0;
                self.text(x + 0.5, 5.0, false, ink, &pdf_fit(&dims, w - 1.0, 5.0));
            }
        }
        self.rect_stroke(ox, oy, dw, dh, ink, 0.6);

        // Overall sheet dimensions: width on top, length on the left.
        let dy = oy - 5.5;
        self.seg(ox - 0.4, oy - 0.3, ox - 0.4, dy - 0.7, steel, 0.15);
        self.seg(
            ox + dw + 0.4,
            oy - 0.3,
            ox + dw + 0.4,
            dy - 0.7,
            steel,
            0.15,
        );
        self.dim(ox - 0.5, dy, ox + dw + 0.5, dy, steel);
        let wlbl = format!("Width: {} {}", fmt_len(sheet.sheet_width), unit);
        self.text_centered(ox + dw / 2.0, dy - 1.4, 6.5, false, steel, &wlbl);

        let dx = ox - 5.5;
        self.seg(ox - 0.3, oy - 0.4, dx + 0.7, oy - 0.4, steel, 0.15);
        self.seg(
            ox - 0.3,
            oy + dh + 0.4,
            dx + 0.7,
            oy + dh + 0.4,
            steel,
            0.15,
        );
        self.dim(dx, oy - 0.5, dx, oy + dh + 0.5, steel);
        let llbl = format!("Length: {} {}", fmt_len(sheet.sheet_height), unit);
        let lw = Self::est_w(&llbl, 6.5);
        let lc = oy + dh / 2.0;
        self.text_v(dx - 0.8, lc + lw / 2.0, 6.5, false, steel, &llbl);

        self.y = oy + dh + 5.0;
        let area = sheet.sheet_width * sheet.sheet_height;
        self.text(
            ML,
            8.0,
            false,
            steel,
            &format!(
                "Used: {:.1}%   Waste: {:.1}%   Offcut: {:.1}%",
                100.0 * sheet.used_area / area,
                100.0 * sheet.waste_area / area,
                100.0 * sheet.offcut_area / area
            ),
        );
        self.y += 8.0;
    }

    fn save(self) -> Result<Vec<u8>, String> {
        self.doc
            .save_to_bytes()
            .map_err(|e| format!("PDF save error: {}", e))
    }
}

/// Build the branded, print-ready PDF report (summary + tables + sheet layouts).
pub fn build_report_pdf(result: &CalculationResult, project: &Project) -> Result<Vec<u8>, String> {
    let unit = project.unit_system;
    let u = unit.label();
    let mut pdf = Pdf::new("HighBlossom PTY (Ltd) - Cut Report")?;
    let ink = hex_rgb(BRAND_INK);
    let steel = hex_rgb(BRAND_STEEL);

    pdf.text(ML, 14.0, true, ink, "Cut Optimization Report");
    pdf.y += 6.0;
    pdf.text(
        ML,
        8.5,
        false,
        steel,
        &format!(
            "Generated {}",
            chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
        ),
    );
    pdf.y += 8.0;

    pdf.heading("Project Settings");
    pdf.text(
        ML,
        9.0,
        false,
        ink,
        &format!(
            "Unit system: {:?}    Kerf: {:.1} {}    Min offcut: {:.1} {}",
            unit, project.kerf, u, project.min_offcut_size, u
        ),
    );
    pdf.y += 5.0;
    pdf.text(
        ML,
        9.0,
        false,
        ink,
        &format!(
            "Sheet choice: {}    Extra sheets allowed: {}",
            project.sheet_policy.label(),
            if project.allow_extra_sheets {
                "yes"
            } else {
                "no"
            }
        ),
    );
    pdf.y += 8.0;

    pdf.heading("Summary");
    let s = &result.summary;
    let summary_rows: Vec<Vec<String>> = vec![
        vec!["Sheets Needed".into(), s.sheets_needed.to_string()],
        vec!["From Stock".into(), s.sheets_from_stock.to_string()],
        vec!["To Order".into(), s.sheets_to_order.to_string()],
        vec![
            "Sheets In Stock (all)".into(),
            format!(
                "{} ({})",
                s.stock_sheets_total,
                fmt_area(s.stock_area_total, unit)
            ),
        ],
        vec![
            "Sheets Remaining (all)".into(),
            format!(
                "{} ({})",
                s.stock_sheets_remaining,
                fmt_area(s.stock_area_remaining, unit)
            ),
        ],
        vec!["Unplaced Pieces".into(), s.unplaced_units.to_string()],
        vec![
            "Total Waste".into(),
            format!("{:.1}%", s.total_waste_percent),
        ],
        vec!["Used Area".into(), fmt_area(s.used_area, unit)],
        vec!["Waste Area".into(), fmt_area(s.waste_area, unit)],
        vec!["Reusable Offcut".into(), fmt_area(s.offcut_area, unit)],
        vec![
            "Calculation Time".into(),
            format!("{} ms", result.calculation_time_ms),
        ],
    ];
    pdf.table(&["Metric", "Value"], &[70.0, 108.0], &summary_rows, None);

    pdf.heading("Stock Usage");
    let mut stock_rows: Vec<Vec<String>> = result
        .stock_usage
        .iter()
        .map(|l| {
            vec![
                l.sheet_no.clone(),
                format!("{} x {}", fmt_len(l.width), fmt_len(l.height)),
                l.in_stock.to_string(),
                l.required.to_string(),
                l.remaining.to_string(),
                l.shortfall.to_string(),
                format!("{:.1}%", l.yield_percent()),
            ]
        })
        .collect();
    let total_required: u32 = result.stock_usage.iter().map(|l| l.required).sum();
    let total_used: f64 = result.stock_usage.iter().map(|l| l.used_area).sum();
    let total_area: f64 = result.stock_usage.iter().map(|l| l.sheet_area).sum();
    stock_rows.push(vec![
        "Total".into(),
        String::new(),
        s.stock_sheets_total.to_string(),
        total_required.to_string(),
        s.stock_sheets_remaining.to_string(),
        s.sheets_to_order.to_string(),
        if total_area > 0.0 {
            format!("{:.1}%", 100.0 * total_used / total_area)
        } else {
            "-".into()
        },
    ]);
    pdf.table(
        &[
            "Sheet No",
            "Size",
            "In Stock",
            "Required",
            "Remaining",
            "To Order",
            "Yield",
        ],
        &[28.0, 42.0, 20.0, 22.0, 24.0, 20.0, 22.0],
        &stock_rows,
        Some(5),
    );

    pdf.heading("Parts");
    let part_rows: Vec<Vec<String>> = result
        .part_usage
        .iter()
        .map(|p| {
            vec![
                p.label.clone(),
                p.required.to_string(),
                p.placed.to_string(),
                p.unplaced.to_string(),
                if p.unplaced > 0 {
                    p.reason.map(|r| r.label()).unwrap_or("").to_string()
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    pdf.table(
        &["Part", "Required", "Placed", "Unplaced", "Reason"],
        &[46.0, 20.0, 20.0, 22.0, 70.0],
        &part_rows,
        Some(3),
    );

    pdf.heading("Sheet Layouts");
    for sheet in &result.sheets {
        pdf.sheet(sheet, u);
    }
    pdf.save()
}

pub fn export_report_pdf(
    result: &CalculationResult,
    project: &Project,
    path: &Path,
) -> Result<(), String> {
    let bytes = build_report_pdf(result, project)?;
    write_atomic(path, &bytes)
}

// ---------------------------------------------------------------- Excel

fn write_xlsx(
    result: &CalculationResult,
    project: &Project,
    path: &Path,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Workbook};

    let crimson = Color::RGB(0xC2223A);
    let porcelain = Color::RGB(0xF4F4F7);
    let ink = Color::RGB(0x17181C);

    let title = Format::new()
        .set_bold()
        .set_font_size(14)
        .set_font_color(crimson);
    let sub = Format::new()
        .set_font_size(9)
        .set_font_color(Color::RGB(0x7C8AA0));
    let header = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(crimson)
        .set_border(FormatBorder::Thin)
        .set_align(FormatAlign::Center);
    let cell = Format::new()
        .set_border(FormatBorder::Thin)
        .set_font_color(ink);
    let cell_alt = Format::new()
        .set_border(FormatBorder::Thin)
        .set_background_color(porcelain)
        .set_font_color(ink);
    let num = Format::new()
        .set_border(FormatBorder::Thin)
        .set_num_format("0.00");
    let num_alt = Format::new()
        .set_border(FormatBorder::Thin)
        .set_num_format("0.00")
        .set_background_color(porcelain);
    let red = Format::new()
        .set_border(FormatBorder::Thin)
        .set_bold()
        .set_font_color(crimson);
    let center = Format::new()
        .set_border(FormatBorder::Thin)
        .set_align(FormatAlign::Center);

    let mut wb = Workbook::new();
    let stamp = format!(
        "Generated {} - Material Cut",
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
    );
    let unit = project.unit_system;
    let u = unit.label();

    // ---- Summary ----
    let ws = wb.add_worksheet();
    ws.set_name("Summary")?;
    ws.write_string_with_format(0, 0, "HighBlossom PTY (Ltd)", &title)?;
    ws.write_string_with_format(1, 0, &stamp, &sub)?;
    ws.set_column_width(0, 30)?;
    ws.set_column_width(1, 26)?;
    ws.write_string_with_format(3, 0, "Metric", &header)?;
    ws.write_string_with_format(3, 1, "Value", &header)?;
    let s = &result.summary;
    let rows: Vec<(String, String)> = vec![
        ("Sheets Needed".into(), s.sheets_needed.to_string()),
        ("From Stock".into(), s.sheets_from_stock.to_string()),
        ("To Order".into(), s.sheets_to_order.to_string()),
        (
            "Sheets In Stock (all)".into(),
            format!(
                "{} ({})",
                s.stock_sheets_total,
                fmt_area(s.stock_area_total, unit)
            ),
        ),
        (
            "Sheets Remaining (all)".into(),
            format!(
                "{} ({})",
                s.stock_sheets_remaining,
                fmt_area(s.stock_area_remaining, unit)
            ),
        ),
        ("Unplaced Pieces".into(), s.unplaced_units.to_string()),
        (
            "Total Waste %".into(),
            format!("{:.1}", s.total_waste_percent),
        ),
        ("Used Area".into(), fmt_area(s.used_area, unit)),
        ("Waste Area".into(), fmt_area(s.waste_area, unit)),
        ("Reusable Offcut".into(), fmt_area(s.offcut_area, unit)),
        ("Kerf".into(), format!("{:.1} {}", project.kerf, u)),
        (
            "Min Offcut".into(),
            format!("{:.1} {}", project.min_offcut_size, u),
        ),
        (
            "Sheet Choice".into(),
            project.sheet_policy.label().to_string(),
        ),
        (
            "Extra Sheets Allowed".into(),
            if project.allow_extra_sheets {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        (
            "Calculation Time (ms)".into(),
            result.calculation_time_ms.to_string(),
        ),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        let r = (i + 4) as u32;
        let f = if i % 2 == 0 { &cell_alt } else { &cell };
        ws.write_string_with_format(r, 0, k, f)?;
        if k == "To Order" && s.sheets_to_order > 0 {
            ws.write_string_with_format(r, 1, v, &red)?;
        } else {
            ws.write_string_with_format(r, 1, v, f)?;
        }
    }

    // ---- Stock Usage ----
    let ws = wb.add_worksheet();
    ws.set_name("Stock Usage")?;
    ws.write_string_with_format(0, 0, "HighBlossom PTY (Ltd) - Stock Usage", &title)?;
    ws.write_string_with_format(1, 0, &stamp, &sub)?;
    let headers = [
        "Sheet No",
        "Width",
        "Length",
        "In Stock",
        "Required",
        "Remaining",
        "To Order",
        "Yield %",
    ];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(3, c as u16, *h, &header)?;
        ws.set_column_width(c as u16, if c == 0 { 14 } else { 12 })?;
    }
    for (i, l) in result.stock_usage.iter().enumerate() {
        let r = (i + 4) as u32;
        let (cf, nf) = if i % 2 == 0 {
            (&cell_alt, &num_alt)
        } else {
            (&cell, &num)
        };
        ws.write_string_with_format(r, 0, &l.sheet_no, cf)?;
        ws.write_number_with_format(r, 1, l.width, nf)?;
        ws.write_number_with_format(r, 2, l.height, nf)?;
        ws.write_number_with_format(r, 3, l.in_stock as f64, &center)?;
        ws.write_number_with_format(r, 4, l.required as f64, &center)?;
        ws.write_number_with_format(r, 5, l.remaining as f64, &center)?;
        if l.shortfall > 0 {
            ws.write_number_with_format(r, 6, l.shortfall as f64, &red)?;
        } else {
            ws.write_number_with_format(r, 6, l.shortfall as f64, &center)?;
        }
        ws.write_number_with_format(r, 7, l.yield_percent(), nf)?;
    }
    let last = (result.stock_usage.len() + 4) as u32;
    ws.write_string_with_format(last, 0, "Total", &header)?;
    ws.write_number_with_format(last, 3, s.stock_sheets_total as f64, &center)?;
    ws.write_number_with_format(
        last,
        4,
        result.stock_usage.iter().map(|l| l.required).sum::<u32>() as f64,
        &center,
    )?;
    ws.write_number_with_format(last, 5, s.stock_sheets_remaining as f64, &center)?;
    ws.write_number_with_format(last, 6, s.sheets_to_order as f64, &center)?;
    ws.autofilter(3, 0, last - 1, 7)?;

    // ---- Parts ----
    let ws = wb.add_worksheet();
    ws.set_name("Parts")?;
    ws.write_string_with_format(0, 0, "HighBlossom PTY (Ltd) - Parts", &title)?;
    ws.write_string_with_format(1, 0, &stamp, &sub)?;
    let headers = ["Part", "Required", "Placed", "Unplaced", "Reason"];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(3, c as u16, *h, &header)?;
    }
    ws.set_column_width(0, 26)?;
    ws.set_column_width(4, 34)?;
    for (i, p) in result.part_usage.iter().enumerate() {
        let r = (i + 4) as u32;
        let cf = if i % 2 == 0 { &cell_alt } else { &cell };
        ws.write_string_with_format(r, 0, &p.label, cf)?;
        ws.write_number_with_format(r, 1, p.required as f64, &center)?;
        ws.write_number_with_format(r, 2, p.placed as f64, &center)?;
        if p.unplaced > 0 {
            ws.write_number_with_format(r, 3, p.unplaced as f64, &red)?;
            ws.write_string_with_format(r, 4, p.reason.map(|x| x.label()).unwrap_or(""), &red)?;
        } else {
            ws.write_number_with_format(r, 3, 0.0, &center)?;
            ws.write_string_with_format(r, 4, "", cf)?;
        }
    }
    if !result.part_usage.is_empty() {
        ws.autofilter(3, 0, (result.part_usage.len() + 3) as u32, 4)?;
    }

    // ---- Cut List ----
    let ws = wb.add_worksheet();
    ws.set_name("Cut List")?;
    ws.write_string_with_format(0, 0, "HighBlossom PTY (Ltd) - Cut List", &title)?;
    ws.write_string_with_format(1, 0, &stamp, &sub)?;
    let headers = [
        "Sheet",
        "Sheet No",
        "Stock Unit",
        "To Order",
        "Part Label",
        "X",
        "Y",
        "Width",
        "Length",
        "Area",
    ];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(3, c as u16, *h, &header)?;
        ws.set_column_width(c as u16, if c == 4 { 24 } else { 12 })?;
    }
    let mut r = 4u32;
    for sheet in &result.sheets {
        for cut in &sheet.placed_cuts {
            let (cf, nf) = if r.is_multiple_of(2) {
                (&cell_alt, &num_alt)
            } else {
                (&cell, &num)
            };
            ws.write_number_with_format(r, 0, (sheet.sheet_index + 1) as f64, &center)?;
            ws.write_string_with_format(r, 1, &sheet.sheet_no, cf)?;
            ws.write_number_with_format(r, 2, sheet.line_unit_no as f64, &center)?;
            if sheet.from_order {
                ws.write_string_with_format(r, 3, "yes", &red)?;
            } else {
                ws.write_string_with_format(r, 3, "no", cf)?;
            }
            ws.write_string_with_format(r, 4, &cut.label, cf)?;
            ws.write_number_with_format(r, 5, cut.x, nf)?;
            ws.write_number_with_format(r, 6, cut.y, nf)?;
            ws.write_number_with_format(r, 7, cut.width, nf)?;
            ws.write_number_with_format(r, 8, cut.height, nf)?;
            ws.write_number_with_format(r, 9, cut.width * cut.height, nf)?;
            r += 1;
        }
    }
    if r > 4 {
        ws.autofilter(3, 0, r - 1, 9)?;
    }
    ws.set_freeze_panes(4, 0)?;

    wb.save(path)
}

pub fn export_workbook_xlsx(
    result: &CalculationResult,
    project: &Project,
    path: &Path,
) -> Result<(), String> {
    write_xlsx(result, project, path).map_err(|e| format!("Excel export error: {}", e))
}

// ---------------------------------------------------------------- print

/// Build the print-ready PDF and hand it to the OS print handler.
/// Windows: PDF reader's "print" verb; macOS/Linux: CUPS `lp`/`lpr`.
/// Falls back to opening the PDF so the user can print from the viewer.
pub fn print_report(result: &CalculationResult, project: &Project) -> Result<String, String> {
    let bytes = build_report_pdf(result, project)?;
    let path = std::env::temp_dir().join(format!("hbg_cut_report_{}.pdf", std::process::id()));
    write_atomic(&path, &bytes)?;
    let p = path.display().to_string();

    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Start-Process -FilePath '{}' -Verb Print",
            p.replace('\'', "''")
        );
        let sent = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if sent {
            return Ok(format!("Report sent to printer ({})", p));
        }
        let _ = Command::new("cmd").args(["/C", "start", "", &p]).status();
        Ok(format!("Opened print preview ({})", p))
    }

    #[cfg(not(target_os = "windows"))]
    {
        for prog in ["lp", "lpr"] {
            if Command::new(prog)
                .arg(&p)
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return Ok(format!("Report sent to printer ({})", p));
            }
        }
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let _ = Command::new(opener).arg(&p).status();
        Ok(format!("Opened print preview ({})", p))
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packer::calculate;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("mc_{}_{}", std::process::id(), name))
    }

    #[test]
    fn test_save_load_roundtrip() {
        let mut project = Project::new();
        assert!(project.stock.is_empty());
        assert!(project.parts.is_empty());
        project.stock = vec![crate::model::StockSheet::new(
            "X-9".to_string(),
            2000.0,
            1000.0,
            7,
        )];
        project.stock[0].orderable = false;
        project.parts = vec![crate::model::Part::new("A".to_string(), 500.0, 500.0, 2)];
        let path = temp("roundtrip.hgb");
        save_project(&project, None, &path).unwrap();
        let LoadedProject {
            project: loaded,
            migrated,
            legacy_ron,
        } = load_project(&path).unwrap();
        assert!(!migrated);
        assert!(!legacy_ron);
        assert_eq!(loaded.stock.len(), 1);
        assert_eq!(loaded.stock[0].sheet_no, "X-9");
        assert_eq!(loaded.stock[0].qty_available, 7);
        assert!(!loaded.stock[0].orderable);
        assert_eq!(project.parts.len(), loaded.parts.len());
        assert!(!path.with_extension("hgb.tmp").exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn saving_twice_keeps_the_previous_version_as_a_backup() {
        let path = temp("backup.hgb");
        let bak = temp("backup.hgb.bak");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&bak);

        let mut first = Project::new();
        first.stock = vec![crate::model::StockSheet::new(
            "S-001".into(),
            3000.0,
            2000.0,
            4,
        )];
        save_project(&first, None, &path).unwrap();
        assert!(!bak.exists(), "the first save has nothing to back up");

        let mut second = Project::new();
        second.stock = vec![crate::model::StockSheet::new(
            "S-002".into(),
            2440.0,
            1220.0,
            9,
        )];
        save_project(&second, None, &path).unwrap();

        // The live file is the new project, the backup is the one it replaced.
        let live = load_project(&path).unwrap();
        assert_eq!(live.project.stock[0].sheet_no, "S-002");
        let previous = load_project(&bak).unwrap();
        assert_eq!(previous.project.stock[0].sheet_no, "S-001");
        assert_eq!(previous.project.stock[0].qty_available, 4);

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&bak);
    }

    #[test]
    fn exports_do_not_leave_backups_beside_generated_files() {
        let mut project = Project::new();
        project.stock = vec![crate::model::StockSheet::new(
            "S-001".into(),
            1000.0,
            1000.0,
            2,
        )];
        project.parts = vec![crate::model::Part::new("A".into(), 400.0, 400.0, 2)];
        let result = calculate(&project);

        let path = temp("nobackup.csv");
        let _ = fs::remove_file(&path);
        export_cut_list_csv(&result, &path).unwrap();
        export_cut_list_csv(&result, &path).unwrap();

        let mut bak = path.as_os_str().to_owned();
        bak.push(".bak");
        assert!(!std::path::PathBuf::from(bak).exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn old_project_file_is_migrated_to_a_stock_line() {
        let old = r#"(
            unit_system: Metric,
            sheet_width: 3000.0,
            sheet_height: 1500.0,
            kerf: 4.0,
            min_offcut_size: 300.0,
            parts: [],
            metadata: (
                created_at: "2026-01-01T00:00:00Z",
                modified_at: "2026-01-01T00:00:00Z",
                version: "0.1.0",
            ),
        )"#;
        let path = temp("old.ron");
        fs::write(&path, old).unwrap();
        let LoadedProject {
            project,
            migrated,
            legacy_ron,
        } = load_project(&path).unwrap();
        assert!(migrated);
        assert!(legacy_ron);
        assert_eq!(project.stock.len(), 1);
        assert_eq!(project.stock[0].sheet_no, "S-001");
        assert_eq!(
            (project.stock[0].width, project.stock[0].height),
            (3000.0, 1500.0)
        );
        assert_eq!(project.stock[0].qty_available, 0);
        assert!(project.allow_extra_sheets);
        let out = temp("old_resaved.hgb");
        save_project(&project, None, &out).unwrap();
        let reloaded = load_project(&out).unwrap();
        assert!(!reloaded.legacy_ron && !reloaded.migrated);
        assert_eq!(reloaded.project.stock[0].sheet_no, "S-001");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&out);
    }

    #[test]
    fn exports_include_stock_columns_and_escape_labels() {
        let mut project = Project::new();
        project.stock = vec![crate::model::StockSheet::new(
            "A&B".to_string(),
            1000.0,
            1000.0,
            1,
        )];
        project.parts = vec![crate::model::Part::new(
            "<w1> & co".to_string(),
            600.0,
            600.0,
            2,
        )];
        let result = calculate(&project);
        assert_eq!(result.summary.sheets_to_order, 1);

        let csv_path = temp("cut.csv");
        export_cut_list_csv(&result, &csv_path).unwrap();
        let csv_text = fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.starts_with("Sheet,Sheet No,Stock Unit,To Order"));
        assert!(csv_text.contains("A&B"));

        let sum_path = temp("stock.csv");
        export_stock_summary_csv(&result, &sum_path).unwrap();
        let sum_text = fs::read_to_string(&sum_path).unwrap();
        assert!(sum_text.contains("A&B,1000.00,1000.00,1,2,0,1,"));
        assert!(sum_text.contains("TOTAL,,,1,2,0,1,"));

        let svg_path = temp("layout.svg");
        export_layout_svg(&result, "mm", &svg_path).unwrap();
        let svg = fs::read_to_string(&svg_path).unwrap();
        assert!(svg.contains("&lt;w1&gt; &amp; co"));
        assert!(!svg.contains("<w1>"));
        assert!(svg.contains("TO ORDER"));
        assert_eq!(svg.matches("<g id=\"sheet-").count(), 2);
        assert!(svg.contains("marker-end=\"url(#arrow)\""));
        assert!(svg.contains(">1000 mm</text>"));
        assert!(svg.contains(">600</text>"));

        let html_path = temp("report.html");
        export_report_html(&result, &project, &html_path).unwrap();
        let html = fs::read_to_string(&html_path).unwrap();
        assert!(html.contains("&lt;w1&gt; &amp; co"));
        assert!(html.contains("A&amp;B"));
        assert!(html.contains("Stock Usage"));
        assert!(html.contains("Sheets Remaining (all)"));
        assert!(html.contains("<th>Total</th>"));
        assert!(html.contains("HighBlossom PTY (Ltd)"));

        let pdf_path = temp("report.pdf");
        export_report_pdf(&result, &project, &pdf_path).unwrap();
        let pdf = fs::read(&pdf_path).unwrap();
        assert!(pdf.starts_with(b"%PDF"));

        let xlsx_path = temp("report.xlsx");
        export_workbook_xlsx(&result, &project, &xlsx_path).unwrap();
        let xlsx = fs::read(&xlsx_path).unwrap();
        assert!(xlsx.starts_with(b"PK"));

        for p in [csv_path, sum_path, svg_path, html_path, pdf_path, xlsx_path] {
            let _ = fs::remove_file(p);
        }
    }
}
