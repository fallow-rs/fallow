//! Decisions for export removals in a single document or a batch.

use std::path::{Path, PathBuf};

use fallow_types::output_dead_code::{MutationEvidence, ReachabilityCaveat, TestImporters};
use fallow_types::results::{AnalysisResults, UnusedExport};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::source_edits::{MergeKind, SpanEdit};

/// A test import protects one name. A caveat also protects other names in a batch.
struct ExportEvidence<'a> {
    test_importers: Option<&'a TestImporters>,
    caveats: Option<&'a [ReachabilityCaveat]>,
}

impl<'a> ExportEvidence<'a> {
    fn new(finding: &'a impl MutationEvidence, test_importers: Option<&'a TestImporters>) -> Self {
        Self {
            test_importers,
            caveats: (!finding.may_auto_apply_mutation()).then(|| finding.reachability_caveats()),
        }
    }

    fn allows_removal(&self) -> bool {
        self.test_importers.is_none() && self.caveats.is_none()
    }
}

fn semantic_allows_export_fix(
    decision: &fallow_types::semantic::SemanticCandidateDecision,
) -> bool {
    decision.edit_blockers.is_empty()
        && decision.decision
            == fallow_types::semantic::SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
        && decision.status == fallow_types::semantic::SemanticCompleteness::Complete
}

/// One unused value or type export, with the evidence that can withhold
/// its removal.
struct ExportCandidate<'a> {
    export: &'a UnusedExport,
    test_importers: Option<&'a TestImporters>,
    /// The caveats of a finding whose removal the run must not apply.
    caveats: Option<&'a [ReachabilityCaveat]>,
    /// True when type-aware evidence does not confirm the removal.
    semantic_blocker: bool,
}

/// The unused value exports of `results`, then its unused type exports. The
/// removal of the `export` keyword is the same edit for both.
fn export_candidates(results: &AnalysisResults) -> impl Iterator<Item = ExportCandidate<'_>> {
    let blocks = |decision: Option<&fallow_types::semantic::SemanticCandidateDecision>| {
        decision.is_some_and(|decision| !semantic_allows_export_fix(decision))
    };
    let values = results.unused_exports.iter().map(move |finding| {
        let evidence = ExportEvidence::new(finding, finding.test_importers.as_ref());
        ExportCandidate {
            export: &finding.export,
            test_importers: evidence.test_importers,
            caveats: evidence.caveats,
            semantic_blocker: blocks(finding.semantic.as_ref()),
        }
    });
    let types = results.unused_types.iter().map(move |finding| {
        let evidence = ExportEvidence::new(finding, finding.test_importers.as_ref());
        ExportCandidate {
            export: &finding.export,
            test_importers: evidence.test_importers,
            caveats: evidence.caveats,
            semantic_blocker: blocks(finding.semantic.as_ref()),
        }
    });
    values.chain(types)
}

/// Keep all declarations of each name with a test importer or a semantic blocker.
/// This protects merged declarations and whole enums in a batch.
pub(super) fn blocked_export_names(results: &AnalysisResults) -> FxHashSet<(&Path, &str)> {
    export_candidates(results)
        .filter(|candidate| candidate.test_importers.is_some() || candidate.semantic_blocker)
        .map(|candidate| {
            (
                candidate.export.path.as_path(),
                candidate.export.export_name.as_str(),
            )
        })
        .collect()
}

/// The candidates for a batch of export fixes.
#[derive(Default)]
pub(super) struct ExportCandidates<'a> {
    /// Export removals to consider after the file checks.
    pub by_file: FxHashMap<PathBuf, Vec<&'a UnusedExport>>,
    /// Exports that need individual refusal records.
    pub test_imported: Vec<&'a UnusedExport>,
    /// Caveats that withhold all export removals of a file.
    pub caveats_by_file: FxHashMap<PathBuf, Vec<ReachabilityCaveat>>,
}

impl<'a> ExportCandidates<'a> {
    /// Collect all findings before the caller reads the source files. The
    /// unused type exports are candidates too: a type alias or an interface
    /// loses its `export` keyword the same way as a value (issue #6707).
    pub fn collect(results: &'a AnalysisResults) -> Self {
        let blocked = blocked_export_names(results);
        let mut candidates = Self::default();
        for candidate in export_candidates(results) {
            let export = candidate.export;
            if let Some(caveats) = candidate.caveats {
                candidates
                    .caveats_by_file
                    .insert(export.path.clone(), caveats.to_vec());
            }
            if candidate.test_importers.is_some() {
                candidates.test_imported.push(export);
            } else if !blocked.contains(&(export.path.as_path(), export.export_name.as_str())) {
                candidates
                    .by_file
                    .entry(export.path.clone())
                    .or_default()
                    .push(export);
            }
        }
        candidates
    }
}

/// The source of a finding determines the diagnostic for its edit.
#[derive(Clone, Copy)]
pub enum ExportKind {
    /// An unused value export.
    Value,
    /// An unused type export.
    Type,
}

/// A document action must work on its own. A retained import or re-export
/// cannot be removed by a second action in another file.
fn document_candidates<'a>(
    request: &super::PlanRequest<'a>,
    path: &Path,
) -> Vec<(&'a UnusedExport, ExportKind)> {
    let results = request.results;
    let blocked = blocked_export_names(results);
    let values = results
        .unused_exports
        .iter()
        .filter(|f| {
            f.export.path == path && !blocked.contains(&(path, f.export.export_name.as_str()))
        })
        .map(|f| (&f.export, ExportKind::Value));
    let types = results
        .unused_types
        .iter()
        .filter(|f| {
            f.export.path == path
                && !blocked.contains(&(path, f.export.export_name.as_str()))
                && ExportEvidence::new(*f, f.test_importers.as_ref()).allows_removal()
        })
        .map(|f| (&f.export, ExportKind::Type));
    values
        .chain(types)
        .filter(|(export, _)| {
            !request
                .graph
                .re_exports
                .iter()
                .any(|f| f.source_path == path && f.imported_name == export.export_name)
                && !request
                    .graph
                    .imports
                    .iter()
                    .any(|f| f.source_path == path && f.imported_name == export.export_name)
        })
        .collect()
}

