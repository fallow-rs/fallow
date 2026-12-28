//! Line-level suppression of missing unique constraint findings.

use super::line_suppression::{SavedDocument, Suppression};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{
    diagnostics::missing_unique_constraints::missing_unique_constraint_diagnostic,
    position::PositionMapper,
};
use fallow_types::rules::Rule;
use ls_types::CodeActionOrCommand;

pub(super) fn missing_unique_constraint_actions(
    results: &AnalysisResults,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut mapper = PositionMapper::default();
    document.suppress_lines(
        Rule::MissingUniqueConstraint,
        &results.missing_unique_constraints,
        |finding| (&finding.create.path, finding.create.line),
        |finding, _anchor| {
            Some(Suppression {
                title: "Suppress missing-unique-constraint on this line".to_owned(),
                diagnostic: missing_unique_constraint_diagnostic(finding, &mut mapper),
            })
        },
    )
}
