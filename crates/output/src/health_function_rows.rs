//! One row for each function in the text reports of `fallow health`.
//!
//! A report has one finding for each limit that a function exceeds. A table
//! for a reader has one row for the function, with a mark on each limit.

use std::collections::hash_map::Entry;

use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::{ExceededThreshold, HealthFinding};

/// Whether `b` is the finding of another limit of the function of `a`.
///
/// The findings of a function are next to each other in a report. Only the
/// limit, the effective severity and the actions differ.
#[must_use]
pub fn same_function(a: &HealthFinding, b: &HealthFinding) -> bool {
    a.exceeded != b.exceeded
        && !a.exceeded.is_file_lines()
        && !b.exceeded.is_file_lines()
        && a.line == b.line
        && a.col == b.col
        && a.path == b.path
        && a.name == b.name
        && a.cyclomatic == b.cyclomatic
        && a.cognitive == b.cognitive
        && a.crap.map(f64::to_bits) == b.crap.map(f64::to_bits)
        && a.line_count == b.line_count
}

/// The findings of a typed report, with one row for each function.
///
/// The row is the first finding of the function, and `exceeded` names each
/// limit of the function.
#[must_use]
pub fn function_rows(findings: &[HealthFinding]) -> Vec<HealthFinding> {
    findings
        .chunk_by(same_function)
        .map(|limits| {
            let mut row = limits[0].clone();
            for finding in &limits[1..] {
                row.violation.exceeded = both_limits(row.exceeded, finding.exceeded);
            }
            row
        })
        .collect()
}

/// The findings of a JSON report, with one row for each function.
///
/// The row is the first finding of the function in `findings`, which can be in
/// any order. `exceeded` names each limit of the function. The other fields,
/// such as `effective_severity`, are those of the first finding.
#[must_use]
pub fn json_function_rows<'a>(findings: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut row_of_function = FxHashMap::default();
    for finding in findings {
        let Some((function, limit)) = json_function(finding) else {
            rows.push(finding.clone());
            continue;
        };
        match row_of_function.entry(function) {
            Entry::Occupied(mut row) => {
                let (index, limits): &mut (usize, ExceededThreshold) = row.get_mut();
                *limits = both_limits(*limits, limit);
                rows[*index]["exceeded"] = serde_json::json!(*limits);
            }
            Entry::Vacant(row) => {
                row.insert((rows.len(), limit));
                rows.push(finding.clone());
            }
        }
    }
    rows
}

/// The path, name, line and column of a function.
type FunctionKey<'a> = (&'a str, &'a str, u64, u64);

/// The function of a JSON finding and the limit that it exceeds. A file-length
/// finding and an incomplete row have none, and stay a row of their own.
fn json_function(finding: &Value) -> Option<(FunctionKey<'_>, ExceededThreshold)> {
    let limit: ExceededThreshold = serde_json::from_value(finding.get("exceeded")?.clone()).ok()?;
    if limit.is_file_lines() {
        return None;
    }
    let function = (
        finding.get("path")?.as_str()?,
        finding.get("name")?.as_str()?,
        finding.get("line")?.as_u64()?,
        finding.get("col").and_then(Value::as_u64).unwrap_or(0),
    );
    Some((function, limit))
}

/// The limits of two findings of one function. Neither is a file-length
/// finding.
fn both_limits(a: ExceededThreshold, b: ExceededThreshold) -> ExceededThreshold {
    ExceededThreshold::from_bools(
        a.includes_cyclomatic() || b.includes_cyclomatic(),
        a.includes_cognitive() || b.includes_cognitive(),
        a.includes_crap() || b.includes_crap(),
    )
}

#[cfg(test)]
#[path = "health_function_rows_tests.rs"]
mod tests;