pub(super) fn document_edits(
    request: &super::PlanRequest<'_>,
    path: &Path,
    source: &str,
    range: std::ops::Range<u32>,
    fixes: &mut Vec<super::AppliedFix>,
) -> Vec<SourceEdit> {
    let unused = document_candidates(request, path);
    let mut candidates = unused
        .iter()
        .copied()
        .filter(|(export, _)| range.contains(&export.line.saturating_sub(1)))
        .peekable();
    if candidates.peek().is_none() {
        return Vec::new();
    }
    let Some(index) = SourceEditIndex::parse(path, source) else {
        return Vec::new();
    };
    let Some(facts) = crate::post_edit::SourceFacts::collect(path, source) else {
        return Vec::new();
    };
    let mut edits = Vec::new();
    for (export, kind) in candidates {
        let Some(statement) = resolve_export_statement(&index, export) else {
            continue;
        };
        let (first, last) = index.line_range(statement.start, statement.end);
        let removable = |name: &str| {
            unused.iter().any(|(finding, _)| {
                finding.export_name == name
                    && (first..=last).contains(&(finding.line.saturating_sub(1) as usize))
            })
        };
        if shared_declaration_in_use(statement, removable) {
            continue;
        }
        let in_group_lines = |line: u32| {
            let line_idx = line.saturating_sub(1) as usize;
            same_name_statements(&index, statement).any(|member| {
                let (m_first, m_last) = index.line_range(member.start, member.end);
                (m_first..=m_last).contains(&line_idx)
            })
        };
        let removable_value = |name: &str| {
            unused.iter().any(|(finding, finding_kind)| {
                (matches!(finding_kind, ExportKind::Value) || !finding.is_type_only)
                    && finding.export_name == name
                    && in_group_lines(finding.line)
            })
        };
        let removable_type = |name: &str| {
            unused.iter().any(|(finding, finding_kind)| {
                matches!(finding_kind, ExportKind::Type)
                    && finding.is_type_only
                    && finding.export_name == name
                    && in_group_lines(finding.line)
            })
        };
        if merged_declaration_in_use(&index, statement, removable_value, removable_type) {
            continue;
        }
        let group: Vec<_> = keyword_edits(&index, statement).collect();
        if group.is_empty() {
            continue;
        }
        let Ok(marker) = facts.check_edits_keeping_module_for_namespaces(
            path,
            source,
            &group,
            removable_value,
            removable_type,
        ) else {
            continue;
        };
        if let Some(indices) = add_action(
            &mut edits,
            group
                .into_iter()
                .chain(marker)
                .map(SourceEdit::from)
                .collect(),
        ) {
            fixes.push(super::AppliedFix::Export {
                export: export.clone(),
                kind,
                edits: indices,
            });
        }
    }
    edits
}

/// Two diagnostics can refer to the same keyword. Store that edit once.
fn add_action(edits: &mut Vec<SourceEdit>, group: Vec<SourceEdit>) -> Option<Vec<usize>> {
    if group
        .iter()
        .any(|edit| edits.iter().any(|old| old != edit && old.overlaps(edit)))
    {
        return None;
    }
    Some(
        group
            .into_iter()
            .map(|edit| {
                edits
                    .iter()
                    .position(|old| *old == edit)
                    .unwrap_or_else(|| {
                        edits.push(edit);
                        edits.len() - 1
                    })
            })
            .collect(),
    )
}

/// Resolve a finding by name, line and column in the original source.
pub(crate) fn resolve_export_statement<'a>(
    index: &'a SourceEditIndex,
    export: &UnusedExport,
) -> Option<&'a ExportStatement> {
    index
        .export_statement(&export.export_name, export.line, export.col)
        .ok()
}

/// A batch must keep the keyword if it also exports a name outside the plan.
fn shared_declaration_in_use(statement: &ExportStatement, planned: impl Fn(&str) -> bool) -> bool {
    statement.names.len() > 1 && statement.names.iter().any(|name| !planned(name))
}

/// True when `statement` merges with another declaration of the same name
/// whose export namespace is not planned for removal. Independent declarations
/// that do not merge (such as `export type Foo` and `export const Foo`) return
/// false.
fn merged_declaration_in_use(
    index: &SourceEditIndex,
    statement: &ExportStatement,
    planned_value: impl Fn(&str) -> bool,
    planned_type: impl Fn(&str) -> bool,
) -> bool {
    let [name] = statement.names.as_slice() else {
        return false;
    };
    let mut group = same_name_statements(index, statement);
    if group.next().is_none() || group.next().is_none() {
        return false;
    }
    same_name_statements(index, statement).any(|member| match member.merge {
        Some(MergeKind::Interface) => !planned_type(name),
        Some(MergeKind::Class | MergeKind::Function | MergeKind::Enum) => !planned_value(name),
        Some(MergeKind::Namespace) => !planned_value(name) && !planned_type(name),
        None => false,
    })
}

/// The byte edits for one keyword and its merged declarations.
/// All declarations in a merge must change in the same action.
fn keyword_edits<'a>(
    index: &'a SourceEditIndex,
    statement: &'a ExportStatement,
) -> impl Iterator<Item = SpanEdit> {
    same_name_statements(index, statement).filter_map(ExportStatement::keyword_edit)
}

