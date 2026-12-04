//! The import bindings of the exports that `fallow fix` removes.
//!
//! The analysis does not count an import binding that its file never reads
//! as a use, so the export that it names can be unused. The removal of the
//! export then also removes each such binding, and stays withheld while one
//! of these bindings cannot go (issue #5822).

use std::path::{Path, PathBuf};

use fallow_config::OutputFormat;
use fallow_engine::import_bindings::import_bindings;
use fallow_engine::module_graph::NamedImport;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::export_list::ListRewriteOutcome;
use super::super::list_imports::{ImportRemoval, plan_import_removals};
use super::super::plan::{FixPlan, skip_generated_source};
use super::super::source_edits::{
    QueueOutcome, SourceEdit, line_deletions, line_edit, read_source_snapshot,
};
use super::{ExportFixInput, FileExportPlan};

/// The `(source path, export name)` of each planned removal that the run
/// keeps because a file imports it with a binding that cannot go.
pub(super) type KeptImports = FxHashSet<(PathBuf, String)>;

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
    input: &mut ExportFixInput<'_, '_>,
    path: &Path,
    imports: &[&NamedImport],
) -> Option<(
    String,
    super::super::io::EncodingMetadata,
    Vec<ImportRemoval>,
)> {
    let (content, meta) = read_source_snapshot(input.root, path, input.hashes, input.plan)?;
    if skip_generated_source(input.root, path, &content, input.plan) {
        return None;
    }
    let unread: FxHashMap<String, usize> = imports
        .iter()
        .map(|import| (import.local_name.clone(), 0))
        .collect();
    let removals = plan_import_removals(path, &content, meta.line_ending, &unread);
    Some((content, meta, removals))
}

/// The `(source path, export name)` of each planned removal that a file
/// imports with a binding that it never reads and that the fixer cannot
/// remove.
///
/// A binding that the file reads names a different declaration of the same
/// name, such as a type with the name of the removed value, because the
/// analysis counts each read as a use. Such a binding stays and holds
/// nothing back. A file that does not parse, or a Vue, Svelte or Astro file,
/// holds back each removal that it imports.
pub(super) fn unremovable_imports(
    input: &mut ExportFixInput<'_, '_>,
    file_plans: &[FileExportPlan<'_>],
) -> KeptImports {
    let mut kept = FxHashSet::default();
    for (path, imports) in planned_imports_by_file(input.imports, file_plans) {
        let Some((content, _, removals)) = importer_removals(input, path, &imports) else {
            kept.extend(
                imports
                    .iter()
                    .map(|import| (import.source_path.clone(), import.imported_name.clone())),
            );
            continue;
        };
        let read = import_bindings(path, &content).map(|found| found.reference_counts);
        let removed: FxHashSet<String> = removals.into_iter().flat_map(|r| r.names).collect();
        kept.extend(
            imports
                .iter()
                .filter(|import| {
                    let is_read = read.as_ref().is_some_and(|counts| {
                        counts
                            .get(&import.local_name)
                            .is_some_and(|count| *count > 0)
                    });
                    !is_read && !removed.contains(&import.local_name)
                })
                .map(|import| (import.source_path.clone(), import.imported_name.clone())),
        );
    }
    kept
}

/// Queue the removal of each import binding of a planned export removal.
///
/// The edits of an importer go before the edits of the exports. An importer
/// that has export removals of its own is not queued here: its export list
/// rewrite can remove other bindings of the same import declaration, so the
/// caller plans both in one removal. Returns the local names of the bindings
/// to remove for each such importer, and the `(source path, export name)` of
/// each binding whose removal did not queue.
pub(super) fn queue_importer_removals<'p>(
    input: &mut ExportFixInput<'_, '_>,
    file_plans: &[FileExportPlan<'p>],
) -> (UnreadByFile<'p>, KeptImports) {
    let mut deferred = FxHashMap::default();
    let mut unqueued = FxHashSet::default();
    for (path, imports) in planned_imports_by_file(input.imports, file_plans) {
        if let Some(file_plan) = file_plans.iter().find(|file_plan| file_plan.path == path) {
            deferred.insert(
                file_plan.path,
                imports
                    .iter()
                    .map(|import| import.local_name.clone())
                    .collect(),
            );
            continue;
        }
        let queued =
            importer_removals(input, path, &imports).is_some_and(|(content, meta, removals)| {
                queue_import_removals(input, (path, &content), meta.line_ending, &removals)
            });
        if !queued {
            unqueued.extend(
                imports
                    .iter()
                    .map(|import| (import.source_path.clone(), import.imported_name.clone())),
            );
        }
    }
    (deferred, unqueued)
}

/// Queue the import removals of the file at `path` as one group, and print
/// their preview lines in a human dry run. Returns false when the group did
/// not queue. No removal queues nothing and returns true.
pub(super) fn queue_import_removals(
    input: &mut ExportFixInput<'_, '_>,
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
    rewrites: &FxHashMap<usize, ListRewriteOutcome>,
    unread_by_file: &mut UnreadByFile<'_>,
) -> Vec<ImportRemoval> {
    let mut references = removed_list_references(rewrites);
    for local in unread_by_file.remove(file_plan.path).unwrap_or_default() {
        references.entry(local).or_insert(0);
    }
    plan_import_removals(
        file_plan.path,
        &file_plan.content,
        file_plan.meta.line_ending,
        &references,
    )
}

/// Count, for each local name, the removed export list specifiers that read
/// it.
fn removed_list_references(
    rewrites: &FxHashMap<usize, ListRewriteOutcome>,
) -> FxHashMap<String, usize> {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for local in rewrites
        .values()
        .flat_map(|outcome| &outcome.removed_locals)
    {
        *counts.entry(local.clone()).or_default() += 1;
    }
    counts
}

pub(super) fn preview_removals(
    plan: &mut FixPlan,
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
