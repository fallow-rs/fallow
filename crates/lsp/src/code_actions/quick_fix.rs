use crate::diagnostics::{FIRST_LINE_RANGE, doc_link_for_code};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use fallow_engine::fix_plan::catalog::CatalogTarget;
use fallow_engine::fix_plan::exports::ExportKind;
use fallow_engine::fix_plan::{
    AppliedFix, EditPlan, FixSelection, GraphFacts, PlanRequest, plan_at,
};
use ls_types::*;
use std::path::Path;

/// Typed input for unused export quick-fix code actions.
#[derive(Clone, Copy)]
pub struct RemoveExportActionInput<'a> {
    pub results: &'a AnalysisResults,
    pub(super) root: &'a Path,
    pub file_path: &'a Path,
    pub uri: &'a Uri,
    pub cursor_range: &'a Range,
    /// The live text of the document.
    pub source: &'a str,
    /// Module graph facts used to withhold exports that other files import.
    pub graph: Option<&'a GraphFacts>,
}

impl<'a> RemoveExportActionInput<'a> {
    #[must_use]
    pub const fn new(
        results: &'a AnalysisResults,
        file_path: &'a Path,
        uri: &'a Uri,
        cursor_range: &'a Range,
        source: &'a str,
    ) -> Self {
        Self {
            results,
            file_path,
            root: file_path,
            uri,
            cursor_range,
            source,
            graph: None,
        }
    }

    #[must_use]
    pub const fn with_graph(mut self, graph: &'a GraphFacts) -> Self {
        self.graph = Some(graph);
        self
    }
}

fn selected(input: RemoveExportActionInput<'_>, root: &Path, kind: FixSelection<'_>) -> EditPlan {
    let reader = |_: &Path| Ok(input.source.as_bytes().to_vec());
    let mut request = PlanRequest::document(root, input.results, &reader, kind);
    if let Some(graph) = input.graph {
        request = request.with_graph(graph);
    }
    let cursor = input.cursor_range;
    plan_at(
        &request,
        input.file_path,
        cursor.start.line..cursor.end.line.saturating_add(1),
    )
}

pub fn build_remove_export_actions(input: RemoveExportActionInput<'_>) -> Vec<CodeActionOrCommand> {
    let plan = selected(input, input.root, FixSelection::ExportKeywords);
    let mut actions = Vec::new();
    for file in &plan.files {
        for fix in &file.fixes {
            let AppliedFix::Export {
                export,
                kind,
                edits,
            } = fix
            else {
                continue;
            };
            let Some(edit) = workspace_edit(&plan, input.uri, Some(edits)) else {
                continue;
            };
            let (noun, prefix, code) = match kind {
                ExportKind::Value => ("export", "Export", "unused-export"),
                ExportKind::Type => ("type export", "Type export", "unused-type"),
            };
            let line = export.line.saturating_sub(1);
            let col = input
                .source
                .split('\n')
                .nth(line as usize)
                .and_then(|line| line.get(..export.col as usize))
                .map_or(export.col, width);
            let range = Range::new(
                Position::new(line, col),
                Position::new(line, col.saturating_add(width(&export.export_name))),
            );
            actions.push(action(
                format!("Remove unused {noun} `{}`", export.export_name),
                edit,
                range,
                code,
                DiagnosticSeverity::HINT,
                format!("{prefix} '{}' is unused", export.export_name),
            ));
        }
    }
    actions
}

fn width(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX)
}

fn action(
    title: String,
    edit: WorkspaceEdit,
    range: Range,
    code: &str,
    severity: DiagnosticSeverity,
    message: String,
) -> CodeActionOrCommand {
    CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        edit: Some(edit),
        diagnostics: Some(vec![Diagnostic {
            range,
            code: Some(NumberOrString::String(code.to_owned())),
            code_description: doc_link_for_code(code),
            severity: Some(severity),
            source: Some("fallow".to_owned()),
            message,
            tags: Some(vec![DiagnosticTag::UNNECESSARY]),
            ..Default::default()
        }]),
        ..Default::default()
    })
}

fn workspace_edit(plan: &EditPlan, uri: &Uri, indices: Option<&[usize]>) -> Option<WorkspaceEdit> {
    if !plan.deletions.is_empty() {
        let op = DocumentChangeOperation::Op(ResourceOp::Delete(DeleteFile {
            uri: uri.clone(),
            options: Some(DeleteFileOptions {
                recursive: Some(false),
                ignore_if_not_exists: Some(true),
            }),
            annotation_id: None,
        }));
        return Some(WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(vec![op])),
            ..Default::default()
        });
    }
    let file = plan.files.first()?;
    let source = std::str::from_utf8(&file.before).ok()?;
    let mut edits = Vec::new();
    for (index, edit) in file.edits.iter().enumerate() {
        if indices.is_some_and(|ids| !ids.contains(&index)) {
            continue;
        }
        edits.push(TextEdit {
            range: Range::new(
                lsp_position(source, edit.start)?,
                lsp_position(source, edit.end)?,
            ),
            new_text: edit.replacement.clone(),
        });
    }
    Some(WorkspaceEdit {
        changes: Some([(uri.clone(), edits)].into()),
        ..Default::default()
    })
}
/// The LSP position of byte `offset` of `source`: the line counts `\n`, and
/// the character counts UTF-16 units from the start of the line.
fn lsp_position(source: &str, offset: usize) -> Option<Position> {
    let before = source.get(..offset)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    Some(Position {
        line: u32::try_from(before.matches('\n').count()).ok()?,
        character: u32::try_from(before[line_start..].encode_utf16().count()).ok()?,
    })
}