/// TypeScript requires all declarations of a merge to have the same export status.
/// A value and a type that only share a name can keep separate export status.
fn same_name_statements<'i>(
    index: &'i SourceEditIndex,
    statement: &'i ExportStatement,
) -> impl Iterator<Item = &'i ExportStatement> {
    let merge = match (statement.names.as_slice(), statement.merge) {
        ([name], Some(kind)) => Some((name.as_str(), kind)),
        _ => None,
    };
    index.statements().iter().filter(move |other| {
        other.start == statement.start
            || merge.is_some_and(|(name, kind)| {
                matches!(other.names.as_slice(), [other_name] if other_name == name)
                    && other
                        .merge
                        .is_some_and(|other_kind| kind.merges_with(other_kind))
            })
    })
}

use fallow_config::OutputFormat;

use super::enum_members::{EnumDeclarationRange, enum_statement_range};
use super::erased_imports::ErasedImports;
use super::export_list::{ExportListIndex, ExportListStatement, ListRewrite, ListRewriteOutcome};
use crate::module_graph::{NamedImport, NamedReExport};
use crate::source_edits::{ExportStatement, ExportStatementKind, SourceEditIndex};
pub(super) use importers::ImportRemoval;

use importers::{
    CheckedImporters, KeptImports, plan_file_import_removals, preview_removals,
    push_import_removals, queue_import_removals, queue_importer_removals,
    unread_imports_of_planned_files, unremovable_imports_of_planned_files,
    unremovable_imports_of_unplanned_files,
};

use super::plan::{CapturedHashes, FixPlan, SkipReason, skip_generated_source};
use super::{QueueOutcome, SourceEdit, line_deletions, line_edit, read_source_snapshot};

/// Directory names whose contents are commonly consumed through paths
/// fallow's static graph cannot see: Vitest / Jest `__mocks__` aliases,
/// Playwright / Cypress e2e suites, published-package `examples`, and
/// fixture / golden harnesses wired up by a build step. Removing an
/// `export` from a file under any of these is low confidence; `fallow fix`
/// withholds the rewrite (see [`SkipReason::LowConfidenceOffGraph`]).
///
/// Matched against every directory component of the file's
/// project-root-relative path.
///
/// Deliberately EXCLUDED (documented so the set does not silently grow):
/// `test` / `tests` / `__tests__` (genuinely-dead test helpers are common
/// and SHOULD auto-remove), bare `mocks` (too generic), `stories` /
/// `.storybook` (frequently a declared entry point, so skipping would
/// regress). Issue #602.
const OFF_GRAPH_CONSUMER_DIRS: &[&str] = &[
    "__mocks__",
    "__fixtures__",
    "fixtures",
    "e2e",
    "e2e-tests",
    "cypress",
    "playwright",
    "examples",
    "evals",
    "golden",
];

/// True when any directory component of `relative` is an off-graph
/// consumer surface (see [`OFF_GRAPH_CONSUMER_DIRS`]). The final component
/// (the file name) is matched too, which is harmless: source files are not
/// named exactly `e2e` / `golden` / etc. in practice, and a directory by
/// that name anywhere in the path is the signal we want.
pub(super) fn is_off_graph_consumer_path(relative: &Path) -> bool {
    relative.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|segment| OFF_GRAPH_CONSUMER_DIRS.contains(&segment))
    })
}

/// Decide whether export removals in `path` should be withheld as low
/// confidence, and why. Off-graph directory membership is checked first
/// (more specific, names the surface for the user); a file that itself has
/// an unresolved import is the second-tier signal (its local usage graph is
/// incomplete); a finding the analysis already marked with a reachability
/// caveat is the third, and the least deniable, since the run itself recorded
/// that the verdict rests on an import graph it knows is incomplete. Returns
/// `None` when the file is high confidence and the fixer should proceed
/// normally. Issue #602.
fn low_confidence_skip_reason(
    relative: &Path,
    absolute: &Path,
    unresolved_import_files: &FxHashSet<PathBuf>,
    caveats: &[ReachabilityCaveat],
) -> Option<SkipReason> {
    if is_off_graph_consumer_path(relative) {
        return Some(SkipReason::LowConfidenceOffGraph);
    }
    if unresolved_import_files.contains(absolute) {
        return Some(SkipReason::LowConfidenceUnresolvedImports);
    }
    if !caveats.is_empty() {
        return Some(SkipReason::LowConfidenceIncompleteAnalysis);
    }
    None
}

struct ExportFix {
    line_idx: usize,
    export_name: String,
    edit: ExportEdit,
}

#[derive(Clone, Copy)]
enum ExportEdit {
    /// Remove the export of the statement whose `export` keyword is at
    /// byte `start` of the file, on the 0-based line `line`.
    Keyword { start: u32, line: usize },
    /// Delete the exported enum declaration.
    EnumDeclaration(EnumDeclarationRange),
    /// Remove the specifier from the list statement. The statement can span
    /// several lines.
    List(ExportListStatement),
}

impl ExportFix {
    /// The line that holds the edit. All names of one list statement share
    /// the first line of that statement, so one rewrite handles them.
    const fn edit_line(&self) -> usize {
        match self.edit {
            ExportEdit::List(statement) => statement.start_line,
            ExportEdit::Keyword { line, .. } => line,
            ExportEdit::EnumDeclaration(_) => self.line_idx,
        }
    }
}

