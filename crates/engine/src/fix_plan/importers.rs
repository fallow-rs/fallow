//! The import bindings of the exports that `fallow fix` removes.
//!
//! The analysis does not count an import binding that its file never reads
//! as a use, so the export that it names can be unused. The removal of the
//! export then also removes each such binding, and stays withheld while one
//! of these bindings cannot go (issue #5822).

use std::path::{Path, PathBuf};

use crate::import_bindings::{
    ImportBinding, ImportBindingKind, ImportDeclarationBindings, import_bindings,
};
use crate::module_graph::NamedImport;
use fallow_config::OutputFormat;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::erased_imports::ErasedImports;
use super::super::export_list::ListRewriteOutcome;

use super::super::plan::{FixPlan, skip_generated_source};
use super::super::{QueueOutcome, SourceEdit, line_deletions, line_edit, read_source_snapshot};
use super::{ExportFixInput, FileExportPlan};

/// The `(source path, export name)` of each planned removal that the run
/// keeps because a file imports it with a binding that cannot go.
pub(super) type KeptImports = FxHashSet<(PathBuf, String)>;

/// The number of planned removals and of unread imports of each importer at
/// its last check.
///
/// Both numbers only go down during a run, so equal numbers mean that the
/// importer needs no new check. Each check parses the file.
#[derive(Default)]
pub(super) struct CheckedImporters(FxHashMap<PathBuf, (usize, usize)>);

impl CheckedImporters {
    /// Record the check of `path`. `false` when the last check was equal.
    fn needs_check(&mut self, path: &Path, removals: usize, unread: usize) -> bool {
        self.0.insert(path.to_path_buf(), (removals, unread)) != Some((removals, unread))
    }
}

/// The local names of the unread import bindings to remove, for each
/// importer that has export removals of its own.
type UnreadByFile<'p> = FxHashMap<&'p Path, Vec<String>>;

/// The import bindings that read a planned removal, grouped by the
/// importing file, in path order.
fn planned_imports_by_file<'i>(
    imports: &'i [NamedImport],
    file_plans: &[FileExportPlan<'_>],
) -> Vec<(&'i Path, Vec<&'i NamedImport>)> {
    let planned: FxHashSet<(&Path, &str)> = file_plans
        .iter()
        .flat_map(|file_plan| {
            file_plan
                .fixes
                .iter()
                .map(|fix| (file_plan.path, fix.export_name.as_str()))
        })
        .collect();
    let mut by_file: FxHashMap<&Path, Vec<&NamedImport>> = FxHashMap::default();
    for import in imports {
        if planned.contains(&(import.source_path.as_path(), import.imported_name.as_str())) {
            by_file
                .entry(import.path.as_path())
                .or_default()
                .push(import);
        }
    }
    super::super::in_path_order(by_file)
}

/// The import removals that remove each binding of `imports` that the file
/// at `path` never reads, or `None` when the file has no analysed text to
/// edit.
fn importer_removals(
    input: &mut ExportFixInput<'_, '_, '_>,
    erased: &ErasedImports<'_>,
    path: &Path,
    imports: &[&NamedImport],
) -> Option<(String, super::super::EncodingMetadata, Vec<ImportRemoval>)> {
    let (content, meta) = read_source_snapshot(input.root, path, input.hashes, input.plan)?;
    if skip_generated_source(input.root, path, &content, input.plan) {
        return None;
    }
    let unread: FxHashMap<String, usize> = imports
        .iter()
        .map(|import| (import.local_name.clone(), 0))
        .collect();
    let removals = plan_import_removals_with_list_values(
        path,
        &content,
        meta.line_ending,
        &unread,
        ListReads {
            value_locals: &FxHashSet::default(),
            loads_no_module: &|specifier, locals| {
                let targets: Vec<_> = locals
                    .iter()
                    .map(|local| erased.import_target(path, local))
                    .collect();
                erased.loads_no_module(path, specifier, &targets)
            },
        },
    );
    Some((content, meta, removals))
}

