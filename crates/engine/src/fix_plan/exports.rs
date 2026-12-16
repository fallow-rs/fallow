//! Decisions for export removals in a single document or a batch.

use std::path::{Path, PathBuf};

use fallow_types::output_dead_code::{MutationEvidence, ReachabilityCaveat, TestImporters};
use fallow_types::results::{AnalysisResults, UnusedExport};
use rustc_hash::{FxHashMap, FxHashSet};

use super::SourceEdit;
use crate::source_edits::{ExportStatement, SourceEditIndex, SpanEdit};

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
pub fn blocked_export_names(results: &AnalysisResults) -> FxHashSet<(&Path, &str)> {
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
pub struct ExportCandidates<'a> {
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

/// One independent edit and the finding that requests it.
pub struct ExportRemoval<'a> {
    /// The original finding.
    pub export: &'a UnusedExport,
    /// The category of the finding.
    pub kind: ExportKind,
    /// The byte range in the original document.
    pub edit: SpanEdit,
    /// The edit that appends `export {};` when the removal takes away the
    /// last `import` or `export` statement of the file. Without it the file
    /// stops being a module.
    pub module_marker: Option<SpanEdit>,
}

/// Plan independent keyword removals on the selected zero-based lines.
/// All eligible findings in the file count as evidence for shared declarations.
pub fn plan_export_keyword_removals<'a>(
    results: &'a AnalysisResults,
    path: &Path,
    source: &str,
    lines: std::ops::RangeInclusive<u32>,
) -> Vec<ExportRemoval<'a>> {
    let values = results
        .unused_exports
        .iter()
        .filter(|f| {
            f.export.path == path
                && ExportEvidence::new(*f, f.test_importers.as_ref()).allows_removal()
        })
        .map(|f| (&f.export, ExportKind::Value));
    let types = results
        .unused_types
        .iter()
        .filter(|f| {
            f.export.path == path
                && ExportEvidence::new(*f, f.test_importers.as_ref()).allows_removal()
        })
        .map(|f| (&f.export, ExportKind::Type));
    let unused: Vec<_> = values.chain(types).collect();
    let mut candidates = unused
        .iter()
        .copied()
        .filter(|(export, _)| lines.contains(&export.line.saturating_sub(1)))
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
    candidates
        .filter_map(|(export, kind)| {
            let statement = resolve_export_statement(&index, export)?;
            let (first, last) = index.line_range(statement.start, statement.end);
            let removable = |name: &str| {
                unused.iter().any(|(finding, _)| {
                    finding.export_name == name
                        && (first..=last).contains(&(finding.line.saturating_sub(1) as usize))
                })
            };
            let edit = statement.keyword_edit()?;
            let module_marker = facts
                .check_edits_keeping_module(path, source, std::slice::from_ref(&edit), removable)
                .ok()?;
            Some(ExportRemoval {
                export,
                kind,
                edit,
                module_marker,
            })
        })
        .collect()
}

/// Resolve a finding by name, line and column in the original source.
pub fn resolve_export_statement<'a>(
    index: &'a SourceEditIndex,
    export: &UnusedExport,
) -> Option<&'a ExportStatement> {
    index
        .export_statement(&export.export_name, export.line, export.col)
        .ok()
}

/// A batch must keep the keyword if it also exports a name outside the plan.
pub fn shared_declaration_in_use(
    statement: &ExportStatement,
    planned: impl Fn(&str) -> bool,
) -> bool {
    statement.names.len() > 1 && statement.names.iter().any(|name| !planned(name))
}

/// The byte edits for one keyword and its merged declarations.
/// The caller checks all edits together with [`super::SourceSnapshots::check_edits`].
pub fn batch_keyword_edits<'a>(
    index: &'a SourceEditIndex,
    statement: &'a ExportStatement,
) -> impl Iterator<Item = SourceEdit> {
    same_name_statements(index, statement)
        .filter_map(ExportStatement::keyword_edit)
        .map(SourceEdit::from)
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
