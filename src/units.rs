//! Measurement parsing and conversion.
//!
//! Nothing here is wired to the UI yet: part sizes are entered with drag values, not
//! typed text. The parsers are kept (and tested) because typing `2' 6 1/2"` is the
//! natural way to enter a size in this trade, and the tests pin the behaviour before it
//! gets a text field. Remove this allow once they have a caller.
#![allow(dead_code)]

use crate::model::UnitSystem;

/// Convert inches to millimeters
pub fn inches_to_mm(inches: f64) -> f64 {
    inches * 25.4
}

/// Convert millimeters to inches
pub fn mm_to_inches(mm: f64) -> f64 {
    mm / 25.4
}

/// Convert square millimeters to square meters
pub fn mm2_to_m2(mm2: f64) -> f64 {
    mm2 / 1_000_000.0
}

/// Convert square millimeters to square feet
pub fn mm2_to_ft2(mm2: f64) -> f64 {
    mm2 / 92903.04
}

/// Format a value according to the unit system
pub fn format_value(value: f64, unit: UnitSystem) -> String {
    match unit {
        UnitSystem::Metric => format!("{:.1}", value),
        UnitSystem::Imperial => format!("{:.2}", value),
    }
}

/// Parse a fractional inch string like "2' 6 1/2\"" or "6 1/2\"" or "150"
/// Returns value in the native unit of the given UnitSystem
pub fn parse_measurement(input: &str, unit: UnitSystem) -> Option<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    match unit {
        UnitSystem::Metric => {
            // Simple numeric parse for metric
            trimmed.parse::<f64>().ok()
        }
        UnitSystem::Imperial => parse_imperial(trimmed),
    }
}

/// Parse imperial measurement strings. Returns the value in inches.
///
/// Supported forms:
/// - decimal: `12.5`
/// - fraction: `6 1/2`
/// - feet plus inches: `2' 6 1/2"`
/// - feet only: `2'`
fn parse_imperial(input: &str) -> Option<f64> {
    // Normalize typographic inch marks (double prime, right double quote) to ASCII quote
    let input = input.replace(['\u{2033}', '\u{201D}'], "\"");
    let input = input.trim();

    // Check for feet+inches: "2' 6 1/2""
    if let Some(feet_idx) = input.find('\'') {
        let feet_str = input[..feet_idx].trim();
        let feet: f64 = feet_str.parse().ok()?;
        let remainder = input[feet_idx + 1..].trim();
        let remainder = remainder.trim_end_matches('"').trim();

        if remainder.is_empty() {
            return Some(feet * 12.0);
        }

        let inches = parse_inches_fraction(remainder)?;
        Some(feet * 12.0 + inches)
    } else {
        // No feet marker, parse as inches only
        let input = input.trim_end_matches('"').trim();
        parse_inches_fraction(input)
    }
}

/// Parse inches with optional fraction: "6 1/2" or "6.5" or "1/2"
fn parse_inches_fraction(input: &str) -> Option<f64> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    // Try pure decimal first
    if let Ok(val) = input.parse::<f64>() {
        return Some(val);
    }

    // Try mixed fraction: "6 1/2"
    let parts: Vec<&str> = input.split_whitespace().collect();
    if parts.len() == 2 {
        let whole: f64 = parts[0].parse().ok()?;
        let fraction = parse_fraction(parts[1])?;
        return Some(if whole < 0.0 {
            whole - fraction
        } else {
            whole + fraction
        });
    }

    // Try simple fraction: "1/2"
    parse_fraction(input)
}

/// Parse a fraction like "1/2" or "3/4"
fn parse_fraction(input: &str) -> Option<f64> {
    let parts: Vec<&str> = input.split('/').collect();
    if parts.len() == 2 {
        let numerator: f64 = parts[0].trim().parse().ok()?;
        let denominator: f64 = parts[1].trim().parse().ok()?;
        if denominator != 0.0 {
            return Some(numerator / denominator);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inches_to_mm() {
        assert!((inches_to_mm(1.0) - 25.4).abs() < 0.001);
    }

    #[test]
    fn test_mm_to_inches() {
        assert!((mm_to_inches(25.4) - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_parse_imperial_decimal() {
        assert!((parse_imperial("12.5").unwrap() - 12.5).abs() < 0.001);
    }

    #[test]
    fn test_parse_imperial_fraction() {
        assert!((parse_imperial("6 1/2").unwrap() - 6.5).abs() < 0.001);
    }

    #[test]
    fn test_parse_imperial_feet_inches() {
        assert!((parse_imperial("2' 6\"").unwrap() - 30.0).abs() < 0.001);
    }

    #[test]
    fn test_parse_imperial_feet_only() {
        assert!((parse_imperial("2'").unwrap() - 24.0).abs() < 0.001);
    }

    #[test]
    fn test_parse_imperial_fraction_only() {
        assert!((parse_imperial("1/2").unwrap() - 0.5).abs() < 0.001);
    }

    #[test]
    fn test_parse_metric() {
        assert!((parse_measurement("150", UnitSystem::Metric).unwrap() - 150.0).abs() < 0.001);
    }
}
