mod absent_props;
mod constant_parameters;
mod line_suppression;
mod low_signal_tests;
mod missing_unique_constraints;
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
    only: Option<&'a [CodeActionKind]>,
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
            only: None,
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
    /// Filter returned code actions against `CodeActionContext.only`.
    #[must_use]
    pub const fn with_only(mut self, only: Option<&'a [CodeActionKind]>) -> Self {
        self.only = only;
        self
    }
}

/// Whether `only` allows a code action with `action_kind`.
///
/// Follows the LSP hierarchical `CodeActionKind` matching rules: `None` or an
/// empty list accepts all kinds, an empty kind string matches all kinds, and a
/// requested kind matches the same kind or a dotted sub-kind.
#[must_use]
pub fn code_action_kind_matches(
    only: Option<&[CodeActionKind]>,
    action_kind: &CodeActionKind,
) -> bool {
    let Some(only) = only else {
        return true;
    };
    if only.is_empty() {
        return true;
    }
    let emitted = action_kind.as_str();
    only.iter().any(|requested| {
        let requested = requested.as_str();
        requested.is_empty()
            || emitted == requested
            || emitted
                .strip_prefix(requested)
                .is_some_and(|rest| rest.starts_with('.'))
    })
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
        only,
    } = input;
    if !code_action_kind_matches(only, &CodeActionKind::QUICKFIX) {
        return None;
    }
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
        && results.unused_return_keys.is_empty()
        && results.unused_argument_keys.is_empty()
        && results.absent_component_slots.is_empty()
        && results.absent_component_listeners.is_empty()
        && results.namespace_escapes.is_empty()
        && results.test_only_exports.is_empty()
        && results.low_signal_tests.is_empty()
        && results.missing_unique_constraints.is_empty()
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
    actions.extend(document.suppress_lines(
        fallow_types::rules::Rule::UnusedReturnKey,
        &results.unused_return_keys,
        |finding| (&finding.key.path, finding.key.line),
        |finding, anchor| {
            let key = &finding.key;
            let source = anchor.content.get(key.col as usize..)?;
            source
                .starts_with(finding.spelling.as_deref().unwrap_or(&key.key_name))
                .then(|| line_suppression::Suppression {
                    title: format!(
                        "Keep the returned key '{}' of '{}' (suppress on this line)",
                        key.key_name, key.function_name
                    ),
                    diagnostic: crate::diagnostics::unused_return_keys::diagnostic(
                        finding,
                        &mut crate::position::PositionMapper::default(),
                    ),
                })
        },
    ));
    actions.extend(document.suppress_lines(
        fallow_types::rules::Rule::UnusedArgumentKey,
        &results.unused_argument_keys,
        |finding| (&finding.key.path, finding.key.line),
        |finding, anchor| {
            let key = &finding.key;
            let source = anchor.content.get(key.col as usize..)?;
            // The position is the declared property, or the parameter.
            let declared = source.trim_start_matches(['\'', '"']);
            let parameter = key.parameter_name.as_deref().unwrap_or("{");
            (declared.starts_with(&key.key_name) || source.starts_with(parameter)).then(|| {
                line_suppression::Suppression {
                    title: format!(
                        "Keep the argument key '{}' of '{}' (suppress on this line)",
                        key.key_name, key.function_name
                    ),
                    diagnostic: crate::diagnostics::unused_argument_keys::diagnostic(
                        finding,
                        &mut crate::position::PositionMapper::default(),
                    ),
                }
            })
        },
    ));
    actions.extend(vue_component_actions(results, &document));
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
        .extend(missing_unique_constraints::missing_unique_constraint_actions(results, &document));
    actions
}