pub(super) struct ExportFixInput<'a, 'export, 'reader> {
    pub(super) root: &'a Path,
    pub(super) exports_by_file:
        &'a FxHashMap<PathBuf, Vec<&'export fallow_types::results::UnusedExport>>,
    pub(super) hashes: &'a CapturedHashes,
    pub(super) unresolved_import_files: &'a FxHashSet<PathBuf>,
    /// Degraded-parse caveats per file, from the findings the analysis
    /// annotated. A file present here has its export removals withheld.
    pub(super) caveats_by_file: &'a FxHashMap<PathBuf, Vec<ReachabilityCaveat>>,
    /// Every named re-export of the project. A removal of an export stays
    /// withheld while a re-export that this run keeps still names it.
    pub(super) re_exports: &'a [NamedReExport],
    /// The named and default imports of the files with unused exports. A
    /// removal of an export also removes each import binding of it, and
    /// stays withheld while such a binding cannot go.
    pub(super) imports: &'a [NamedImport],
    /// The packages that each file with unused exports imports.
    pub(super) package_imports: &'a [(PathBuf, String)],
    /// The local names that each of these files imports from a project file.
    pub(super) project_locals: &'a [(PathBuf, String)],
    pub(super) plan: &'a mut FixPlan<'reader>,
    pub(super) output: OutputFormat,
    pub(super) dry_run: bool,
    pub(super) fixes: &'a mut Vec<serde_json::Value>,
}

fn dry_run_export_line(relative: &Path, fix: &ExportFix) -> String {
    let relative_display = relative.to_string_lossy().replace('\\', "/");
    let what = if matches!(fix.edit, ExportEdit::EnumDeclaration(_)) {
        "enum declaration"
    } else {
        "export"
    };
    format!(
        "Would remove {what} from {relative_display}:{} `{}`",
        fix.line_idx + 1,
        fix.export_name,
    )
}

fn push_export_fix_json(
    fixes: &mut Vec<serde_json::Value>,
    relative: &Path,
    absolute: &Path,
    fix: &ExportFix,
    applied: Option<bool>,
) {
    let mut value = serde_json::json!({
        "type": "remove_export",
        "path": relative.to_string_lossy().replace('\\', "/"),
        "line": fix.line_idx + 1,
        "name": fix.export_name,
    });
    if let Some(applied) = applied {
        value["applied"] = serde_json::json!(applied);
        value["__target"] = serde_json::json!(absolute.display().to_string());
    }
    fixes.push(value);
}

/// The planned export removals of one file, with the source they edit.
struct FileExportPlan<'a> {
    path: &'a Path,
    relative: &'a Path,
    content: String,
    meta: super::EncodingMetadata,
    /// The parsed export list statements of the file.
    lists: ExportListIndex,
    /// The export statements of the file, or `None` when the file does not
    /// parse.
    index: Option<SourceEditIndex>,
    fixes: Vec<ExportFix>,
    /// `(0-based line, export_name)` entries whose finding came from `unused_types`.
    type_only_fixes: FxHashSet<(usize, String)>,
    /// Removals withheld, with the reason of each.
    withheld: Vec<(ExportFix, SkipReason)>,
}

/// Apply export fixes to source files, returning JSON fix entries.
///
/// Stages every per-file rewrite on `plan` instead of writing directly;
/// the orchestrator commits the plan after all fixers run, so a single
/// stage failure in any fixer leaves the project untouched. Hash mismatch
/// against `hashes` (captured during the in-process analysis read) marks
/// the file as skipped instead of overwriting bytes the analysis never saw.
///
/// `unresolved_import_files` is the set of absolute paths that have at
/// least one unresolved import. A file in that set, under an off-graph
/// consumer directory, or carrying a reachability caveat in
/// `caveats_by_file`, has its export removals withheld as low confidence
/// (issue #602): the rewrite would risk breaking a consumer fallow's graph
/// cannot see. The skip is recorded on `plan` so the orchestrator surfaces
/// it; the export stays reported by `fallow dead-code`.
///
/// A removal is also withheld while a re-export that the run keeps still
/// names the export (issue #4636). Without this rule the kept re-export
/// points at a declaration that is no longer exported, and the type check
/// of the fixed code fails. For the same reason, the `export` keyword of a
/// declaration that exports more than one name stays while the run keeps
/// one of these names (issue #4659).
///
/// The analysis does not count an import binding that its file never reads
/// as a use, so the export that it names can be unused. The removal of the
/// export then also removes each such binding. The removal of an export list
/// specifier also removes the import that only this specifier read. A removal
/// is withheld while one of these bindings cannot go, for example because its
/// declaration shares a line with other code (issue #5822).
pub(super) fn apply_export_fixes(input: &mut ExportFixInput<'_, '_, '_>) {
    let mut file_plans = plan_export_fixes(input);
    let erased = ErasedImports::new(
        input.re_exports,
        input.imports,
        input.package_imports,
        input.project_locals,
        input.plan.reader(),
    );
    settle_exports_and_importers(input, &erased, &mut file_plans);
    let mut unread_by_file = unread_imports_of_planned_files(input.imports, &file_plans);

    for mut file_plan in file_plans {
        file_plan
            .withheld
            .sort_by_key(|(f, _)| std::cmp::Reverse(f.line_idx));
        for (fix, reason) in &file_plan.withheld {
            push_withheld_export_entry(input, (file_plan.path, file_plan.relative), fix, *reason);
        }
        let lines: Vec<&str> = file_plan
            .content
            .split(file_plan.meta.line_ending)
            .collect();
        let mut rewrites = rewrite_list_statements(&file_plan.lists, &mut file_plan.fixes);
        let import_removals =
            plan_file_import_removals(&file_plan, &erased, &rewrites, &mut unread_by_file);
        file_plan.lists.drop_redundant_module_loads(
            file_plan.path,
            &lines,
            &import_removals,
            &mut rewrites,
            |names, specifier| erased.re_export_loads_no_module(file_plan.path, specifier, names),
        );
        if file_plan.fixes.is_empty() {
            queue_import_removals(
                input,
                (file_plan.path, &file_plan.content),
                file_plan.meta.line_ending,
                &import_removals,
            );
            continue;
        }
        file_plan.fixes.sort_by_key(|f| {
            (
                std::cmp::Reverse(f.edit_line()),
                std::cmp::Reverse(f.line_idx),
            )
        });

        let edits = export_source_edits(
            &file_plan.content,
            file_plan.meta.line_ending,
            file_plan.index.as_ref(),
            &file_plan.fixes,
            &rewrites,
            &import_removals,
        );
        if input.plan.sources_mut().queue(file_plan.path, edits) != QueueOutcome::Queued {
            continue;
        }
        if input.dry_run {
            push_dry_run_export_fixes(
                input.output,
                (input.fixes, &mut *input.plan),
                file_plan.relative,
                file_plan.path,
                &file_plan.fixes,
            );
            if !matches!(input.output, OutputFormat::Json) {
                preview_removals(
                    input.plan,
                    (file_plan.path, file_plan.relative),
                    &import_removals,
                );
            }
        } else {
            for fix in &file_plan.fixes {
                push_export_fix_json(
                    input.fixes,
                    file_plan.relative,
                    file_plan.path,
                    fix,
                    Some(true),
                );
            }
        }
    }
}