pub(super) fn delete_actions(input: RemoveExportActionInput<'_>) -> Vec<CodeActionOrCommand> {
    let plan = selected(input, input.root, FixSelection::DeleteFile);
    workspace_edit(&plan, input.uri, None)
        .map(|edit| {
            action(
                "Delete this unused file".to_owned(),
                edit,
                FIRST_LINE_RANGE,
                "unused-file",
                DiagnosticSeverity::WARNING,
                "File is not reachable from any entry point".to_owned(),
            )
        })
        .into_iter()
        .collect()
}

pub(super) fn catalog_actions(
    input: RemoveExportActionInput<'_>,
    root: &Path,
) -> Vec<CodeActionOrCommand> {
    let entries = input
        .results
        .unused_catalog_entries
        .iter()
        .map(|f| CatalogTarget::Entry(&f.entry));
    let groups = input
        .results
        .empty_catalog_groups
        .iter()
        .map(|f| CatalogTarget::Group(&f.group));
    entries
        .chain(groups)
        .filter_map(|target| {
            let (path, line) = target.location();
            if root.join(path) != input.file_path {
                return None;
            }
            let plan = selected(input, root, FixSelection::Catalog(target));
            let edit = workspace_edit(&plan, input.uri, None)?;
            let range = Range::new(Position::new(line, 0), Position::new(line, u32::MAX));
            let (title, code, message) = match target {
                CatalogTarget::Entry(entry) => (
                    catalog_entry_action_title(entry),
                    "unused-catalog-entry",
                    catalog_entry_diagnostic_message(entry),
                ),
                CatalogTarget::Group(group) => (
                    format!("Remove empty catalog group `{}`", group.catalog_name),
                    "empty-catalog-group",
                    format!(
                        "Empty catalog group: '{}' has no entries",
                        group.catalog_name
                    ),
                ),
            };
            Some(action(
                title,
                edit,
                range,
                code,
                DiagnosticSeverity::WARNING,
                message,
            ))
        })
        .collect()
}
fn catalog_entry_action_title(entry: &crate::editor::editor_results::UnusedCatalogEntry) -> String {
    if entry.catalog_name == "default" {
        format!("Remove unused catalog entry `{}`", entry.entry_name)
    } else {
        format!(
            "Remove unused catalog entry `{}` from `{}`",
            entry.entry_name, entry.catalog_name
        )
    }
}

fn catalog_entry_diagnostic_message(
    entry: &crate::editor::editor_results::UnusedCatalogEntry,
) -> String {
    if entry.catalog_name == "default" {
        format!(
            "Unused catalog entry: '{}' is not referenced by any workspace package",
            entry.entry_name
        )
    } else {
        format!(
            "Unused catalog entry: '{}' in catalog '{}' is not referenced by any workspace package",
            entry.entry_name, entry.catalog_name
        )
    }
}

#[cfg(test)]
#[path = "quick_fix_identifier_tests.rs"]
mod identifier_tests;

#[cfg(test)]
#[path = "quick_fix_withheld_tests.rs"]
mod withheld_tests;