/// The `(source path, export name)` of each planned removal that a file
/// without removals of its own imports with a binding that it never reads and
/// that the fixer cannot remove.
///
/// Another binding that the file reads names a different declaration of the
/// same name, such as a type with the name of the removed value, because the
/// analysis counts each read as a use. Such a binding stays and holds
/// nothing back. A file that does not parse, or a Vue, Svelte or Astro file,
/// holds back each removal that it imports.
pub(super) fn unremovable_imports_of_unplanned_files(
    input: &mut ExportFixInput<'_, '_, '_>,
    erased: &ErasedImports<'_>,
    file_plans: &[FileExportPlan<'_>],
    checked: &mut CheckedImporters,
) -> KeptImports {
    let mut kept = FxHashSet::default();
    for (path, imports) in imports_of_unplanned_files(input.imports, file_plans) {
        if !checked.needs_check(path, 0, imports.len()) {
            continue;
        }
        let Some((content, _, removals)) = importer_removals(input, erased, path, &imports) else {
            kept.extend(imports.iter().map(|import| source_export(import)));
            continue;
        };
        let unread = imports
            .iter()
            .map(|import| (import.local_name.clone(), 0))
            .collect();
        let blocked = blocked_bindings(path, &content, &unread, removals);
        kept.extend(
            imports
                .iter()
                .filter(|import| {
                    blocked
                        .as_ref()
                        .is_none_or(|names| names.contains(&import.local_name))
                })
                .map(|import| source_export(import)),
        );
    }
    kept
}

/// The `(source path, export name)` of each planned removal that depends on
/// an import binding that the fixer cannot remove from one of `file_plans`.
///
/// Two kinds of binding hold a removal back when they cannot go: a binding
/// that its file never reads, and a binding that only the removed export list
/// specifiers of its file read. Such a binding holds back the export that it
/// names, and each of these specifiers.
pub(super) fn unremovable_imports_of_planned_files(
    all_imports: &[NamedImport],
    erased: &ErasedImports<'_>,
    file_plans: &mut [FileExportPlan<'_>],
    checked: &mut CheckedImporters,
) -> KeptImports {
    let mut kept = FxHashSet::default();
    let mut unread_by_file = unread_imports_of_planned_files(all_imports, file_plans);
    let mut imports_by_importer: FxHashMap<&Path, Vec<&NamedImport>> = FxHashMap::default();
    for import in all_imports {
        imports_by_importer
            .entry(import.path.as_path())
            .or_default()
            .push(import);
    }
    for file_plan in file_plans {
        let unread = unread_by_file.get(file_plan.path).map_or(0, Vec::len);
        if !checked.needs_check(file_plan.path, file_plan.fixes.len(), unread) {
            continue;
        }
        let rewrites = super::rewrite_list_statements(&file_plan.lists, &mut file_plan.fixes);
        let (mut references, _) = removed_list_references(file_plan, &rewrites);
        for local in unread_by_file
            .get(file_plan.path)
            .map_or(&[][..], Vec::as_slice)
        {
            references.entry(local.clone()).or_insert(0);
        }
        if references.is_empty() {
            continue;
        }
        let removals = plan_file_import_removals(file_plan, erased, &rewrites, &mut unread_by_file);
        let blocked = blocked_bindings(file_plan.path, &file_plan.content, &references, removals);
        kept.extend(
            imports_by_importer
                .get(file_plan.path)
                .into_iter()
                .flatten()
                .filter(|import| match &blocked {
                    Some(names) => names.contains(&import.local_name),
                    None => references.contains_key(&import.local_name),
                })
                .map(|import| source_export(import)),
        );
        let Some(blocked) = blocked else { continue };
        for outcome in rewrites.values() {
            for (exported, local) in outcome.removed.iter().zip(&outcome.removed_locals) {
                if blocked.contains(local) {
                    kept.insert((file_plan.path.to_path_buf(), exported.clone()));
                }
            }
        }
    }
    kept
}

/// The `(source path, export name)` that `import` names.
fn source_export(import: &NamedImport) -> (PathBuf, String) {
    (import.source_path.clone(), import.imported_name.clone())
}

/// The names of `removed_references` that stay imported without a use after
/// `removals`, or `None` when the import bindings of the file are unknown.
///
/// `removed_references` holds, for each local name, the number of its
/// references that the run removes.
fn blocked_bindings(
    path: &Path,
    content: &str,
    removed_references: &FxHashMap<String, usize>,
    removals: Vec<ImportRemoval>,
) -> Option<FxHashSet<String>> {
    let found = import_bindings(path, content)?;
    let removed: FxHashSet<String> = removals.into_iter().flat_map(|r| r.names).collect();
    Some(
        removed_references
            .iter()
            .filter(|(local, count)| {
                found.reference_counts.get(*local) == Some(*count) && !removed.contains(*local)
            })
            .map(|(local, _)| local.clone())
            .collect(),
    )
}

/// The import bindings of the planned removals in each importer that is not
/// one of `file_plans`.
fn imports_of_unplanned_files<'i>(
    imports: &'i [NamedImport],
    file_plans: &[FileExportPlan<'_>],
) -> Vec<(&'i Path, Vec<&'i NamedImport>)> {
    let planned_files: FxHashSet<&Path> =
        file_plans.iter().map(|file_plan| file_plan.path).collect();
    let mut by_file = planned_imports_by_file(imports, file_plans);
    by_file.retain(|(path, _)| !planned_files.contains(path));
    by_file
}

/// The local names of the import bindings of the planned removals in each
/// importer that is one of `file_plans`.
///
/// Its export list rewrite can remove other bindings of the same import
/// declaration, so the caller plans both in one removal.
pub(super) fn unread_imports_of_planned_files<'p>(
    imports: &[NamedImport],
    file_plans: &[FileExportPlan<'p>],
) -> UnreadByFile<'p> {
    let mut by_file: FxHashMap<&Path, Vec<&NamedImport>> =
        planned_imports_by_file(imports, file_plans)
            .into_iter()
            .collect();
    file_plans
        .iter()
        .filter_map(|file_plan| {
            let locals = by_file
                .remove(file_plan.path)?
                .iter()
                .map(|import| import.local_name.clone())
                .collect();
            Some((file_plan.path, locals))
        })
        .collect()
}

/// Queue the removal of each import binding of a planned export removal, for
/// each importer that is not one of `file_plans`.
///
/// The edits of an importer go before the edits of the exports. Returns the
/// `(source path, export name)` of each binding whose removal did not queue.
pub(super) fn queue_importer_removals(
    input: &mut ExportFixInput<'_, '_, '_>,
    erased: &ErasedImports<'_>,
    file_plans: &[FileExportPlan<'_>],
) -> KeptImports {
    let mut unqueued = FxHashSet::default();
    for (path, imports) in imports_of_unplanned_files(input.imports, file_plans) {
        let queued = importer_removals(input, erased, path, &imports).is_some_and(
            |(content, meta, removals)| {
                queue_import_removals(input, (path, &content), meta.line_ending, &removals)
            },
        );
        if !queued {
            unqueued.extend(imports.iter().map(|import| source_export(import)));
        }
    }
    unqueued
}

/// Queue the import removals of the file at `path` as one group, and print
/// their preview lines in a human dry run. Returns false when the group did
/// not queue. No removal queues nothing and returns true.
pub(super) fn queue_import_removals(
    input: &mut ExportFixInput<'_, '_, '_>,
    (path, content): (&Path, &str),
    line_ending: &str,
    removals: &[ImportRemoval],
) -> bool {
    let edits = import_removal_edits(content, line_ending, removals);
    if edits.is_empty() {
        return true;
    }
    match input.plan.sources_mut().queue(path, edits) {
        QueueOutcome::Conflict => return false,
        QueueOutcome::Covered => return true,
        QueueOutcome::Queued => {}
    }
    if input.dry_run && !matches!(input.output, OutputFormat::Json) {
        let relative = path.strip_prefix(input.root).unwrap_or(path);
        preview_removals(input.plan, (path, relative), removals);
    }
    true
}

/// The import removals of one file with export removals: the bindings that
/// only its removed export list specifiers read, and the unread bindings of
/// the exports that the run removes in other files.
pub(super) fn plan_file_import_removals(
    file_plan: &FileExportPlan<'_>,
    erased: &ErasedImports<'_>,
    rewrites: &FxHashMap<usize, ListRewriteOutcome>,
    unread_by_file: &mut UnreadByFile<'_>,
) -> Vec<ImportRemoval> {
    let (mut references, value_list_locals) = removed_list_references(file_plan, rewrites);
    for local in unread_by_file.remove(file_plan.path).unwrap_or_default() {
        references.entry(local).or_insert(0);
    }
    plan_import_removals_with_list_values(
        file_plan.path,
        &file_plan.content,
        file_plan.meta.line_ending,
        &references,
        ListReads {
            value_locals: &value_list_locals,
            loads_no_module: &|specifier, locals| {
                let targets: Vec<_> = locals
                    .iter()
                    .map(|local| {
                        rewrites
                            .values()
                            .flat_map(|outcome| outcome.removed.iter().zip(&outcome.removed_locals))
                            .find(|(_, read)| read == local)
                            .and_then(|(exported, _)| {
                                erased.re_export_target(file_plan.path, exported)
                            })
                            .or_else(|| erased.import_target(file_plan.path, local))
                    })
                    .collect();
                erased.loads_no_module(file_plan.path, specifier, &targets)
            },
        },
    )
}

/// Count, for each local name, the removed export list specifiers that read
/// it, and collect the local names that belonged to a value export list
/// specifier (not `unused_types`).
fn removed_list_references(
    file_plan: &FileExportPlan<'_>,
    rewrites: &FxHashMap<usize, ListRewriteOutcome>,
) -> (FxHashMap<String, usize>, FxHashSet<String>) {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut value_locals: FxHashSet<String> = FxHashSet::default();
    for (&start_line, outcome) in rewrites {
        for (exported, local) in outcome.removed.iter().zip(&outcome.removed_locals) {
            *counts.entry(local.clone()).or_default() += 1;
            let is_value_export = file_plan.fixes.iter().any(|fix| {
                matches!(fix.edit, super::ExportEdit::List(stmt) if stmt.start_line == start_line)
                    && fix.export_name == *exported
                    && !file_plan
                        .type_only_fixes
                        .contains(&(fix.line_idx, fix.export_name.clone()))
            });
            if is_value_export {
                value_locals.insert(local.clone());
            }
        }
    }
    (counts, value_locals)
}

pub(super) fn preview_removals(
    plan: &mut FixPlan<'_>,
    (path, relative): (&Path, &Path),
    removals: &[ImportRemoval],
) {
    let relative_display = relative.to_string_lossy().replace('\\', "/");
    for removal in removals {
        for name in &removal.names {
            let line = removal.start_line + 1;
            let text = format!("Would remove import from {relative_display}:{line} `{name}`");
            plan.preview(path, line, text);
        }
    }
}

/// The byte edits of the planned import removals of one file.
fn import_removal_edits(
    content: &str,
    line_ending: &str,
    import_removals: &[ImportRemoval],
) -> Vec<SourceEdit> {
    let mut edits = Vec::new();
    let mut line_indexes = Vec::new();
    push_import_removals(
        (content, line_ending),
        import_removals,
        &mut edits,
        &mut line_indexes,
    );
    edits.extend(line_deletions(content, line_ending, &line_indexes));
    edits
}

/// Add the replacements of `import_removals` to `edits`, and the lines that
/// they delete to `line_indexes`.
pub(super) fn push_import_removals(
    (content, line_ending): (&str, &str),
    import_removals: &[ImportRemoval],
    edits: &mut Vec<SourceEdit>,
    line_indexes: &mut Vec<usize>,
) {
    for removal in import_removals {
        match &removal.replacement {
            Some(replacement) if !replacement.is_empty() => edits.push(line_edit(
                content,
                line_ending,
                removal.start_line,
                removal.end_line,
                Some(replacement),
            )),
            _ => line_indexes.extend(removal.start_line..=removal.end_line),
        }
    }
}

/// The removal of some bindings of one import declaration.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::fix_plan) struct ImportRemoval {
    /// The first line of the declaration.
    pub(in crate::fix_plan) start_line: usize,
    /// The last line of the declaration.
    pub(in crate::fix_plan) end_line: usize,
    /// The removed local names, in source order.
    pub(in crate::fix_plan) names: Vec<String>,
    /// The new lines of the declaration, or `None` to delete each line.
    /// The result never has more lines than the declaration.
    pub(in crate::fix_plan) replacement: Option<Vec<String>>,
}

/// What the plan knows about the import bindings beyond the text of the file.
#[derive(Clone, Copy)]
struct ListReads<'a> {
    /// The local names that a removed value export list specifier read.
    value_locals: &'a FxHashSet<String>,
    /// Whether an import of the module specifier with these unmarked local
    /// names loads no module, so that the full declaration can go.
    loads_no_module: &'a dyn Fn(&str, &[&String]) -> bool,
}