/// Settle which exports stay, and queue the import removals of the files that
/// have no plan. An import removal that does not queue keeps its export, so
/// the exports then settle again.
fn settle_exports_and_importers(
    input: &mut ExportFixInput<'_, '_, '_>,
    erased: &ErasedImports<'_>,
    file_plans: &mut [FileExportPlan<'_>],
) {
    let mut kept_imports = KeptImports::default();
    let mut checked = CheckedImporters::default();
    settle_kept_exports(input, erased, file_plans, (&mut kept_imports, &mut checked));
    let unqueued = queue_importer_removals(input, erased, file_plans);
    if !unqueued.is_empty() {
        kept_imports.extend(unqueued);
        settle_kept_exports(input, erased, file_plans, (&mut kept_imports, &mut checked));
    }
}

/// Read each file with findings and collect the edits that its text allows.
fn plan_export_fixes<'a>(input: &mut ExportFixInput<'a, '_, '_>) -> Vec<FileExportPlan<'a>> {
    let root = input.root;
    let mut file_plans = Vec::new();
    for (path, file_exports) in super::in_path_order(input.exports_by_file) {
        let relative = path.strip_prefix(root).unwrap_or(path);

        let caveats = input
            .caveats_by_file
            .get(path)
            .map_or(&[][..], |caveats| caveats.as_slice());
        if let Some(reason) =
            low_confidence_skip_reason(relative, path, input.unresolved_import_files, caveats)
        {
            input
                .plan
                .skip_with_caveats(path.clone(), reason, caveats.to_vec());
            continue;
        }

        let Some((content, meta)) = read_source_snapshot(root, path, input.hashes, input.plan)
        else {
            continue;
        };
        if skip_generated_source(root, path, &content, input.plan) {
            continue;
        }
        let lines: Vec<&str> = content.split(meta.line_ending).collect();
        let mut lists = ExportListIndex::new(path, &content);
        let index = SourceEditIndex::parse(path, &content);
        let mut fixes = collect_export_line_fixes(&lines, file_exports, &mut lists, index.as_ref());
        let type_only_fixes: FxHashSet<(usize, String)> = file_exports
            .iter()
            .filter(|export| export.is_type_only)
            .map(|export| {
                (
                    export.line.saturating_sub(1) as usize,
                    export.export_name.clone(),
                )
            })
            .collect();
        rewrite_list_statements(&lists, &mut fixes);
        drop(lines);
        if fixes.is_empty() {
            continue;
        }
        file_plans.push(FileExportPlan {
            path,
            relative,
            content,
            meta,
            lists,
            index,
            fixes,
            type_only_fixes,
            withheld: Vec::new(),
        });
    }
    file_plans
}

