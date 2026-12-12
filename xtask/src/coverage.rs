//! Coverage gate over a cargo llvm-cov JSON report.

use std::path::Path;

use crate::Result;

pub const FLOOR: f64 = 80.0;

pub fn main(report: &Path, files: &[String]) -> Result<()> {
    let text = std::fs::read_to_string(report).map_err(crate::io(report.display()))?;
    let lines = if files.is_empty() {
        gate(&text)?
    } else {
        gate_files(&text, files)?
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

fn parse(text: &str) -> Result<serde_json::Value> {
    serde_json::from_str(text).map_err(|error| format!("coverage report: {error}"))
}

/// Lines and branches must each be measured and at least 80%.
fn check(
    label: &str,
    summary: &serde_json::Value,
) -> std::result::Result<Vec<String>, Vec<String>> {
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for metric in ["lines", "branches"] {
        let count = summary[metric]["count"].as_f64().unwrap_or(0.0);
        match summary[metric]["percent"].as_f64() {
            Some(percent) if percent.is_finite() && count > 0.0 && percent >= FLOOR => {
                passed.push(format!("{label} {metric}: {percent:.2}%"));
            }
            _ => failed.push(format!(
                "{label} {metric}: missing measurements or coverage below 80%"
            )),
        }
    }
    if failed.is_empty() {
        Ok(passed)
    } else {
        Err(failed)
    }
}

/// The whole report's totals.
pub fn gate(text: &str) -> Result<Vec<String>> {
    let report = parse(text)?;
    check("Rust", &report["data"][0]["totals"]).map_err(|failed| failed.join("\n"))
}

/// Each named source file on its own; a file missing from the report fails.
pub fn gate_files(text: &str, files: &[String]) -> Result<Vec<String>> {
    let report = parse(text)?;
    let entries = report["data"][0]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for wanted in files {
        let found = entries.iter().find(|entry| {
            entry["filename"]
                .as_str()
                .is_some_and(|name| name.replace('\\', "/").ends_with(wanted.as_str()))
        });
        match found.map(|entry| check(wanted, &entry["summary"])) {
            Some(Ok(lines)) => passed.extend(lines),
            Some(Err(lines)) => failed.extend(lines),
            None => failed.push(format!("{wanted}: not in the coverage report")),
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

    #[test]
    fn a_named_file_is_gated_on_its_own_summary() {
        let report = serde_json::json!({"data": [{"files": [
            {"filename": "C:\\repo\\xtask\\src\\links.rs", "summary": {
                "lines": {"count": 10, "percent": 90.0},
                "branches": {"count": 10, "percent": 85.0}}},
            {"filename": "/repo/xtask/src/run.rs", "summary": {
                "lines": {"count": 10, "percent": 50.0},
                "branches": {"count": 0, "percent": 0.0}}},
        ]}]})
        .to_string();
        let files = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let passed = gate_files(&report, &files(&["xtask/src/links.rs"])).unwrap();
        assert_eq!(passed[1], "xtask/src/links.rs branches: 85.00%");
        let error = gate_files(&report, &files(&["xtask/src/run.rs"])).unwrap_err();
        assert!(
            error.contains("run.rs lines: missing measurements or coverage below 80%"),
            "{error}"
        );
        let error = gate_files(&report, &files(&["xtask/src/absent.rs"])).unwrap_err();
        assert!(error.contains("not in the coverage report"), "{error}");
    }
}