/// Plan the import removals of one file.
///
/// `removed_references` holds, for each local name, the number of export
/// list specifiers without a `from` clause that the run removes. An import
/// binding goes only when these specifiers are all of its references in the
/// file. A count of 0 removes a binding that the file never reads (issue
/// #5822). A declaration that shares a line with other code does not change.
fn plan_import_removals_with_list_values(
    path: &Path,
    content: &str,
    line_ending: &str,
    removed_references: &FxHashMap<String, usize>,
    list_reads: ListReads<'_>,
) -> Vec<ImportRemoval> {
    if removed_references.is_empty() {
        return Vec::new();
    }
    let Some(found) = import_bindings(path, content) else {
        return Vec::new();
    };
    let line_starts = line_starts(content, line_ending);
    found
        .declarations
        .iter()
        .filter_map(|declaration| {
            let removable: Vec<bool> = declaration
                .bindings
                .iter()
                .map(|binding| {
                    removed_references
                        .get(&binding.local)
                        .is_some_and(|removed| {
                            found
                                .reference_counts
                                .get(&binding.local)
                                .copied()
                                .unwrap_or(0)
                                == *removed
                        })
                })
                .collect();
            if !removable.contains(&true) {
                return None;
            }
            let any_removed_value_list =
                declaration
                    .bindings
                    .iter()
                    .zip(&removable)
                    .any(|(binding, remove)| {
                        *remove
                            && !binding.is_type_only
                            && list_reads.value_locals.contains(&binding.local)
                    });
            let unmarked: Vec<&String> = declaration
                .bindings
                .iter()
                .filter(|binding| !binding.is_type_only)
                .map(|binding| &binding.local)
                .collect();
            let specifier = &content
                [declaration.source_start as usize + 1..declaration.source_end as usize - 1];
            let value_policy = if !removable.contains(&false)
                && (list_reads.loads_no_module)(specifier, &unmarked)
            {
                ValueImportPolicy::Delete
            } else if !found.is_typescript || any_removed_value_list {
                ValueImportPolicy::PreserveSideEffect
            } else {
                ValueImportPolicy::WithholdAmbiguousElision
            };
            plan_declaration(
                content,
                line_ending,
                &line_starts,
                declaration,
                &removable,
                value_policy,
            )
        })
        .collect()
}

