//! Line-level suppression of low-signal test findings.

use super::line_suppression::{SavedDocument, Suppression};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{diagnostics::low_signal_tests::low_signal_test_diagnostic, position::PositionMapper};
use fallow_types::rules::Rule;
use ls_types::CodeActionOrCommand;

pub(super) fn low_signal_test_actions(
    results: &AnalysisResults,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut mapper = PositionMapper::default();
    document.suppress_lines(
        Rule::LowSignalTest,
        &results.low_signal_tests,
        |finding| (&finding.test.path, finding.test.line),
        |finding, _anchor| {
            Some(Suppression {
                title: format!(
                    "Suppress low-signal-test ({}) on this line",
                    finding.test.category
                ),
                diagnostic: low_signal_test_diagnostic(finding, &mut mapper),
            })
        },
    )
}
