mod absent_props;
mod constant_parameters;
mod low_signal_tests;
mod namespace_escapes;
mod quick_fix;
mod suppress;
mod test_only_exports;
#[cfg(test)]
#[path = "quick_fix_unicode_span_oracle.rs"]
mod unicode_span_oracle;

use std::path::Path;

use fallow_api::EditorAnalysisResults as AnalysisResults;
use ls_types::*;

pub use absent_props::*;
pub use constant_parameters::*;
pub use low_signal_tests::*;
pub use namespace_escapes::*;
pub use quick_fix::*;
pub use suppress::*;
pub use test_only_exports::*;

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
        }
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
    } = input;
    let mut actions = Vec::new();

    actions.extend(build_remove_export_actions(RemoveExportActionInput::new(
        results, file_path, uri, range, source,
    )));
    actions.extend(build_delete_file_actions(DeleteFileActionInput::new(
        results, file_path, uri, range,
    )));

    if let Some(root) = root {
        actions.extend(build_remove_catalog_entry_actions(
            CatalogEntryActionInput::new(results, root, uri, range, file_lines),
        ));
        actions.extend(build_remove_empty_catalog_group_actions(
            EmptyCatalogGroupActionInput::new(results, root, uri, range, file_lines),
        ));
    }

    if let Some(source) = current_source {
        actions.extend(build_suppress_absent_prop_actions(
            results, file_path, uri, range, source,
        ));
        actions.extend(build_suppress_constant_parameter_actions(
            results, file_path, uri, range, source,
        ));
        if let Some(root) = root {
            actions.extend(build_suppress_namespace_escape_actions(
                results, root, file_path, uri, range, source,
            ));
        }
        actions.extend(build_suppress_test_only_export_actions(
            results, file_path, uri, range, source,
        ));
        actions.extend(build_suppress_low_signal_test_actions(
            results, file_path, uri, range, source,
        ));
        actions.extend(build_suppress_security_actions(
            SuppressSecurityActionInput::new(results, file_path, uri, range, file_lines),
        ));
    }

    (!actions.is_empty()).then_some(actions)
}