/// How to handle a non-`import type` declaration when removing its bindings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueImportPolicy {
    /// The import loads no module at run time: delete it when all bindings go.
    Delete,
    /// JavaScript import or TypeScript import referenced by a removed value
    /// export list: keep a bare side-effect import when all bindings go.
    PreserveSideEffect,
    /// Unread or inline-type TypeScript import: withhold edits that can change
    /// module loading under `verbatimModuleSyntax`.
    WithholdAmbiguousElision,
}

fn plan_declaration(
    content: &str,
    line_ending: &str,
    line_starts: &[usize],
    declaration: &ImportDeclarationBindings,
    removable: &[bool],
    value_policy: ValueImportPolicy,
) -> Option<ImportRemoval> {
    let start = declaration.start as usize;
    let end = declaration.end as usize;
    let start_line = line_of(line_starts, start);
    let end_line = line_of(line_starts, end);
    let block_start = line_starts[start_line];
    let block_end = line_starts
        .get(end_line + 1)
        .map_or(content.len(), |next| next - line_ending.len());
    if !content[block_start..start].trim().is_empty()
        || !is_trailing_comment(&content[end..block_end])
    {
        return None;
    }
    let names = declaration
        .bindings
        .iter()
        .zip(removable)
        .filter(|(_, remove)| **remove)
        .map(|(binding, _)| binding.local.clone())
        .collect();
    if removable.iter().all(|remove| *remove) {
        // Only declaration-level `import type` is guaranteed free of runtime
        // side effects; `import { type X }` emits `import {}` under
        // `verbatimModuleSyntax: true`.
        if declaration.is_type_only || value_policy == ValueImportPolicy::Delete {
            return Some(ImportRemoval {
                start_line,
                end_line,
                names,
                replacement: None,
            });
        }
        return match value_policy {
            ValueImportPolicy::Delete | ValueImportPolicy::WithholdAmbiguousElision => None,
            ValueImportPolicy::PreserveSideEffect => {
                let replacement = bare_import_replacement(
                    content,
                    line_ending,
                    block_start,
                    end_line - start_line + 1,
                    declaration,
                )?;
                Some(ImportRemoval {
                    start_line,
                    end_line,
                    names,
                    replacement: Some(replacement),
                })
            }
        };
    }
    let had_value = !declaration.is_type_only
        && declaration
            .bindings
            .iter()
            .any(|binding| !binding.is_type_only);
    let keeps_value = !declaration.is_type_only
        && declaration
            .bindings
            .iter()
            .zip(removable)
            .any(|(binding, remove)| !*remove && !binding.is_type_only);
    if had_value && !keeps_value {
        return None;
    }
    let text = &content[block_start..block_end];
    let ranges = binding_removal_ranges(text, &declaration.bindings, removable, block_start)?;
    let mut new_text = String::with_capacity(text.len());
    let mut cursor = 0;
    for (range_start, range_end) in ranges {
        new_text.push_str(&text[cursor..range_start]);
        cursor = range_end;
    }
    new_text.push_str(&text[cursor..]);
    Some(ImportRemoval {
        start_line,
        end_line,
        names,
        replacement: Some(new_text.split(line_ending).map(str::to_owned).collect()),
    })
}

