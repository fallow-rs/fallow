//! Line-level dismissal of constant parameter candidates.

use super::line_suppression::{SavedDocument, Suppression};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{
    diagnostics::constant_parameters::constant_parameter_diagnostic, position::PositionMapper,
};
use fallow_types::rules::Rule;
use ls_types::CodeActionOrCommand;
#[cfg(test)]
use ls_types::{Range, Uri};
#[cfg(test)]
use std::path::Path;

pub(super) fn constant_parameter_actions(
    results: &AnalysisResults,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut mapper = PositionMapper::default();
    document.suppress_lines(
        Rule::ConstantParameter,
        &results.constant_parameters,
        |finding| (&finding.parameter.path, finding.parameter.line),
        |finding, anchor| {
            let parameter = &finding.parameter;
            if !anchor
                .content
                .get(parameter.col as usize..)?
                .starts_with(parameter.parameter_name.as_str())
            {
                return None;
            }
            Some(Suppression {
                title: format!(
                    "Keep parameter '{}' of '{}' (suppress on this line)",
                    parameter.label(),
                    parameter.function_name
                ),
                diagnostic: constant_parameter_diagnostic(finding, &mut mapper)?,
            })
        },
    )
}

/// Open the saved file and build the actions of this rule only.
#[cfg(test)]
fn build_suppress_constant_parameter_actions(
    results: &AnalysisResults,
    file_path: &Path,
    uri: &Uri,
    cursor: &Range,
    live_source: &str,
) -> Vec<CodeActionOrCommand> {
    SavedDocument::open(file_path, uri, cursor, live_source).map_or_else(Vec::new, |document| {
        constant_parameter_actions(results, &document)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::editor_results::{
        ConstantParameter, ConstantParameterFinding, ConstantParameterReason,
    };

    fn candidate(path: std::path::PathBuf) -> ConstantParameterFinding {
        ConstantParameterFinding::with_actions(ConstantParameter {
            path,
            function_name: "format".to_string(),
            parameter_name: "compact".to_string(),
            option_key: None,
            parameter_index: 0,
            line: 1,
            col: 0,
            reason: ConstantParameterReason::IdenticalArgument,
            evidence: None,
            value: None,
            optional: false,
            has_default: false,
            condition_reads: 0,
            call_site_count: 3,
            inspected_call_sites: vec![],
            explanation: String::new(),
        })
    }

    #[test]
    fn offers_a_comment_above_the_parameter_line() {
        let project = tempfile::tempdir().expect("project");
        let path = project.path().join("format.ts");
        let source = "  export function format(compact: boolean) {}\n";
        std::fs::write(&path, source).expect("source");
        let mut finding = candidate(path.clone());
        finding.parameter.col = 25;
        let mut results = AnalysisResults::default();
        results.constant_parameters.push(finding);
        let uri = Uri::from_file_path(&path).expect("uri");
        let cursor = Range::default();
        let actions =
            build_suppress_constant_parameter_actions(&results, &path, &uri, &cursor, source);
        assert_eq!(actions.len(), 1);
        let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
            panic!("code action");
        };
        let edits = &action
            .edit
            .as_ref()
            .expect("edit")
            .changes
            .as_ref()
            .expect("changes")[&uri];
        assert_eq!(
            edits[0].new_text,
            "  // fallow-ignore-next-line constant-parameter\n"
        );

        let stale =
            build_suppress_constant_parameter_actions(&results, &path, &uri, &cursor, "changed");
        assert!(stale.is_empty());
    }
}
