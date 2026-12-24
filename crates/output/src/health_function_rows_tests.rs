use serde_json::{Value, json};

use super::{function_rows, json_function_rows};
use crate::{ComplexityViolation, ExceededThreshold, HealthFinding};

fn finding(name: &str, line: u32, exceeded: ExceededThreshold) -> HealthFinding {
    ComplexityViolation {
        path: "src/a.ts".into(),
        name: name.to_string(),
        line,
        cyclomatic: 25,
        cognitive: 30,
        crap: Some(650.0),
        exceeded,
        ..Default::default()
    }
    .into()
}

#[test]
fn a_typed_report_has_one_row_for_each_function() {
    let rows = function_rows(&[
        finding("run", 1, ExceededThreshold::Cyclomatic),
        finding("run", 1, ExceededThreshold::Cognitive),
        finding("run", 1, ExceededThreshold::Crap),
        finding("run", 9, ExceededThreshold::Cyclomatic),
        finding("run", 9, ExceededThreshold::Crap),
        finding("<file>", 1, ExceededThreshold::FileLines),
    ]);
    let rows: Vec<(u32, ExceededThreshold)> =
        rows.iter().map(|row| (row.line, row.exceeded)).collect();
    assert_eq!(
        rows,
        [
            (1, ExceededThreshold::All),
            (9, ExceededThreshold::CyclomaticCrap),
            (1, ExceededThreshold::FileLines),
        ]
    );
}

#[test]
fn a_json_report_has_one_row_for_each_function() {
    let row = |name: &str, exceeded: &str, severity: &str| {
        json!({
            "path": "src/a.ts", "line": 1, "col": 0, "name": name,
            "exceeded": exceeded, "effective_severity": severity
        })
    };
    // The audit summary sorts the findings, so other rows can come between
    // two findings of one function. A row without a location stays alone.
    let incomplete = |exceeded: &str| json!({ "exceeded": exceeded });
    let findings = [
        row("run", "cyclomatic", "warn"),
        row("other", "cognitive", "warn"),
        row("run", "crap", "error"),
        row("<file>", "file_lines", "warn"),
        incomplete("cyclomatic"),
        incomplete("cognitive"),
        Value::Null,
    ];
    assert_eq!(
        json_function_rows(&findings),
        [
            row("run", "cyclomatic_crap", "warn"),
            row("other", "cognitive", "warn"),
            row("<file>", "file_lines", "warn"),
            incomplete("cyclomatic"),
            incomplete("cognitive"),
            Value::Null,
        ]
    );
}
