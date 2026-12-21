mod absent_props;
mod constant_parameters;
mod line_suppression;
mod low_signal_tests;
mod namespace_escapes;
mod quick_fix;
mod suppress;
mod test_only_exports;
#[cfg(test)]
#[path = "quick_fix_unicode_span_oracle.rs"]
mod unicode_span_oracle;

use std::path::Path;

use crate::editor::EditorAnalysisResults as AnalysisResults;
use line_suppression::SavedDocument;
use ls_types::*;

#[cfg(test)]
pub use absent_props::build_suppress_absent_prop_actions;
pub use quick_fix::*;
pub use suppress::*;

/// The text of the document of a code action request, as one string and as
/// its lines.
#[derive(Clone, Copy)]
pub struct DocumentText<'a> {
    pub source: &'a str,
    pub lines: &'a [&'a str],
}

impl<'a> DocumentText<'a> {
    #[must_use]
    pub const fn new(source: &'a str, lines: &'a [&'a str]) -> Self {
        Self { source, lines }
    }
}

#[derive(Clone, Copy)]
pub struct CodeActionInput<'a> {
    results: &'a AnalysisResults,
    root: Option<&'a Path>,
    file_path: &'a Path,
    uri: &'a Uri,
    range: &'a Range,
    file_lines: &'a [&'a str],
    source: &'a str,
    current_source: Option<&'a str>,
    graph: Option<&'a fallow_engine::fix_plan::GraphFacts>,
}

impl<'a> CodeActionInput<'a> {
    #[must_use]
    pub const fn new(
        results: &'a AnalysisResults,
        root: Option<&'a Path>,
        file_path: &'a Path,
        uri: &'a Uri,
        range: &'a Range,
        document: DocumentText<'a>,
    ) -> Self {
        Self {
            results,
            root,
            file_path,
            uri,
            range,
            file_lines: document.lines,
            source: document.source,
            current_source: None,
            graph: None,
        }
    }
    /// Supply the module graph facts so single-document export removals
    /// withhold exports that other files still import or re-export.
    #[must_use]
    pub const fn with_graph(mut self, graph: &'a fallow_engine::fix_plan::GraphFacts) -> Self {
        self.graph = Some(graph);
        self
    }
    /// Enable the actions that put a line of the last run onto the document:
    /// the suppress actions for candidates and security findings. The caller
    /// passes the source only when the buffer has the content that the run
    /// read, so the line of a finding is the line in the buffer.
    #[must_use]
    pub const fn with_current_source(mut self, source: &'a str) -> Self {
        self.current_source = Some(source);
        self
    }
}

#[must_use]
pub fn build_code_action_response(input: CodeActionInput<'_>) -> Option<CodeActionResponse> {
    let CodeActionInput {
        results,
        root,
        file_path,
        uri,
        range,
        file_lines,
        source,
        current_source,
        graph,
    } = input;
    let mut document = RemoveExportActionInput::new(results, file_path, uri, range, source);
    document.root = root.unwrap_or(file_path);
    if let Some(graph) = graph {
        document = document.with_graph(graph);
    }
    let mut actions = build_remove_export_actions(document);
    actions.extend(quick_fix::delete_actions(document));
    if let Some(root) = root {
        actions.extend(quick_fix::catalog_actions(document, root));
    }

    if let Some(source) = current_source {
        actions.extend(line_suppression_actions(
            results, root, file_path, uri, range, source,
        ));
        actions.extend(build_suppress_security_actions(
            SuppressSecurityActionInput::new(results, file_path, uri, range, file_lines),
        ));
    }

    (!actions.is_empty()).then_some(actions)
}

/// Offer the `fallow-ignore-next-line` actions of each rule that reports a
/// line. The saved file is read once, and only when a rule has a finding.
fn line_suppression_actions(
    results: &AnalysisResults,
    root: Option<&Path>,
    file_path: &Path,
    uri: &Uri,
    range: &Range,
    source: &str,
) -> Vec<CodeActionOrCommand> {
    if results.absent_component_props.is_empty()
        && results.constant_parameters.is_empty()
        && results.namespace_escapes.is_empty()
        && results.test_only_exports.is_empty()
        && results.low_signal_tests.is_empty()
    {
        return Vec::new();
    }
    let Some(document) = SavedDocument::open(file_path, uri, range, source) else {
        return Vec::new();
    };
    let mut actions = absent_props::absent_prop_actions(results, &document);
    actions.extend(constant_parameters::constant_parameter_actions(
        results, &document,
    ));
    if let Some(root) = root {
        actions.extend(namespace_escapes::namespace_escape_actions(
            results, root, &document,
        ));
    }
    actions.extend(test_only_exports::test_only_export_actions(
        results, &document,
    ));
    actions.extend(low_signal_tests::low_signal_test_actions(
        results, &document,
    ));
    actions
}
