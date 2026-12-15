//! Line-level suppression of low-signal test findings.

use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{diagnostics::low_signal_tests::low_signal_test_diagnostic, position::PositionMapper};
use ls_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Position, Range, TextEdit, Uri, WorkspaceEdit,
};
use std::path::Path;

/// Offer a suppression comment above the reported line for a saved, current
/// analyzed test file.
#[expect(
    clippy::disallowed_types,
    reason = "ls_types WorkspaceEdit.changes uses std HashMap"
)]
#[must_use]
pub fn build_suppress_low_signal_test_actions(
    results: &AnalysisResults,
    file_path: &Path,
    uri: &Uri,
    cursor: &Range,
    live_source: &str,
) -> Vec<CodeActionOrCommand> {
    if results.low_signal_tests.is_empty() {
        return Vec::new();
    }
    if crate::position::read_document_text(file_path).is_none_or(|saved| saved != live_source) {
        return Vec::new();
    }
    let file_lines: Vec<_> = live_source.lines().collect();
    let mut mapper = PositionMapper::default();
    results
        .low_signal_tests
        .iter()
        .filter_map(|finding| {
            let test = &finding.test;
            let line = test.line.saturating_sub(1);
            if test.path != file_path || line < cursor.start.line || line > cursor.end.line {
                return None;
            }
            let content = file_lines.get(line as usize)?;
            let diagnostic = low_signal_test_diagnostic(finding, &mut mapper);
            let indent: String = content.chars().take_while(|c| c.is_whitespace()).collect();
            let position = Position { line, character: 0 };
            let edit = TextEdit {
                range: Range {
                    start: position,
                    end: position,
                },
                new_text: format!("{indent}// fallow-ignore-next-line low-signal-test\n"),
            };
            let changes = std::collections::HashMap::from([(uri.clone(), vec![edit])]);
            Some(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Suppress low-signal-test ({}) on this line", test.category),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![diagnostic]),
                edit: Some(WorkspaceEdit {
                    changes: Some(changes),
                    ..Default::default()
                }),
                ..Default::default()
            }))
        })
        .collect()
}