/// Withhold planned removals until each removal that stays planned can also
/// remove the imports that depend on it.
///
/// A withheld removal keeps its export list specifier, so an import that the
/// run planned to remove can become one that stays, and the reverse. The loop
/// runs until `kept_imports` has no new entry.
///
/// The files without removals of their own go first. A specifier that such a
/// file keeps can be the use that keeps an import, so the other specifiers of
/// that import can still go.
fn settle_kept_exports(
    input: &mut ExportFixInput<'_, '_, '_>,
    erased: &ErasedImports<'_>,
    file_plans: &mut [FileExportPlan<'_>],
    (kept_imports, checked): (&mut KeptImports, &mut CheckedImporters),
) {
    loop {
        withhold_removals_of_kept_exports(file_plans, input.re_exports, kept_imports);
        let known = kept_imports.len();
        kept_imports.extend(unremovable_imports_of_unplanned_files(
            input, erased, file_plans, checked,
        ));
        if kept_imports.len() > known {
            continue;
        }
        kept_imports.extend(unremovable_imports_of_planned_files(
            input.imports,
            erased,
            file_plans,
            checked,
        ));
        if kept_imports.len() == known {
            return;
        }
    }
}

/// Withhold each planned removal whose export the run must keep.
///
/// A removal is withheld when a kept re-export still names the export, or
/// when the `export` keyword of its declaration also exports a name that the
/// run keeps. A re-export is kept when the run does not remove it. Each
/// withheld removal keeps more exports, so the loop runs until no removal
/// changes.
///
/// The check sees only the re-exports in the module graph. A file that
/// `ignorePatterns` excludes from the analysis is not in the graph, so a
/// re-export in such a file cannot hold a removal back.
fn withhold_removals_of_kept_exports(
    file_plans: &mut [FileExportPlan<'_>],
    re_exports: &[NamedReExport],
    kept_imports: &KeptImports,
) {
    loop {
        let planned: FxHashSet<(&Path, &str)> = file_plans
            .iter()
            .flat_map(|file_plan| {
                file_plan
                    .fixes
                    .iter()
                    .map(|fix| (file_plan.path, fix.export_name.as_str()))
            })
            .collect();
        let named_by_kept: FxHashSet<(&Path, &str)> = re_exports
            .iter()
            .filter(|re_export| {
                !planned.contains(&(re_export.path.as_path(), re_export.exported_name.as_str()))
            })
            .map(|re_export| {
                (
                    re_export.source_path.as_path(),
                    re_export.imported_name.as_str(),
                )
            })
            .collect();

        let mut changed = false;
        for file_plan in file_plans.iter_mut() {
            let path = file_plan.path;
            for fix in std::mem::take(&mut file_plan.fixes) {
                let reason = if named_by_kept.contains(&(path, fix.export_name.as_str())) {
                    SkipReason::KeptReExport
                } else if kept_imports.contains(&(path.to_path_buf(), fix.export_name.clone())) {
                    SkipReason::KeptImport
                } else {
                    file_plan.fixes.push(fix);
                    continue;
                };
                changed = true;
                file_plan.withheld.push((fix, reason));
            }
            changed |= withhold_partial_shared_declarations(file_plan);
        }
        if !changed {
            return;
        }
    }
}

/// Withhold each removal of a shared declaration that the file plan does not
/// remove for every name of the declaration. A statement is shared when its
/// `export` keyword exports more than one name. Returns true when it
/// withholds a removal.
fn withhold_partial_shared_declarations(file_plan: &mut FileExportPlan<'_>) -> bool {
    let Some(index) = file_plan.index.as_ref() else {
        return false;
    };
    let fixes = std::mem::take(&mut file_plan.fixes);
    let planned: FxHashSet<&str> = fixes.iter().map(|fix| fix.export_name.as_str()).collect();
    let is_type_only = |fix: &ExportFix| {
        file_plan
            .type_only_fixes
            .contains(&(fix.line_idx, fix.export_name.clone()))
    };
    let planned_values: FxHashSet<&str> = fixes
        .iter()
        .filter(|fix| !is_type_only(fix))
        .map(|fix| fix.export_name.as_str())
        .collect();
    let planned_types: FxHashSet<&str> = fixes
        .iter()
        .filter(|fix| is_type_only(fix))
        .map(|fix| fix.export_name.as_str())
        .collect();
    let partial: FxHashSet<u32> = fixes
        .iter()
        .filter_map(|fix| match fix.edit {
            ExportEdit::Keyword { start, .. } => Some(start),
            ExportEdit::EnumDeclaration(_) | ExportEdit::List(_) => None,
        })
        .filter(|start| {
            index.statement_at(*start).is_some_and(|statement| {
                shared_declaration_in_use(statement, |name| planned.contains(name))
                    || merged_declaration_in_use(
                        index,
                        statement,
                        |name| planned_values.contains(name),
                        |name| planned_types.contains(name),
                    )
            })
        })
        .collect();
    drop(planned);
    drop(planned_values);
    drop(planned_types);
    let (withheld, kept): (Vec<ExportFix>, Vec<ExportFix>) = fixes.into_iter().partition(
        |fix| matches!(fix.edit, ExportEdit::Keyword { start, .. } if partial.contains(&start)),
    );
    file_plan.fixes = kept;
    let changed = !withheld.is_empty();
    file_plan.withheld.extend(
        withheld
            .into_iter()
            .map(|fix| (fix, SkipReason::SharedDeclarationInUse)),
    );
    changed
}

/// Rewrite each list statement for the names that its fixes remove, and
/// keep only the list fixes that the rewrite applies.
///
/// The rewrite matches the exported name of each specifier. A fix whose name
/// the statement does not export, or a statement that has no safe text edit,
/// is not planned, so the report never claims an edit that does not happen.
/// Returns the rewrite of each statement, keyed by its first line.
fn rewrite_list_statements(
    lists: &ExportListIndex,
    fixes: &mut Vec<ExportFix>,
) -> FxHashMap<usize, ListRewriteOutcome> {
    let mut names_by_statement: FxHashMap<usize, (ExportListStatement, Vec<&str>)> =
        FxHashMap::default();
    for fix in fixes.iter() {
        if let ExportEdit::List(statement) = fix.edit {
            names_by_statement
                .entry(statement.start_line)
                .or_insert_with(|| (statement, Vec::new()))
                .1
                .push(fix.export_name.as_str());
        }
    }
    let rewrites: FxHashMap<usize, ListRewriteOutcome> = names_by_statement
        .into_iter()
        .filter_map(|(start, (statement, names))| {
            lists
                .rewrite(statement, &names)
                .map(|outcome| (start, outcome))
        })
        .collect();
    fixes.retain(|fix| match fix.edit {
        ExportEdit::List(statement) => rewrites
            .get(&statement.start_line)
            .is_some_and(|outcome| outcome.removed.contains(&fix.export_name)),
        ExportEdit::Keyword { .. } | ExportEdit::EnumDeclaration(_) => true,
    });
    rewrites
}

/// Emit the entry of an export removal that the run withholds. Withholding
/// is per export, not per file rewrite, so the entry never reaches the
/// per-file skip list of the plan.
fn push_withheld_export_entry(
    input: &mut ExportFixInput<'_, '_, '_>,
    (path, relative): (&Path, &Path),
    fix: &ExportFix,
    reason: SkipReason,
) {
    let relative_display = relative.to_string_lossy().replace('\\', "/");
    if input.dry_run && !matches!(input.output, OutputFormat::Json) {
        let why = match reason {
            SkipReason::SharedDeclarationInUse => {
                "this export shares its export status with a declaration that is in use"
            }
            SkipReason::KeptImport => "fix cannot safely remove an import that belongs to it",
            _ => "a re-export that this run keeps still names it",
        };
        let text = format!(
            "Would keep export in {relative_display}:{} `{}`: {why}",
            fix.line_idx + 1,
            fix.export_name,
        );
        input.plan.note(path, fix.line_idx + 1, text);
    }
    input.fixes.push(serde_json::json!({
        "type": "remove_export",
        "path": relative_display,
        "line": fix.line_idx + 1,
        "name": fix.export_name,
        "applied": false,
        "skipped": true,
        "skip_reason": reason.as_wire_str(),
        "help": reason.help(),
    }));
}

/// Where the entries of withheld export removals go.
pub(super) struct WithheldEntrySink<'a, 'reader> {
    pub(super) root: &'a Path,
    pub(super) plan: &'a mut FixPlan<'reader>,
    pub(super) output: OutputFormat,
    pub(super) dry_run: bool,
    pub(super) fixes: &'a mut Vec<serde_json::Value>,
}

/// Emit a withheld entry for each unused export that a file outside the
/// production scope imports (issue #5251). Production mode excludes test,
/// story and fixture files before the graph is built, so the export reads as
/// unused, but the removal of its `export` keyword breaks the import in such
/// a file. The caller does not plan these exports, so a shared declaration
/// or a re-export that names one of them stays too.
pub(super) fn withhold_test_imported_exports(
    sink: &mut WithheldEntrySink<'_, '_>,
    exports: &[&UnusedExport],
) {
    let reason = SkipReason::TestImporters;
    for export in exports {
        let relative = export.path.strip_prefix(sink.root).unwrap_or(&export.path);
        let relative_display = relative.to_string_lossy().replace('\\', "/");
        if sink.dry_run && !matches!(sink.output, OutputFormat::Json) {
            let text = format!(
                "Would keep export in {relative_display}:{} `{}`: a file that production mode excludes imports it",
                export.line, export.export_name,
            );
            sink.plan.note(&export.path, export.line as usize, text);
        }
        sink.fixes.push(serde_json::json!({
            "type": "remove_export",
            "path": relative_display,
            "line": export.line,
            "name": export.export_name,
            "applied": false,
            "skipped": true,
            "skip_reason": reason.as_wire_str(),
            "help": reason.help(),
        }));
    }
}

fn collect_export_line_fixes(
    lines: &[&str],
    file_exports: &[&fallow_types::results::UnusedExport],
    lists: &mut ExportListIndex,
    index: Option<&SourceEditIndex>,
) -> Vec<ExportFix> {
    file_exports
        .iter()
        .filter_map(|export| export_line_fix(lines, export, lists, index))
        .collect()
}

fn export_line_fix(
    lines: &[&str],
    export: &fallow_types::results::UnusedExport,
    lists: &mut ExportListIndex,
    index: Option<&SourceEditIndex>,
) -> Option<ExportFix> {
    let line_idx = export.line.saturating_sub(1) as usize;
    let line = *lines.get(line_idx)?;
    let after_export = line.trim_start().strip_prefix("export ");
    let list_fix = |lists: &mut ExportListIndex| {
        let statement = lists.statement_for_line(lines, line_idx)?;
        Some(ExportFix {
            line_idx,
            export_name: export.export_name.clone(),
            edit: ExportEdit::List(statement),
        })
    };
    if after_export.is_some_and(is_export_list) {
        return list_fix(lists);
    }
    let statement = index.and_then(|index| resolve_export_statement(index, export));
    let (Some(index), Some(statement)) = (index, statement) else {
        // The specifier of a list over several lines is on its own line, so
        // the reported line does not start with `export`.
        return if after_export.is_none() {
            list_fix(lists)
        } else {
            None
        };
    };
    let edit = statement_edit(index, lines, statement)?;
    Some(ExportFix {
        line_idx,
        export_name: export.export_name.clone(),
        edit,
    })
}

/// The edit that removes the export of `statement`: the whole enum when no
/// other text needs it, or else the `export` keyword.
fn statement_edit(
    index: &SourceEditIndex,
    lines: &[&str],
    statement: &ExportStatement,
) -> Option<ExportEdit> {
    if statement.kind == ExportStatementKind::Enum
        && let Some(range) = enum_statement_range(index, lines, statement)
    {
        return Some(ExportEdit::EnumDeclaration(range));
    }
    statement.keyword_edit()?;
    Some(ExportEdit::Keyword {
        start: statement.start,
        line: index.line_range(statement.start, statement.start + 1).0,
    })
}

/// Check if a line (after stripping `export `) is a named export list like `{ A, B } ...`
fn is_export_list(after_export: &str) -> bool {
    let s = after_export.trim_start();
    let s = s.strip_prefix("type").map_or(s, str::trim_start);
    s.starts_with('{')
}

fn push_dry_run_export_fixes(
    output: OutputFormat,
    (fixes, plan): (&mut Vec<serde_json::Value>, &mut FixPlan<'_>),
    relative: &Path,
    path: &Path,
    line_fixes: &[ExportFix],
) {
    for fix in line_fixes {
        if !matches!(output, OutputFormat::Json) {
            plan.preview(path, fix.line_idx + 1, dry_run_export_line(relative, fix));
        }
        push_export_fix_json(fixes, relative, path, fix, None);
    }
}

/// The byte edits of the planned export fixes of one file, against the
/// analysed text `content`.
///
/// Fixes are grouped by their edit line. On one line, each keyword edit
/// goes, and then the first other edit of the line.
fn export_source_edits(
    content: &str,
    line_ending: &str,
    index: Option<&SourceEditIndex>,
    line_fixes: &[ExportFix],
    rewrites: &FxHashMap<usize, ListRewriteOutcome>,
    import_removals: &[ImportRemoval],
) -> Vec<SourceEdit> {
    let mut edits = Vec::new();
    let mut line_indexes = Vec::new();

    let mut edit_lines: Vec<usize> = line_fixes.iter().map(ExportFix::edit_line).collect();
    edit_lines.dedup();
    for edit_line in edit_lines {
        let on_line = || line_fixes.iter().filter(|fix| fix.edit_line() == edit_line);
        for fix in on_line() {
            if let ExportEdit::Keyword { start, .. } = fix.edit
                && let Some(index) = index
                && let Some(statement) = index.statement_at(start)
            {
                edits.extend(keyword_edits(index, statement).map(SourceEdit::from));
            }
        }
        let Some(edit) = on_line()
            .map(|fix| fix.edit)
            .find(|edit| !matches!(edit, ExportEdit::Keyword { .. }))
        else {
            continue;
        };
        match edit {
            ExportEdit::EnumDeclaration(range) => {
                line_indexes.extend(range.start_line..=range.end_line);
            }
            ExportEdit::List(statement) => {
                match rewrites
                    .get(&statement.start_line)
                    .map(|outcome| &outcome.rewrite)
                {
                    Some(ListRewrite::Replace(rewritten)) if !rewritten.is_empty() => {
                        edits.push(line_edit(
                            content,
                            line_ending,
                            statement.start_line,
                            statement.end_line,
                            Some(rewritten),
                        ));
                    }
                    Some(_) => line_indexes.extend(statement.start_line..=statement.end_line),
                    None => {}
                }
            }
            ExportEdit::Keyword { .. } => {}
        }
    }

    push_import_removals(
        (content, line_ending),
        import_removals,
        &mut edits,
        &mut line_indexes,
    );
    edits.extend(line_deletions(content, line_ending, &line_indexes));
    edits
}

#[path = "importers.rs"]
mod importers;

#[cfg(test)]
use crate as fallow_engine;
#[cfg(test)]
#[path = "exports_unicode_span_oracle.rs"]
mod unicode_span_oracle;

#[cfg(test)]
#[path = "exports_syntax_tests.rs"]
mod syntax_tests;

#[cfg(test)]
#[path = "exports_tests.rs"]
mod tests;

#[cfg(test)]
mod merged_export_tests {
    use super::*;
    use crate::fix_plan::{FixSelection, PlanRequest};
    use fallow_types::output_dead_code::UnusedTypeFinding;
    use fallow_types::results::UnusedExport;

    fn make_unused_type(path: &Path, name: &str, line: u32, col: u32) -> UnusedTypeFinding {
        UnusedTypeFinding::with_actions(UnusedExport {
            path: path.to_path_buf(),
            export_name: name.to_owned(),
            is_type_only: true,
            line,
            col,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        })
    }

    fn no_read(_: &Path) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    }

    #[test]
    fn document_edits_withholds_merged_interface_when_class_is_live() {
        let path = Path::new("src/lib.ts");
        let source = "export interface Thing { a: number }\nexport class Thing { b = 1; }\n";
        let mut results = AnalysisResults::default();
        results
            .unused_types
            .push(make_unused_type(path, "Thing", 1, 17));
        let request = PlanRequest::document(
            Path::new("."),
            &results,
            &no_read,
            FixSelection::ExportKeywords,
        );
        let mut fixes = Vec::new();
        let edits = document_edits(&request, path, source, 0..2, &mut fixes);
        assert!(edits.is_empty(), "expected no edits, got {edits:?}");
        assert!(fixes.is_empty(), "expected no fixes");
    }

    #[test]
    fn document_edits_withholds_merged_interface_after_live_class() {
        let path = Path::new("src/lib.ts");
        let source = "export class Thing { b = 1; }\nexport interface Thing { a: number }\n";
        let mut results = AnalysisResults::default();
        results
            .unused_types
            .push(make_unused_type(path, "Thing", 2, 17));
        let request = PlanRequest::document(
            Path::new("."),
            &results,
            &no_read,
            FixSelection::ExportKeywords,
        );
        let mut fixes = Vec::new();
        let edits = document_edits(&request, path, source, 0..2, &mut fixes);
        assert!(edits.is_empty(), "expected no edits, got {edits:?}");
        assert!(fixes.is_empty(), "expected no fixes");
    }

    #[test]
    fn document_edits_allows_unexporting_independent_type_with_live_const() {
        let path = Path::new("src/lib.ts");
        let source = "export type Thing = number;\nexport const Thing = 1;\n";
        let mut results = AnalysisResults::default();
        results
            .unused_types
            .push(make_unused_type(path, "Thing", 1, 12));
        let request = PlanRequest::document(
            Path::new("."),
            &results,
            &no_read,
            FixSelection::ExportKeywords,
        );
        let mut fixes = Vec::new();
        let edits = document_edits(&request, path, source, 0..2, &mut fixes);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].start, 0);
        assert_eq!(edits[0].end, 7);
        assert_eq!(fixes.len(), 1);
    }

    /// With `effect.schemaExportsAsTypes`, an unused schema is an unused type
    /// whose declaration is a value.
    #[test]
    fn document_edits_unexports_a_schema_that_counts_as_a_type() {
        let path = Path::new("src/lib.ts");
        let source = "export const User = Schema.Struct({});\nexport const live = 1;\n";
        let mut finding = make_unused_type(path, "User", 1, 13);
        finding.export.is_type_only = false;
        let mut results = AnalysisResults::default();
        results.unused_types.push(finding);
        let request = PlanRequest::document(
            Path::new("."),
            &results,
            &no_read,
            FixSelection::ExportKeywords,
        );
        let mut fixes = Vec::new();
        let edits = document_edits(&request, path, source, 0..2, &mut fixes);
        assert_eq!(edits.len(), 1, "{edits:?}");
        assert_eq!((edits[0].start, edits[0].end), (0, 7));
    }
}