/// Build the bare side-effect import that replaces a JavaScript value import
/// declaration, preserving indentation, quote style, import attributes, and
/// semicolon.
fn bare_import_replacement(
    content: &str,
    line_ending: &str,
    block_start: usize,
    max_lines: usize,
    declaration: &ImportDeclarationBindings,
) -> Option<Vec<String>> {
    let start = declaration.start as usize;
    let end = declaration.end as usize;
    let indent = content.get(block_start..start)?;
    let tail_end = declaration
        .with_clause_end
        .unwrap_or(declaration.source_end) as usize;
    let specifier = content.get(declaration.source_start as usize..tail_end)?;
    let semicolon = if content.get(start..end)?.trim_end().ends_with(';') {
        ";"
    } else {
        ""
    };
    let rewritten = format!("{indent}import {specifier}{semicolon}");
    let lines: Vec<String> = rewritten.split(line_ending).map(str::to_owned).collect();
    (lines.len() <= max_lines).then_some(lines)
}

/// Whether `text`, the rest of the last line of a declaration, holds no code:
/// only blanks, a line comment, or one block comment. A removal of the full
/// declaration also removes such a comment, as in
/// `import { a } from './a'; // eslint-disable-line`.
fn is_trailing_comment(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.starts_with("//") {
        return true;
    }
    text.strip_prefix("/*")
        .and_then(|rest| rest.strip_suffix("*/"))
        .is_some_and(|inner| !inner.contains("*/"))
}

