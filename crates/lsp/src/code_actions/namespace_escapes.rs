//! Line-level suppression of namespace escapes.

use super::line_suppression::{SavedDocument, Suppression};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::{
    diagnostics::namespace_escapes::namespace_escape_diagnostic, position::PositionMapper,
};
use fallow_types::rules::Rule;
use ls_types::CodeActionOrCommand;
#[cfg(test)]
use ls_types::{Position, Range, Uri};
use std::path::Path;

/// The comment goes above the import line.
pub(super) fn namespace_escape_actions(
    results: &AnalysisResults,
    root: &Path,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut mapper = PositionMapper::default();
    document.suppress_lines(
        Rule::NamespaceEscape,
        &results.namespace_escapes,
        |finding| (&finding.escape.path, finding.escape.line),
        |finding, anchor| {
            let name = finding.escape.local_name.as_str();
            anchor.content.contains(name).then(|| Suppression {
                title: format!("Keep namespace '{name}' as a whole object (suppress on this line)"),
                diagnostic: namespace_escape_diagnostic(finding, root, &mut mapper),
            })
        },
    )
}

/// Open the saved file and build the actions of this rule only.
#[cfg(test)]
fn build_suppress_namespace_escape_actions(
    results: &AnalysisResults,
    root: &Path,
    file_path: &Path,
    uri: &Uri,
    cursor: &Range,
    live_source: &str,
) -> Vec<CodeActionOrCommand> {
    SavedDocument::open(file_path, uri, cursor, live_source).map_or_else(Vec::new, |document| {
        namespace_escape_actions(results, root, &document)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::editor_results::{
        NamespaceEscape, NamespaceEscapeFinding, NamespaceEscapeReason,
    };

    fn escape(path: std::path::PathBuf, module: std::path::PathBuf) -> NamespaceEscapeFinding {
        NamespaceEscapeFinding::with_actions(NamespaceEscape {
            path,
            line: 2,
            col: 9,
            local_name: "Formats".to_string(),
            module,
            hidden_exports: 2,
            reason: NamespaceEscapeReason::WholeObjectUse,
        })
    }

    #[test]
    fn offers_a_comment_above_the_import_line() {
        let project = tempfile::tempdir().expect("project");
        let path = project.path().join("app.ts");
        let source = "// header\n  import * as Formats from './formats';\n";
        std::fs::write(&path, source).expect("source");
        let mut results = AnalysisResults::default();
        results
            .namespace_escapes
            .push(escape(path.clone(), project.path().join("formats.ts")));
        let uri = Uri::from_file_path(&path).expect("uri");
        let cursor = Range {
            start: Position {
                line: 1,
                character: 0,
            },
            end: Position {
                line: 1,
                character: 0,
            },
        };
        let actions = build_suppress_namespace_escape_actions(
            &results,
            project.path(),
            &path,
            &uri,
            &cursor,
            source,
        );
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
        assert_eq!(edits[0].range.start, Position::new(1, 0));
        assert_eq!(
            edits[0].new_text,
            "  // fallow-ignore-next-line namespace-escape\n"
        );
        let diagnostics = action.diagnostics.as_ref().expect("diagnostics");
        assert_eq!(
            diagnostics[0].message,
            "namespace Formats is used as a whole value; 2 exports of formats.ts are not checked"
        );

        let stale = build_suppress_namespace_escape_actions(
            &results,
            project.path(),
            &path,
            &uri,
            &cursor,
            "changed",
        );
        assert!(stale.is_empty());
    }

    #[test]
    fn offers_nothing_outside_the_cursor_lines() {
        let project = tempfile::tempdir().expect("project");
        let path = project.path().join("app.ts");
        let source = "// header\nimport * as Formats from './formats';\n";
        std::fs::write(&path, source).expect("source");
        let mut results = AnalysisResults::default();
        results
            .namespace_escapes
            .push(escape(path.clone(), project.path().join("formats.ts")));
        let uri = Uri::from_file_path(&path).expect("uri");
        let actions = build_suppress_namespace_escape_actions(
            &results,
            project.path(),
            &path,
            &uri,
            &Range::default(),
            source,
        );
        assert!(actions.is_empty());
    }
}