#[cfg(test)]
use tests::{build_delete_file_actions_for_test, build_remove_export_actions_for_test};

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn build_remove_export_actions_for_test(
        results: &AnalysisResults,
        file_path: &Path,
        uri: &Uri,
        cursor_range: &Range,
        file_lines: &[&str],
    ) -> Vec<CodeActionOrCommand> {
        let source = file_lines.join("\n");
        build_remove_export_actions(RemoveExportActionInput::new(
            results,
            file_path,
            uri,
            cursor_range,
            &source,
        ))
    }

    pub(super) fn build_delete_file_actions_for_test(
        results: &AnalysisResults,
        path: &Path,
        uri: &Uri,
        range: &Range,
    ) -> Vec<CodeActionOrCommand> {
        delete_actions(RemoveExportActionInput::new(results, path, uri, range, ""))
    }
    fn build_remove_catalog_entry_actions_for_test(
        results: &AnalysisResults,
        root: &Path,
        uri: &Uri,
        range: &Range,
        lines: &[&str],
    ) -> Vec<CodeActionOrCommand> {
        let path = uri.to_file_path().unwrap();
        let source = format!("{}\n", lines.join("\n"));
        catalog_actions(
            RemoveExportActionInput::new(results, &path, uri, range, &source),
            root,
        )
        .into_iter()
        .filter(|a| unwrap_code_action(a).title.contains("catalog entry"))
        .collect()
    }
    fn build_remove_empty_catalog_group_actions_for_test(
        results: &AnalysisResults,
        root: &Path,
        uri: &Uri,
        range: &Range,
        lines: &[&str],
    ) -> Vec<CodeActionOrCommand> {
        let path = uri.to_file_path().unwrap();
        let source = format!("{}\n", lines.join("\n"));
        catalog_actions(
            RemoveExportActionInput::new(results, &path, uri, range, &source),
            root,
        )
        .into_iter()
        .filter(|a| unwrap_code_action(a).title.contains("catalog group"))
        .collect()
    }
    use std::path::PathBuf;

    use crate::editor::editor_results::{
        UnusedExport, UnusedFile, UnusedFileFinding, UnusedTypeFinding,
    };

    pub(super) fn test_root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\project")
        } else {
            PathBuf::from("/project")
        }
    }

    pub(super) fn make_range(start_line: u32, end_line: u32) -> Range {
        Range {
            start: Position {
                line: start_line,
                character: 0,
            },
            end: Position {
                line: end_line,
                character: 0,
            },
        }
    }

    pub(super) fn make_unused_export(
        path: &Path,
        name: &str,
        line: u32,
        col: u32,
    ) -> crate::editor::editor_results::UnusedExportFinding {
        crate::editor::editor_results::UnusedExportFinding::with_actions(UnusedExport {
            path: path.to_path_buf(),
            export_name: name.to_string(),
            is_type_only: false,
            line,
            col,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        })
    }

    pub(super) fn unwrap_code_action(action: &CodeActionOrCommand) -> &CodeAction {
        match action {
            CodeActionOrCommand::CodeAction(ca) => ca,
            CodeActionOrCommand::Command(_) => panic!("expected CodeAction, got Command"),
        }
    }

    #[test]
    fn no_export_actions_for_different_file() {
        let root = test_root();
        let file_a = root.join("a.ts");
        let file_b = root.join("b.ts");
        let uri_b = Uri::from_file_path(&file_b).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file_a, "foo", 1, 7));

        let lines = vec!["export const foo = 1;"];
        let actions = build_remove_export_actions_for_test(
            &results,
            &file_b,
            &uri_b,
            &make_range(0, 10),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn no_export_actions_when_cursor_outside_export_line() {
        let root = test_root();
        let file = root.join("utils.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "bar", 5, 7));

        let lines = vec!["line0", "line1", "line2", "line3", "export const bar = 2;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 2), &lines);
        assert!(actions.is_empty());
    }

    #[test]
    fn generates_action_for_unused_export_const() {
        let root = test_root();
        let file = root.join("utils.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "foo", 1, 13));

        let lines = vec!["export const foo = 42;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);

        assert_eq!(ca.title, "Remove unused export `foo`");
        assert_eq!(ca.kind, Some(CodeActionKind::QUICKFIX));

        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].range.start.character, 0);
        assert_eq!(edits[0].range.end.character, 7);
        assert_eq!(edits[0].new_text, "");
        // The file has no other import or export, so a second edit at the
        // end of the document keeps it a module.
        assert_eq!(edits[1].range.start, edits[1].range.end);
        assert_eq!(edits[1].range.start.character, 22);
        assert_eq!(edits[1].new_text, "\nexport {};");
    }

    #[test]
    fn generates_action_for_export_default() {
        let root = test_root();
        let file = root.join("component.tsx");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "default", 1, 0));

        let lines = vec!["export default function App() {}"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);

        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].range.start.character, 0);
        assert_eq!(edits[0].range.end.character, 15);
        assert_eq!(edits[0].new_text, "");
    }

    #[test]
    fn preserves_indentation_in_edit_range() {
        let root = test_root();
        let file = root.join("nested.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "helper", 2, 20));

        let lines = vec![
            "const before = 1;",
            "    export function helper() {}", // 4 spaces indent
            "const after = 2;",
        ];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(1, 1), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);

        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].range.start.line, 1);
        assert_eq!(edits[0].range.start.character, 4);
        assert_eq!(edits[0].range.end.character, 11);
    }

    #[test]
    fn handles_type_exports() {
        let root = test_root();
        let file = root.join("types.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_types
            .push(UnusedTypeFinding::with_actions(UnusedExport {
                path: file.clone(),
                export_name: "MyType".to_string(),
                is_type_only: true,
                line: 1,
                col: 12,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));

        let lines = vec!["export type MyType = string;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);

        let diags = ca.diagnostics.as_ref().unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].message, "Type export 'MyType' is unused");
        assert_eq!(
            diags[0].code,
            Some(NumberOrString::String("unused-type".to_string()))
        );
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::HINT));
        assert_eq!(diags[0].source, Some("fallow".to_string()));
        assert_eq!(diags[0].tags, Some(vec![DiagnosticTag::UNNECESSARY]));
    }

    #[test]
    fn combines_unused_exports_and_unused_types() {
        let root = test_root();
        let file = root.join("mixed.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "foo", 1, 13));
        results
            .unused_types
            .push(UnusedTypeFinding::with_actions(UnusedExport {
                path: file.clone(),
                export_name: "Bar".to_string(),
                is_type_only: true,
                line: 2,
                col: 12,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));

        let lines = vec!["export const foo = 1;", "export type Bar = string;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 1), &lines);

        assert_eq!(actions.len(), 2);

        let ca0 = unwrap_code_action(&actions[0]);
        let ca1 = unwrap_code_action(&actions[1]);

        assert_eq!(ca0.title, "Remove unused export `foo`");
        assert_eq!(ca1.title, "Remove unused type export `Bar`");

        let diag0 = &ca0.diagnostics.as_ref().unwrap()[0];
        let diag1 = &ca1.diagnostics.as_ref().unwrap()[0];
        assert!(diag0.message.starts_with("Export "));
        assert_eq!(
            diag0.code,
            Some(NumberOrString::String("unused-export".to_string()))
        );
        assert_eq!(diag0.severity, Some(DiagnosticSeverity::HINT));
        for (diagnostic, page) in [(diag0, "unused-export"), (diag1, "unused-type")] {
            let link = diagnostic.code_description.as_ref().expect("rule page");
            assert_eq!(Some(link), doc_link_for_code(page).as_ref());
        }
        assert_ne!(diag0.code_description, diag1.code_description);
        assert!(diag1.message.starts_with("Type export "));
        assert_eq!(
            diag1.code,
            Some(NumberOrString::String("unused-type".to_string()))
        );
        assert_eq!(diag1.severity, Some(DiagnosticSeverity::HINT));
    }

    #[test]
    fn skips_line_without_export_prefix() {
        let root = test_root();
        let file = root.join("odd.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "foo", 1, 0));

        let lines = vec!["const foo = 1;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);
        assert!(
            actions.is_empty(),
            "Should skip exports where line doesn't start with 'export'"
        );
    }

    #[test]
    fn handles_export_on_line_0_saturating_sub() {
        let root = test_root();
        let file = root.join("edge.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "x", 0, 7));

        let lines = vec!["export const x = 1;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn cursor_range_filters_subset_of_exports() {
        let root = test_root();
        let file = root.join("filter.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "a", 1, 7));
        results
            .unused_exports
            .push(make_unused_export(&file, "b", 3, 7));
        results
            .unused_exports
            .push(make_unused_export(&file, "c", 5, 7));

        let lines = vec![
            "export const a = 1;",
            "const used = true;",
            "export const b = 2;",
            "const also_used = false;",
            "export const c = 3;",
        ];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(2, 2), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        assert_eq!(ca.title, "Remove unused export `b`");
    }

    #[test]
    fn diagnostic_range_matches_export_name_span() {
        let root = test_root();
        let file = root.join("span.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "myLongExport", 1, 13));

        let lines = vec!["export const myLongExport = 42;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let diag = &ca.diagnostics.as_ref().unwrap()[0];

        assert_eq!(diag.range.start.line, 0);
        assert_eq!(diag.range.start.character, 13);
        assert_eq!(diag.range.end.line, 0);
        assert_eq!(diag.range.end.character, 25); // 13 + 12
    }

    #[test]
    fn handles_empty_file_lines() {
        let root = test_root();
        let file = root.join("empty.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "x", 1, 0));

        let lines: Vec<&str> = vec![];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);
        assert!(actions.is_empty());
    }

    /// Apply a single-line `TextEdit` to `line` by splicing UTF-16 code
    /// units, mirroring how an LSP client interprets `character` offsets.
    pub(super) fn apply_single_line_edit(line: &str, edit: &TextEdit) -> String {
        let units: Vec<u16> = line.encode_utf16().collect();
        let start = edit.range.start.character as usize;
        let end = edit.range.end.character as usize;
        let mut spliced = units[..start].to_vec();
        spliced.extend(edit.new_text.encode_utf16());
        spliced.extend_from_slice(&units[end..]);
        String::from_utf16(&spliced).unwrap()
    }

    #[test]
    fn handles_nbsp_indentation_with_utf16_offsets() {
        let root = test_root();
        let file = root.join("nbsp.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "helper", 1, 0));

        // U+00A0 is 2 bytes in UTF-8 but 1 UTF-16 code unit: the indent
        // width in LSP `character` units is 1, not 2.
        let lines = vec!["\u{00A0}export const helper = 1;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits[0].range.start.character, 1);
        assert_eq!(edits[0].range.end.character, 8);
        assert_eq!(
            apply_single_line_edit(lines[0], &edits[0]),
            "\u{00A0}const helper = 1;"
        );
    }

    #[test]
    fn no_delete_action_for_different_file() {
        let root = test_root();
        let file_a = root.join("a.ts");
        let file_b = root.join("b.ts");
        let uri_b = Uri::from_file_path(&file_b).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile { path: file_a }));

        let actions =
            build_delete_file_actions_for_test(&results, &file_b, &uri_b, &make_range(0, 10));
        assert!(actions.is_empty());
    }

    #[test]
    fn no_delete_action_when_cursor_not_at_line_0() {
        let root = test_root();
        let file = root.join("unused.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: file.clone(),
            }));

        let actions = build_delete_file_actions_for_test(&results, &file, &uri, &make_range(1, 5));
        assert!(actions.is_empty());
    }

    #[test]
    fn generates_delete_action_when_cursor_at_line_0() {
        let root = test_root();
        let file = root.join("unused.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: file.clone(),
            }));

        let actions = build_delete_file_actions_for_test(&results, &file, &uri, &make_range(0, 0));

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);

        assert_eq!(ca.title, "Delete this unused file");
        assert_eq!(ca.kind, Some(CodeActionKind::QUICKFIX));
    }

    #[test]
    fn delete_action_uses_document_changes_with_delete_op() {
        let root = test_root();
        let file = root.join("unused.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: file.clone(),
            }));

        let actions = build_delete_file_actions_for_test(&results, &file, &uri, &make_range(0, 0));
        let ca = unwrap_code_action(&actions[0]);

        let doc_changes = ca.edit.as_ref().unwrap().document_changes.as_ref().unwrap();

        match doc_changes {
            DocumentChanges::Operations(ops) => {
                assert_eq!(ops.len(), 1);
                match &ops[0] {
                    DocumentChangeOperation::Op(ResourceOp::Delete(del)) => {
                        assert_eq!(del.uri, uri);
                        let opts = del.options.as_ref().unwrap();
                        assert_eq!(opts.recursive, Some(false));
                        assert_eq!(opts.ignore_if_not_exists, Some(true));
                    }
                    other => panic!("expected Delete op, got: {other:?}"),
                }
            }
            other @ DocumentChanges::Edits(_) => panic!("expected Operations, got: {other:?}"),
        }
    }

    #[test]
    fn delete_action_diagnostic_has_correct_properties() {
        let root = test_root();
        let file = root.join("unused.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: file.clone(),
            }));

        let actions = build_delete_file_actions_for_test(&results, &file, &uri, &make_range(0, 0));
        let ca = unwrap_code_action(&actions[0]);

        let diags = ca.diagnostics.as_ref().unwrap();
        assert_eq!(diags.len(), 1);
        let diag = &diags[0];

        assert_eq!(diag.range, FIRST_LINE_RANGE);
        assert_eq!(diag.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(diag.source, Some("fallow".to_string()));
        assert_eq!(
            diag.code,
            Some(NumberOrString::String("unused-file".to_string()))
        );
        assert_eq!(diag.message, "File is not reachable from any entry point");
        assert_eq!(diag.tags, Some(vec![DiagnosticTag::UNNECESSARY]));
    }

    #[test]
    fn unused_file_and_unused_export_in_same_file() {
        let root = test_root();
        let file = root.join("orphan.ts");
        let uri = Uri::from_file_path(&file).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: file.clone(),
            }));
        results
            .unused_exports
            .push(make_unused_export(&file, "helper", 1, 16));

        let lines = vec!["export function helper() {}"];
        let cursor = make_range(0, 0);

        let export_actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &cursor, &lines);
        let delete_actions = build_delete_file_actions_for_test(&results, &file, &uri, &cursor);

        assert_eq!(export_actions.len(), 1);
        assert_eq!(delete_actions.len(), 1);

        let export_ca = unwrap_code_action(&export_actions[0]);
        let delete_ca = unwrap_code_action(&delete_actions[0]);
        assert!(export_ca.title.contains("Remove unused export"));
        assert!(delete_ca.title.contains("Delete"));
    }

    #[test]
    fn catalog_action_matches_physical_path_and_edits_logical_request_uri() {
        let root = test_root();
        let file = root.join("pnpm-workspace.yaml");
        let logical_uri: Uri = if cfg!(windows) {
            "file:///C%3A/symlink-root/pnpm-workspace.yaml"
                .parse()
                .unwrap()
        } else {
            "file:///symlink-root/pnpm-workspace.yaml".parse().unwrap()
        };
        let source = "packages:\n  - packages/*\ncatalog:\n  lodash: ^4.17.21\n";

        let mut results = AnalysisResults::default();
        results.unused_catalog_entries.push(
            crate::editor::editor_results::UnusedCatalogEntryFinding::with_actions(
                crate::editor::editor_results::UnusedCatalogEntry {
                    catalog_name: "default".to_string(),
                    entry_name: "lodash".to_string(),
                    hardcoded_consumers: Vec::new(),
                    path: PathBuf::from("pnpm-workspace.yaml"),
                    line: 4,
                    delegated: false,
                },
            ),
        );

        let cursor = make_range(3, 3);
        let input = RemoveExportActionInput::new(&results, &file, &logical_uri, &cursor, source);
        let actions = catalog_actions(input, &root);
        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        assert_eq!(
            changes.keys().cloned().collect::<Vec<_>>(),
            vec![logical_uri]
        );
    }

    use crate::editor::editor_results::{UnusedCatalogEntry, UnusedCatalogEntryFinding};

    fn make_catalog_entry(
        name: &str,
        catalog: &str,
        line: u32,
        consumers: Vec<PathBuf>,
    ) -> UnusedCatalogEntryFinding {
        make_catalog_entry_in_file(
            name,
            catalog,
            PathBuf::from("pnpm-workspace.yaml"),
            line,
            consumers,
        )
    }

    fn make_catalog_entry_in_file(
        name: &str,
        catalog: &str,
        path: PathBuf,
        line: u32,
        consumers: Vec<PathBuf>,
    ) -> UnusedCatalogEntryFinding {
        UnusedCatalogEntryFinding::with_actions(UnusedCatalogEntry {
            entry_name: name.to_string(),
            catalog_name: catalog.to_string(),
            path,
            line,
            hardcoded_consumers: consumers,
            delegated: false,
        })
    }

    fn workspace_yaml_uri(dir: &tempfile::TempDir) -> Uri {
        Uri::from_file_path(dir.path().join("pnpm-workspace.yaml")).unwrap()
    }

    #[test]
    fn catalog_action_uses_root_join_for_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("is-even", "default", 2, vec![]));

        let lines = vec!["catalog:", "  is-even: ^1.0.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        assert!(ca.title.contains("is-even"));
        assert_eq!(ca.kind, Some(CodeActionKind::QUICKFIX));
    }

    #[test]
    fn catalog_action_skipped_when_hardcoded_consumers_present() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results.unused_catalog_entries.push(make_catalog_entry(
            "react",
            "default",
            2,
            vec![PathBuf::from("apps/web/package.json")],
        ));

        let lines = vec!["catalog:", "  react: ^18.2.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_skips_bun_package_json_catalog_entries() {
        let dir = tempfile::tempdir().unwrap();
        let uri = Uri::from_file_path(dir.path().join("package.json")).unwrap();

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry_in_file(
                "unused",
                "default",
                PathBuf::from("package.json"),
                4,
                vec![],
            ));

        let lines = vec![
            "{",
            "  \"workspaces\": {",
            "    \"catalog\": {",
            "      \"unused\": \"^1.0.0\"",
            "    }",
            "  }",
            "}",
        ];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(3, 3),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_deletes_object_form_range() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "default", 2, vec![]));

        let lines = vec![
            "catalog:",
            "  react:",
            "    specifier: ^18.2.0",
            "    publishConfig: {}",
            "  is-even: ^1.0.0",
        ];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].range.start.line, 1);
        assert_eq!(edits[0].range.end.line, 4);
        assert_eq!(edits[0].new_text, "");
    }

    #[test]
    fn catalog_action_bails_when_entry_name_is_substring_of_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "default", 2, vec![]));

        let lines = vec!["catalog:", "  react-native: ^0.73.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert!(
            actions.is_empty(),
            "must NOT delete `react-native` when the finding reports `react`"
        );
    }

    #[test]
    fn catalog_action_bails_when_entry_name_appears_only_in_value() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "default", 2, vec![]));

        let lines = vec!["catalog:", "  description: react fork"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_handles_quoted_key_forms() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("@scope/foo", "default", 2, vec![]));

        let lines = vec!["catalog:", "  \"@scope/foo\": ^1.0.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn catalog_action_outside_cursor_range_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("is-even", "default", 3, vec![]));

        let lines = vec!["catalog:", "  is-odd: ^1.0.0", "  is-even: ^1.0.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(0, 1),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_emits_parent_rewrite_when_emptying_named_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "react17", 3, vec![]));

        let lines = vec!["catalogs:", "  react17:", "    react: ^17.0.2"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(2, 2),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(
            edits.len(),
            2,
            "must emit deletion + parent rewrite, got {} edits",
            edits.len()
        );
        assert_eq!(edits[0].range.start.line, 2);
        assert_eq!(edits[0].new_text, "");
        assert_eq!(edits[1].range.start.line, 1);
        assert_eq!(edits[1].new_text, "  react17: {}");
    }

    #[test]
    fn catalog_action_parent_rewrite_uses_utf16_character_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "日本", 3, vec![]));

        let lines = vec!["catalogs:", "  \"日本\":", "    react: ^17.0.2"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(2, 2),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[1].range.start.character, 0);
        assert_eq!(
            edits[1].range.end.character,
            lines[1].encode_utf16().count() as u32
        );
        assert_eq!(edits[1].new_text, "  \"日本\": {}");
    }

    #[test]
    fn catalog_action_no_parent_rewrite_when_siblings_remain() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("react", "react17", 3, vec![]));

        let lines = vec![
            "catalogs:",
            "  react17:",
            "    react: ^17.0.2",
            "    react-dom: ^17.0.2",
        ];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(2, 2),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let changes = ca.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(
            edits.len(),
            1,
            "react-dom remains so parent stays populated"
        );
    }

    #[test]
    fn catalog_action_emits_parent_rewrite_for_default_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .unused_catalog_entries
            .push(make_catalog_entry("is-even", "default", 2, vec![]));

        let lines = vec!["catalog:", "  is-even: ^1.0.0"];
        let actions = build_remove_catalog_entry_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );

        assert_eq!(actions.len(), 1);
        let ca = unwrap_code_action(&actions[0]);
        let edits = ca
            .edit
            .as_ref()
            .unwrap()
            .changes
            .as_ref()
            .unwrap()
            .get(&uri)
            .unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[1].new_text, "catalog: {}");
    }

    use crate::editor::editor_results::{EmptyCatalogGroup, EmptyCatalogGroupFinding};

    fn make_empty_group(name: &str, line: u32) -> EmptyCatalogGroupFinding {
        make_empty_group_in_file(name, PathBuf::from("pnpm-workspace.yaml"), line)
    }

    fn make_empty_group_in_file(name: &str, path: PathBuf, line: u32) -> EmptyCatalogGroupFinding {
        EmptyCatalogGroupFinding::with_actions(EmptyCatalogGroup {
            catalog_name: name.to_string(),
            path,
            line,
            delegated: false,
        })
    }

    #[test]
    fn empty_catalog_group_action_deletes_single_header_line() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("legacy", 3));

        let lines = vec!["catalogs:", "  react17: {}", "  legacy:"];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(2, 2),
            &lines,
        );

        assert_eq!(actions.len(), 1, "expected one action for legacy");
        let ca = unwrap_code_action(&actions[0]);
        assert_eq!(ca.title, "Remove empty catalog group `legacy`");
        assert_eq!(ca.kind, Some(CodeActionKind::QUICKFIX));

        let edit = ca.edit.as_ref().unwrap();
        let changes = edit.changes.as_ref().unwrap();
        let edits = changes.get(&uri).unwrap();
        assert_eq!(edits.len(), 1, "empty groups need only one TextEdit");
        assert_eq!(edits[0].range.start.line, 2);
        assert_eq!(edits[0].range.start.character, 0);
        assert_eq!(edits[0].range.end.line, 3);
        assert_eq!(edits[0].range.end.character, 0);
        assert_eq!(edits[0].new_text, "");

        let diag = &ca.diagnostics.as_ref().unwrap()[0];
        assert_eq!(diag.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(diag.source, Some("fallow".to_string()));
        assert_eq!(
            diag.code,
            Some(NumberOrString::String("empty-catalog-group".to_string()))
        );
        assert_eq!(diag.message, "Empty catalog group: 'legacy' has no entries");
        assert_eq!(diag.tags, Some(vec![DiagnosticTag::UNNECESSARY]));
    }

    /// The edits of each catalog action on `lines`, with the cursor on `line`.
    fn catalog_action_edits(
        results: &AnalysisResults,
        lines: &[&str],
        line: u32,
    ) -> Vec<Vec<TextEdit>> {
        let dir = tempfile::tempdir().unwrap();
        let (uri, range) = (workspace_yaml_uri(&dir), make_range(line, line));
        let mut actions =
            build_remove_catalog_entry_actions_for_test(results, dir.path(), &uri, &range, lines);
        actions.extend(build_remove_empty_catalog_group_actions_for_test(
            results,
            dir.path(),
            &uri,
            &range,
            lines,
        ));
        let edits_of = |action| {
            let edit = unwrap_code_action(action).edit.as_ref().unwrap();
            edit.changes.as_ref().unwrap()[&uri].clone()
        };
        actions.iter().map(edits_of).collect()
    }

    fn entry_results(name: &str, catalog: &str, line: u32) -> AnalysisResults {
        let mut results = AnalysisResults::default();
        let entry = make_catalog_entry(name, catalog, line, vec![]);
        results.unused_catalog_entries.push(entry);
        results
    }

    fn group_results(name: &str, line: u32) -> AnalysisResults {
        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group(name, line));
        results
    }

    #[test]
    fn empty_catalog_group_action_deletes_every_line_of_the_group() {
        let lines = [
            "catalogs:",
            "  old: !!map {",
            "    }",
            "  ui:",
            "    react: ^18",
        ];
        let actions = catalog_action_edits(&group_results("old", 2), &lines, 1);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].len(), 1);
        assert_eq!(actions[0][0].range.start.line, 1);
        assert_eq!(actions[0][0].range.end.line, 3);
    }

    #[test]
    fn empty_catalog_group_action_skipped_when_live_group_has_children() {
        let lines = ["catalogs:", "  legacy:", "    react: ^18"];
        let actions = catalog_action_edits(&group_results("legacy", 2), &lines, 1);
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_skipped_when_other_catalog_owns_the_key() {
        let lines = ["catalogs:", "  react18:", "    react: ^18"];
        let actions = catalog_action_edits(&entry_results("react", "react17", 3), &lines, 2);
        assert!(actions.is_empty());
    }

    #[test]
    fn catalog_action_parent_rewrite_goes_before_inline_comment() {
        let lines = ["catalogs:", "  ui: # pinned versions", "    react: ^18"];
        let actions = catalog_action_edits(&entry_results("react", "ui", 3), &lines, 2);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].len(), 2);
        assert_eq!(actions[0][1].new_text, "  ui: {} # pinned versions");
    }

    #[test]
    fn catalog_action_keeps_the_comment_above_an_unused_entry() {
        let lines = ["catalog:", "  # note", "  react: ^18", "  vue: ^3"];
        let actions = catalog_action_edits(&entry_results("react", "default", 3), &lines, 2);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].len(), 1);
        let edit = &actions[0][0];
        assert_eq!(
            edit.range,
            Range::new(Position::new(2, 0), Position::new(3, 0))
        );
        assert!(edit.new_text.is_empty());
    }

    #[test]
    fn catalog_action_deletes_object_entry_with_blank_line() {
        let lines = [
            "catalog:",
            "  react:",
            "",
            "    specifier: ^18",
            "  vue: ^3",
        ];
        let actions = catalog_action_edits(&entry_results("react", "default", 2), &lines, 1);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].len(), 1);
        assert_eq!(actions[0][0].range.start.line, 1);
        assert_eq!(actions[0][0].range.end.line, 4);
    }

    #[test]
    fn empty_catalog_group_action_skips_bun_package_json_groups() {
        let dir = tempfile::tempdir().unwrap();
        let uri = Uri::from_file_path(dir.path().join("package.json")).unwrap();

        let mut results = AnalysisResults::default();
        results.empty_catalog_groups.push(make_empty_group_in_file(
            "empty",
            PathBuf::from("package.json"),
            4,
        ));

        let lines = vec![
            "{",
            "  \"workspaces\": {",
            "    \"catalogs\": {",
            "      \"empty\": {}",
            "    }",
            "  }",
            "}",
        ];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(3, 3),
            &lines,
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn empty_catalog_group_action_skips_when_uri_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let other_uri = Uri::from_file_path(dir.path().join("not-the-workspace.yaml")).unwrap();

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("legacy", 3));

        let lines = vec!["catalogs:", "  react17: {}", "  legacy:"];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &other_uri,
            &make_range(0, 100),
            &lines,
        );
        assert!(actions.is_empty(), "must not offer fix for unrelated URI");
    }

    #[test]
    fn empty_catalog_group_action_skips_when_outside_cursor_range() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("legacy", 3));

        let lines = vec!["catalogs:", "  react17: {}", "  legacy:"];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(0, 0),
            &lines,
        );
        assert!(
            actions.is_empty(),
            "must not offer fix when cursor is outside the finding's line"
        );
    }

    #[test]
    fn empty_catalog_group_action_skips_when_prefix_collision() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("react17", 2));

        let lines = vec!["catalogs:", "  react18:"];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert!(
            actions.is_empty(),
            "anchored match must reject `react17` finding when line says `react18:`"
        );
    }

    #[test]
    fn empty_catalog_group_action_handles_quoted_names() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("@scope/legacy", 2));

        let lines = vec!["catalogs:", "  \"@scope/legacy\":"];
        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(1, 1),
            &lines,
        );
        assert_eq!(actions.len(), 1, "quoted catalog names must match");
        let ca = unwrap_code_action(&actions[0]);
        assert!(ca.title.contains("@scope/legacy"));
    }

    #[test]
    fn empty_catalog_group_action_short_circuits_on_empty_file_lines() {
        let dir = tempfile::tempdir().unwrap();
        let uri = workspace_yaml_uri(&dir);

        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(make_empty_group("legacy", 3));

        let actions = build_remove_empty_catalog_group_actions_for_test(
            &results,
            dir.path(),
            &uri,
            &make_range(0, 100),
            &[],
        );
        assert!(actions.is_empty());
    }

    #[test]
    fn build_remove_export_actions_skips_substring_collision() {
        let root = test_root();
        let file = root.join("src/utils.ts");
        let uri = Uri::from_file_path(&file).unwrap();
        let mut results = AnalysisResults::default();
        results.unused_exports.push(make_unused_export(
            &file, "foo", 1, // 1-based
            7,
        ));
        let lines = vec!["export const foobar = 1;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);
        assert!(
            actions.is_empty(),
            "expected zero actions when cached name only matches as a substring",
        );
    }

    #[test]
    fn build_remove_export_actions_skips_value_reference_collision() {
        let root = test_root();
        let file = root.join("src/utils.ts");
        let uri = Uri::from_file_path(&file).unwrap();
        let mut results = AnalysisResults::default();
        results.unused_exports.push(make_unused_export(
            &file, "foo", 1, // 1-based
            7,
        ));
        let lines = vec!["export const bar = foo;"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);
        assert!(
            actions.is_empty(),
            "expected zero actions when cached name appears as a value, not a declaration",
        );
    }

    #[test]
    fn build_remove_export_actions_skips_reexport_block() {
        let root = test_root();
        let file = root.join("src/utils.ts");
        let uri = Uri::from_file_path(&file).unwrap();
        let mut results = AnalysisResults::default();
        results.unused_exports.push(make_unused_export(
            &file, "foo", 1, // 1-based
            9,
        ));
        let lines = vec!["export { foo } from './bar';"];
        let actions =
            build_remove_export_actions_for_test(&results, &file, &uri, &make_range(0, 0), &lines);
        assert!(
            actions.is_empty(),
            "expected zero actions on re-export blocks (action's output would be a syntax error)",
        );
    }

    #[test]
    fn build_remove_export_actions_withholds_export_with_retained_unread_import() {
        let root = test_root();
        let file = root.join("src/lib.ts");
        let importer = root.join("src/index.ts");
        let uri = Uri::from_file_path(&file).unwrap();
        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(make_unused_export(&file, "ghost", 1, 13));
        let graph = GraphFacts {
            re_exports: Vec::new(),
            imports: vec![fallow_engine::module_graph::NamedImport {
                path: importer,
                source_path: file.clone(),
                imported_name: "ghost".to_string(),
                local_name: "ghost".to_string(),
                target: fallow_engine::module_graph::ImportTarget::Value,
            }],
            package_imports: Vec::new(),
            project_locals: Vec::new(),
            hidden_readers: fallow_engine::fix_plan::HiddenReaders::new(),
        };
        let source = "export const ghost = 1;\n";
        let range = make_range(0, 0);
        let input =
            RemoveExportActionInput::new(&results, &file, &uri, &range, source).with_graph(&graph);
        let actions = build_remove_export_actions(input);
        assert!(
            actions.is_empty(),
            "quick fix must be withheld while another file imports `ghost`"
        );
    }
}
