//! Diagnostics for low-signal tests.

use crate::editor::EditorAnalysisResults as AnalysisResults;
use fallow_types::output_dead_code::{EffectiveSeverity, LowSignalTestFinding};
use ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data};
use crate::position::{PositionMapper, line_range_from_byte_col};

const CODE: &str = "low-signal-test";

/// Push one diagnostic on the reported line of each low-signal test finding.
pub fn push_low_signal_test_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.low_signal_tests {
        let Some(uri) = Uri::from_file_path(&finding.test.path) else {
            continue;
        };
        let diagnostic = low_signal_test_diagnostic(finding, mapper);
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// Build the diagnostic for one low-signal test finding.
#[must_use]
pub fn low_signal_test_diagnostic(
    finding: &LowSignalTestFinding,
    mapper: &mut PositionMapper,
) -> Diagnostic {
    let test = &finding.test;
    let range = line_range_from_byte_col(mapper, &test.path, test.line.saturating_sub(1), test.col);
    Diagnostic {
        range,
        severity: Some(match finding.effective_severity {
            Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
            _ => DiagnosticSeverity::WARNING,
        }),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: test.message(),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
