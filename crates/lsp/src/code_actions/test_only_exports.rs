//! Line-level suppression of test-only exports.

use super::line_suppression::{SavedDocument, Suppression};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{
    diagnostics::test_only_exports::test_only_export_diagnostic, position::PositionMapper,
};
use fallow_types::rules::Rule;
use ls_types::CodeActionOrCommand;

/// The comment goes above the export line.
pub(super) fn test_only_export_actions(
    results: &AnalysisResults,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut mapper = PositionMapper::default();
    document.suppress_lines(
        Rule::TestOnlyExport,
        &results.test_only_exports,
        |finding| (&finding.export.path, finding.export.line),
        |finding, anchor| {
            let name = finding.export.export_name.as_str();
            anchor.content.contains(name).then(|| Suppression {
                title: format!("Keep '{name}' as an export for tests (suppress on this line)"),
                diagnostic: test_only_export_diagnostic(finding, &mut mapper),
            })
        },
    )
}