/// Byte ranges of `text` to delete, sorted and merged, when some bindings of
/// the declaration stay. `offset` is the file offset of `text`.
///
/// Returns `None` when the text between the bindings is not the expected
/// comma and brace layout, for example because a comment holds a brace.
fn binding_removal_ranges(
    text: &str,
    bindings: &[ImportBinding],
    removable: &[bool],
    offset: usize,
) -> Option<Vec<(usize, usize)>> {
    let span = |binding: &ImportBinding| {
        (
            binding.start as usize - offset,
            binding.end as usize - offset,
        )
    };
    let default = bindings
        .first()
        .filter(|binding| binding.kind == ImportBindingKind::Default);
    let named: Vec<usize> = (0..bindings.len())
        .filter(|idx| bindings[*idx].kind == ImportBindingKind::Named)
        .collect();
    let all_named_removed = !named.is_empty() && named.iter().all(|idx| removable[*idx]);
    let mut ranges = Vec::new();
    for (idx, binding) in bindings.iter().enumerate() {
        if !removable[idx] {
            continue;
        }
        let (start, end) = span(binding);
        let range = match binding.kind {
            ImportBindingKind::Default => {
                let comma = end + skip_space(&text[end..]);
                if !text[comma..].starts_with(',') {
                    return None;
                }
                (start, comma + 1 + skip_space(&text[comma + 1..]))
            }
            ImportBindingKind::Namespace => (span(default?).1, end),
            ImportBindingKind::Named if all_named_removed => {
                let last_end = span(&bindings[*named.last()?]).1;
                let close = last_end
                    + text[last_end..].find(|ch: char| !(ch.is_whitespace() || ch == ','))?;
                if !text[close..].starts_with('}') {
                    return None;
                }
                (span(default?).1, close + 1)
            }
            ImportBindingKind::Named => {
                let position = named.iter().position(|named_idx| *named_idx == idx)?;
                if let Some(next) = named.get(position + 1) {
                    (start, span(&bindings[*next]).0)
                } else {
                    let previous_kept = named[..position]
                        .iter()
                        .rev()
                        .find(|named_idx| !removable[**named_idx])?;
                    (span(&bindings[*previous_kept]).1, end)
                }
            }
        };
        ranges.push(range);
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    Some(merged)
}

fn skip_space(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

fn line_starts(content: &str, line_ending: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(
        content
            .match_indices(line_ending)
            .map(|(idx, _)| idx + line_ending.len()),
    );
    starts
}

fn line_of(line_starts: &[usize], offset: usize) -> usize {
    line_starts.partition_point(|start| *start <= offset) - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply the planned removals for `removed` to `source`.
    fn fix(source: &str, removed: &[(&str, usize)]) -> String {
        fix_path("barrel.ts", source, "\n", removed)
    }

    fn fix_with_ending(source: &str, line_ending: &str, removed: &[(&str, usize)]) -> String {
        fix_path("barrel.ts", source, line_ending, removed)
    }

    fn fix_path(path: &str, source: &str, line_ending: &str, removed: &[(&str, usize)]) -> String {
        let value_list_locals: FxHashSet<String> = removed
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(name, _)| (*name).to_owned())
            .collect();
        let removed: FxHashMap<String, usize> = removed
            .iter()
            .map(|(name, count)| ((*name).to_owned(), *count))
            .collect();
        let removals = plan_import_removals_with_list_values(
            Path::new(path),
            source,
            line_ending,
            &removed,
            ListReads {
                value_locals: &value_list_locals,
                loads_no_module: &|_, _| false,
            },
        );
        let mut lines: Vec<Option<String>> = source
            .split(line_ending)
            .map(|line| Some(line.to_owned()))
            .collect();
        for removal in removals {
            let kept = removal.replacement.map_or(0, |replacement| {
                let kept = replacement.len();
                for (offset, line) in replacement.into_iter().enumerate() {
                    lines[removal.start_line + offset] = Some(line);
                }
                kept
            });
            for line in &mut lines[removal.start_line + kept..=removal.end_line] {
                *line = None;
            }
        }
        lines
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(line_ending)
    }

    // Each source still holds the export list specifiers that the run
    // removes, because the plan reads the file before any edit.

    #[test]
    fn preserves_bare_import_for_removed_value_export_list_declaration() {
        let source =
            "import { a } from './a';\nimport { used } from './used';\n\nexport { a, used };\n";
        assert_eq!(
            fix(source, &[("a", 1)]),
            "import './a';\nimport { used } from './used';\n\nexport { a, used };\n"
        );
    }

    #[test]
    fn keeps_a_binding_with_other_references() {
        let source = "import { a } from './a';\nconst b = a;\nexport { a, b };\n";
        assert_eq!(fix(source, &[("a", 1)]), source);
    }

    #[test]
    fn removes_named_bindings_and_keeps_the_layout() {
        let source = "import {\n  a,\n  b,\n  c,\n} from './mod';\nexport { a, b, c };\n";
        assert_eq!(
            fix(source, &[("a", 1), ("c", 1)]),
            "import {\n  b,\n} from './mod';\nexport { a, b, c };\n"
        );
        let source = "import { a, b as c, d } from './mod';\nexport { a, c, d };\n";
        assert_eq!(
            fix(source, &[("a", 1), ("d", 1)]),
            "import { b as c } from './mod';\nexport { a, c, d };\n"
        );
    }

    #[test]
    fn removes_a_default_or_namespace_next_to_kept_bindings() {
        let source = "import a, { b } from './mod';\nexport { a, b };\n";
        assert_eq!(
            fix(source, &[("a", 1)]),
            "import { b } from './mod';\nexport { a, b };\n"
        );
        assert_eq!(
            fix(source, &[("b", 1)]),
            "import a from './mod';\nexport { a, b };\n"
        );
        let source = "import a, * as ns from './mod';\nexport { a, ns };\n";
        assert_eq!(
            fix(source, &[("ns", 1)]),
            "import a from './mod';\nexport { a, ns };\n"
        );
    }

    #[test]
    fn keeps_a_declaration_that_shares_its_line() {
        let source = "import { a } from './a'; const x = 1;\nexport { a, x };\n";
        assert_eq!(fix(source, &[("a", 1)]), source);
    }

    #[test]
    fn removes_unread_bindings_of_a_declaration_with_a_trailing_comment() {
        let source = "import type { a } from './a'; // eslint-disable-line\nconst x = 1;\n";
        assert_eq!(fix(source, &[("a", 0)]), "const x = 1;\n");
        let source = "import { a, b } from './a'; /* keep */\nb();\n";
        assert_eq!(
            fix(source, &[("a", 0)]),
            "import { b } from './a'; /* keep */\nb();\n"
        );
        let source = "import { a } from './a'; /* x */ b();\n";
        assert_eq!(fix(source, &[("a", 0)]), source);
    }

    #[test]
    fn rewrites_javascript_value_import_to_bare_import() {
        let source = "import { ghost } from './lib.js';\nconsole.log('INDEX');\n";
        assert_eq!(
            fix_path("index.js", source, "\n", &[("ghost", 0)]),
            "import './lib.js';\nconsole.log('INDEX');\n"
        );
        let double_quoted = "  import ghost from \"./lib.js\"\nconsole.log('INDEX')\n";
        assert_eq!(
            fix_path("index.mjs", double_quoted, "\n", &[("ghost", 0)]),
            "  import \"./lib.js\"\nconsole.log('INDEX')\n"
        );
        let with_attr =
            "import data from './data.json' with { type: 'json' };\nconsole.log('INDEX');\n";
        assert_eq!(
            fix_path("index.js", with_attr, "\n", &[("data", 0)]),
            "import './data.json' with { type: 'json' };\nconsole.log('INDEX');\n"
        );
    }

    #[test]
    fn deletes_declaration_type_import_and_withholds_inline_type_import() {
        let source = "import type { Ghost } from './lib';\nimport { type AlsoGhost } from './lib';\nconsole.log('INDEX');\n";
        assert_eq!(
            fix(source, &[("Ghost", 0), ("AlsoGhost", 0)]),
            "import { type AlsoGhost } from './lib';\nconsole.log('INDEX');\n"
        );
    }

    #[test]
    fn withholds_unread_typescript_value_imports() {
        let source = "import { ghost } from './lib';\nconsole.log('INDEX');\n";
        assert_eq!(fix(source, &[("ghost", 0)]), source);

        let mixed =
            "import { type Used, ghost } from './lib';\nconst x: Used = 1;\nconsole.log(x);\n";
        assert_eq!(fix(mixed, &[("ghost", 0)]), mixed);

        let remove_type_keep_value =
            "import { type Ghost, used } from './lib';\nconsole.log(used);\n";
        assert_eq!(
            fix(remove_type_keep_value, &[("Ghost", 0)]),
            "import { used } from './lib';\nconsole.log(used);\n"
        );
    }

    #[test]
    fn keeps_side_effect_imports_and_reads_crlf() {
        let source = "import './polyfill';\r\nimport {\r\n  a,\r\n  b,\r\n} from './mod';\r\nexport { a, b };\r\n";
        assert_eq!(
            fix_with_ending(source, "\r\n", &[("a", 1)]),
            "import './polyfill';\r\nimport {\r\n  b,\r\n} from './mod';\r\nexport { a, b };\r\n"
        );
    }
}