/// The suppressions of a slot and an event that no caller of a Vue component
/// uses.
fn vue_component_actions(
    results: &AnalysisResults,
    document: &SavedDocument<'_>,
) -> Vec<CodeActionOrCommand> {
    let mut actions = document.suppress_markup_lines(
        fallow_types::rules::Rule::AbsentComponentSlot,
        &results.absent_component_slots,
        |finding| (&finding.slot.path, finding.slot.line),
        |finding, anchor| {
            let slot = &finding.slot;
            anchor
                .content
                .get(slot.col as usize..)?
                .starts_with("<slot")
                .then(|| line_suppression::Suppression {
                    title: format!(
                        "Keep the slot '{}' of '{}' (suppress on this line)",
                        slot.slot_name, slot.component_name
                    ),
                    diagnostic: crate::diagnostics::absent_component_slots::diagnostic(
                        finding,
                        &mut crate::position::PositionMapper::default(),
                    ),
                })
        },
    );
    actions.extend(document.suppress_lines(
        fallow_types::rules::Rule::AbsentComponentListener,
        &results.absent_component_listeners,
        |finding| (&finding.listener.path, finding.listener.line),
        |finding, anchor| {
            let listener = &finding.listener;
            // The position is the event key, its call signature, or its string.
            anchor
                .content
                .get(listener.col as usize..)?
                .contains(listener.emit_name.as_str())
                .then(|| line_suppression::Suppression {
                    title: format!(
                        "Keep the event '{}' of '{}' (suppress on this line)",
                        listener.emit_name, listener.component_name
                    ),
                    diagnostic: crate::diagnostics::absent_component_listeners::diagnostic(
                        finding,
                        &mut crate::position::PositionMapper::default(),
                    ),
                })
        },
    ));
    actions
}

#[cfg(test)]
mod only_filter_tests {
    use super::*;
    use crate::editor::editor_results::{UnusedExport, UnusedExportFinding};

    fn sample_results(file: &Path) -> AnalysisResults {
        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: file.to_path_buf(),
                export_name: "unused".to_string(),
                is_type_only: false,
                line: 1,
                col: 13,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        results
    }

    #[test]
    fn code_action_kind_matching_respects_only_filter() {
        let quickfix = CodeActionKind::QUICKFIX;
        let refactor = CodeActionKind::REFACTOR;
        let sub_quickfix = CodeActionKind::new("quickfix.removeExport");

        assert!(code_action_kind_matches(None, &quickfix));
        assert!(code_action_kind_matches(Some(&[]), &quickfix));
        assert!(code_action_kind_matches(
            Some(&[CodeActionKind::EMPTY]),
            &quickfix
        ));
        assert!(code_action_kind_matches(
            Some(std::slice::from_ref(&quickfix)),
            &quickfix
        ));
        assert!(code_action_kind_matches(
            Some(&[refactor.clone(), quickfix.clone()]),
            &quickfix
        ));
        assert!(!code_action_kind_matches(
            Some(std::slice::from_ref(&refactor)),
            &quickfix
        ));
        assert!(!code_action_kind_matches(
            Some(std::slice::from_ref(&sub_quickfix)),
            &quickfix
        ));
        assert!(code_action_kind_matches(
            Some(std::slice::from_ref(&quickfix)),
            &sub_quickfix
        ));
    }

    #[test]
    fn build_code_action_response_filters_by_context_only() {
        let file = if cfg!(windows) {
            std::path::PathBuf::from(r"C:\project\src\mod.ts")
        } else {
            std::path::PathBuf::from("/project/src/mod.ts")
        };
        let uri = Uri::from_file_path(&file).expect("file URI");
        let results = sample_results(&file);
        let source = "export const unused = 1;";
        let lines = [source];
        let range = Range::new(Position::new(0, 0), Position::new(0, 10));

        let build = |only: Option<&[CodeActionKind]>| {
            build_code_action_response(
                CodeActionInput::new(
                    &results,
                    None,
                    &file,
                    &uri,
                    &range,
                    DocumentText::new(source, &lines),
                )
                .with_only(only),
            )
        };

        assert!(build(None).is_some());
        assert!(build(Some(&[])).is_some());
        assert!(build(Some(&[CodeActionKind::QUICKFIX])).is_some());
        assert!(build(Some(&[CodeActionKind::REFACTOR, CodeActionKind::QUICKFIX])).is_some());
        assert!(build(Some(&[CodeActionKind::REFACTOR])).is_none());
    }
}
