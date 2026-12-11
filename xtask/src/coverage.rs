//! Coverage gate over a cargo llvm-cov JSON report.

use std::path::Path;

use crate::Result;

pub const FLOOR: f64 = 80.0;

pub fn main(report: &Path) -> Result<()> {
    let text = std::fs::read_to_string(report).map_err(crate::io(report.display()))?;
    let lines = gate(&text)?;
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Lines and branches must each be measured and at least 80%.
pub fn gate(text: &str) -> Result<Vec<String>> {
    let report: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("coverage report: {error}"))?;
    let totals = &report["data"][0]["totals"];
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for metric in ["lines", "branches"] {
        let count = totals[metric]["count"].as_f64().unwrap_or(0.0);
        match totals[metric]["percent"].as_f64() {
            Some(percent) if percent.is_finite() && count > 0.0 && percent >= FLOOR => {
                passed.push(format!("Rust {metric}: {percent:.2}%"));
            }
            _ => failed.push(format!(
                "{metric}: missing measurements or coverage below 80%"
            )),
        }
    }
    if failed.is_empty() {
        Ok(passed)
    } else {
        Err(failed.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(lines: (u64, Option<f64>), branches: (u64, Option<f64>)) -> String {
        serde_json::json!({"data": [{"totals": {
            "lines": {"count": lines.0, "percent": lines.1},
            "branches": {"count": branches.0, "percent": branches.1},
        }}]})
        .to_string()
    }

    #[test]
    fn accepts_measured_coverage_at_exactly_80_percent() {
        let lines = gate(&report((10, Some(80.0)), (10, Some(80.0)))).unwrap();
        assert!(
            lines.contains(&"Rust branches: 80.00%".to_owned()),
            "{lines:?}"
        );
    }

    #[test]
    fn independently_rejects_low_line_and_branch_coverage() {
        for (lines, branches) in [(79.9, 100.0), (100.0, 79.9)] {
            let error = gate(&report((10, Some(lines)), (10, Some(branches)))).unwrap_err();
            assert!(error.contains("coverage below 80%"), "{error}");
        }
    }

    #[test]
    fn rejects_unmeasured_branches_and_invalid_percentages() {
        for branches in [(0, Some(100.0)), (1, None)] {
            assert!(gate(&report((10, Some(100.0)), branches)).is_err());
        }
        assert!(gate("not json").is_err());
    }
}
