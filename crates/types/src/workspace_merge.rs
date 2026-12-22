//! The fold of two `workspace_diagnostics[]` lists into one.

use std::path::Path;

use rustc_hash::{FxBuildHasher, FxHashSet};

use super::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};

/// Concatenate two diagnostic lists, keeping the first occurrence of each
/// `(kind, path)` pair and the order of `primary` followed by the entries only
/// `secondary` has.
///
/// The single place diagnostics from two observation points are folded
/// together: an engine session's own capture plus the run registry, and
/// the combined run's per-analysis lists (issue #2366). A combined run walks
/// the project once per analysis, and per-analysis `production` modes can make
/// those walks see different file sets, so no single observation point holds
/// everything the run recorded; the union does, and folding it the same way
/// everywhere is what keeps the CLI and the programmatic route answering
/// identically.
///
/// The key is the WHOLE kind, payload included, not its
/// [`id`](WorkspaceDiagnosticKind::id). Two entries can share a kind id and a
/// path and still be two distinct diagnostics: overlapping workspace globs
/// (`["packages/*", "packages/*/*"]`) each report the same package-less
/// directory with their own `pattern`, and the standalone envelopes report
/// both. An id-keyed fold silently dropped the second one.
#[must_use]
pub fn merge_workspace_diagnostics(
    primary: Vec<WorkspaceDiagnostic>,
    secondary: Vec<WorkspaceDiagnostic>,
) -> Vec<WorkspaceDiagnostic> {
    let total = primary.len() + secondary.len();
    if total <= 1 {
        let mut merged = primary;
        merged.extend(secondary);
        return merged;
    }
    let (keep_primary, keep_secondary, all_primary_kept) = {
        let mut seen: FxHashSet<(&WorkspaceDiagnosticKind, &Path)> =
            FxHashSet::with_capacity_and_hasher(total, FxBuildHasher);
        let mut all_primary_kept = true;
        let keep_primary: Vec<bool> = primary
            .iter()
            .map(|diagnostic| {
                let kept = seen.insert((&diagnostic.kind, diagnostic.path.as_path()));
                all_primary_kept &= kept;
                kept
            })
            .collect();
        let keep_secondary: Vec<bool> = secondary
            .iter()
            .map(|diagnostic| seen.insert((&diagnostic.kind, diagnostic.path.as_path())))
            .collect();
        (keep_primary, keep_secondary, all_primary_kept)
    };
    if secondary.is_empty() && all_primary_kept {
        return primary;
    }
    let mut merged = Vec::with_capacity(total);
    for (diagnostic, keep) in primary.into_iter().zip(keep_primary) {
        if keep {
            merged.push(diagnostic);
        }
    }
    for (diagnostic, keep) in secondary.into_iter().zip(keep_secondary) {
        if keep {
            merged.push(diagnostic);
        }
    }
    merged
}

/// Concatenate diagnostic slices, keeping the first occurrence of each
/// `(kind, path)` pair and cloning only the entries kept.
#[must_use]
pub fn merge_workspace_diagnostic_slices(
    slices: &[&[WorkspaceDiagnostic]],
) -> Vec<WorkspaceDiagnostic> {
    let max_len = slices.iter().map(|slice| slice.len()).max().unwrap_or(0);
    if max_len == 0 {
        return Vec::new();
    }
    let mut merged = Vec::with_capacity(max_len);
    let mut seen: FxHashSet<(&WorkspaceDiagnosticKind, &Path)> =
        FxHashSet::with_capacity_and_hasher(max_len, FxBuildHasher);
    for slice in slices {
        for diagnostic in *slice {
            if seen.insert((&diagnostic.kind, diagnostic.path.as_path())) {
                merged.push(diagnostic.clone());
            }
        }
    }
    merged
}

/// The filter for a list that states facts of the whole run, such as the root of
/// the audit and combined envelopes. It keeps each diagnostic except
/// `no-source-files-analyzed`.
///
/// Each file walk records that kind for itself, and CI fails a job on it. With a
/// production mode for one analysis, only that analysis can be without a source
/// file. The filter therefore keeps the first entry of the kind, and only when
/// each list of `analyses` has it. Leave an analysis out that took its file list
/// from another one: its own list has no entry for the walk.
pub fn whole_run_diagnostics<'a>(
    analyses: impl IntoIterator<Item = &'a [WorkspaceDiagnostic]>,
) -> impl FnMut(&WorkspaceDiagnostic) -> bool {
    let states_no_source_files = |diagnostic: &WorkspaceDiagnostic| {
        matches!(
            diagnostic.kind,
            WorkspaceDiagnosticKind::NoSourceFilesAnalyzed { .. }
        )
    };
    let mut state_empty_run = analyses
        .into_iter()
        .all(|diagnostics| diagnostics.iter().any(states_no_source_files));
    move |diagnostic| !states_no_source_files(diagnostic) || std::mem::take(&mut state_empty_run)
}

/// Keep the first occurrence of each `(kind, path)` pair in one list.
///
/// The single-list form of [`merge_workspace_diagnostics`], applied where
/// diagnostics are produced rather than where two observation points are
/// folded: workspace discovery reads `package.json` `workspaces`,
/// `pnpm-workspace.yaml` `packages`, `deno.json` `workspace` and the root
/// `tsconfig.json` references additively, so a repository that declares one
/// glob in two of them reports every package-less directory under it twice.
/// Deduplicating at that source is what keeps the JSON envelopes, the
/// aggregated stderr warning and the run registry telling one story
/// (issue #2366).
#[must_use]
pub fn dedupe_workspace_diagnostics(
    diagnostics: Vec<WorkspaceDiagnostic>,
) -> Vec<WorkspaceDiagnostic> {
    merge_workspace_diagnostics(diagnostics, Vec::new())
}
