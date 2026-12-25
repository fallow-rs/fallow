//! The base comparison of `fallow project info --entry-weight --base <REF>`.
//!
//! The command builds the module graph of the base revision in a temporary
//! worktree. It then compares the eager closure of each runtime entry on the
//! base with the eager closure on the working tree, by root-relative path.
//! The comparison uses the same rules as the `critical_entries` section of
//! the review brief (`audit_critical_entries.rs`). Each runtime entry of
//! either revision is one row.

use fallow_engine::programmatic::{DeadCodeRetention, SessionDeadCode, run_dead_code};
use fallow_engine::resolved_run::SessionAdjustmentsFlags;
use std::path::Path;

use fallow_config::PlannedAnalysis;
use fallow_engine::critical_entries::{
    CriticalEntryMatch, CriticalEntrySide, critical_entry_side, runtime_entry_paths,
};
use fallow_engine::module_graph::{RetainedModuleGraph, relative_key_path};
use fallow_engine::repo_refs::{BaseAnalysisRoot, TemporaryBaseWorktree};
use fallow_engine::resolved_run::ResolvedRun;
use fallow_output::EntryWeightBaseComparison;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::critical_entries::{CompareInput, compare};
use crate::audit::worktree_cache::{WorktreeParseCache, WriteBack};

/// The inputs of one base comparison.
pub struct BaseComparisonInput<'a> {
    /// The resolved run of the working tree.
    pub head_run: &'a ResolvedRun,
    /// The config of the working tree.
    pub config: &'a fallow_config::ResolvedConfig,
    /// The module graph of the working tree.
    pub head_graph: &'a RetainedModuleGraph,
    /// The git ref of the base revision.
    pub base_ref: &'a str,
}

/// Compare the eager closure of each runtime entry with the base revision.
///
/// # Errors
///
/// Returns a message when git cannot create the base worktree, or when the
/// base revision cannot be analyzed.
pub fn compare_with_base(
    input: &BaseComparisonInput<'_>,
) -> Result<EntryWeightBaseComparison, String> {
    let root = input.config.root.as_path();
    // The base revision is the merge base of the ref and HEAD, as in `fallow
    // audit`. The rename and changed-file diffs start from the same commit,
    // so a commit on the base branch after the fork is not part of the change.
    let base_commit = fallow_engine::repo_refs::short_merge_base(root, input.base_ref)
        .unwrap_or_else(|| input.base_ref.to_string());
    let renames = rename_map(root, &base_commit);
    let worktree =
        TemporaryBaseWorktree::create(root, &base_commit, &input.config.workspace_patterns)
            .map_err(|err| format!("--base {}: {err}", input.base_ref))?;
    let base = match fallow_engine::repo_refs::resolve_base_analysis_root(root, worktree.path()) {
        BaseAnalysisRoot::Present(base_root) => {
            // The base run canonicalizes its root, so the module paths of the
            // base graph are under the canonical root.
            let base_root = dunce::canonicalize(&base_root).unwrap_or(base_root);
            Some(base_side(input, &base_root, &renames)?)
        }
        // The base commit does not have the analysis root, so the base has
        // no entries.
        BaseAnalysisRoot::NewInHead(_) => None,
    };
    let (base_entries, base_side) = base.unwrap_or_default();

    let head_entries = runtime_entry_paths(input.head_graph, root);
    let mut selectors: Vec<String> = head_entries
        .iter()
        .chain(base_entries.iter())
        .cloned()
        .collect();
    selectors.sort_unstable();
    selectors.dedup();

    let mut head_side = critical_entry_side(input.head_graph, root, &selectors, true);
    keep_entries(&mut head_side, &selectors, &head_entries);
    let changed: FxHashSet<String> =
        fallow_engine::changed_files::changed_files(root, &base_commit)
            .map(|files| {
                files
                    .iter()
                    .map(|path| relative_key_path(path, root))
                    .collect()
            })
            .unwrap_or_default();
    let report = compare(&CompareInput {
        selectors: &selectors,
        head: Some(&head_side),
        base: Some((&base_side.for_selectors(&selectors), &[])),
        changed: &changed,
        root,
    });
    Ok(EntryWeightBaseComparison {
        base_ref: input.base_ref.to_string(),
        entries: report.entries,
    })
}

/// The module graph of the base revision.
#[derive(Default)]
struct BaseGraph {
    graph: Option<RetainedModuleGraph>,
    root: std::path::PathBuf,
    /// The runtime entries of the base, under their base paths.
    entries: Vec<String>,
    /// The renames since the base, from base path to head path.
    renames: FxHashMap<String, String>,
}

impl BaseGraph {
    /// The base side for `selectors`. A selector that is not a runtime entry
    /// of the base matches no module.
    fn for_selectors(&self, selectors: &[String]) -> CriticalEntrySide {
        let Some(graph) = self.graph.as_ref() else {
            return CriticalEntrySide {
                entries: vec![CriticalEntryMatch::Missing; selectors.len()],
            };
        };
        // A selector names the head path. A renamed entry has its base path
        // on the base revision.
        let to_base: FxHashMap<&str, &str> = self
            .renames
            .iter()
            .map(|(from, to)| (to.as_str(), from.as_str()))
            .collect();
        let base_paths: Vec<String> = selectors
            .iter()
            .map(|selector| {
                to_base
                    .get(selector.as_str())
                    .map_or_else(|| selector.clone(), |from| (*from).to_string())
            })
            .collect();
        let mut side = critical_entry_side(graph, &self.root, &base_paths, false);
        keep_entries(&mut side, &base_paths, &self.entries);
        side.remap_eager_paths(&self.renames);
        side
    }
}

fn base_side(
    input: &BaseComparisonInput<'_>,
    base_root: &Path,
    renames: &FxHashMap<String, String>,
) -> Result<(Vec<String>, BaseGraph), String> {
    let no_cache = *input.head_run.settings().no_cache.value();
    let _parse_cache = (!no_cache).then(|| {
        WorktreeParseCache::lend(
            &input.config.root,
            &input.config.cache_dir,
            base_root,
            WriteBack::No,
        )
    });
    let base_run = crate::audit::runs::base_worktree_run(input.head_run, base_root, no_cache)
        .map_err(|err| {
            crate::cli_production::resolve_error_message(&err, &input.config.root, None)
        })?;
    let runnable = crate::cli_production::runnable(&base_run, PlannedAnalysis::DeadCode)
        .ok_or_else(|| "--base: the base revision runs no dead-code analysis".to_string())?;
    let analysis_error = |err: fallow_engine::EngineError| format!("--base analysis error: {err}");
    let session = runnable.open_session_adjusted(fallow_engine::resolved_run::SessionAdjustments {
        flags: SessionAdjustmentsFlags::QUIET,
        ..Default::default()
    });
    let graph = run_dead_code(SessionDeadCode {
        session: &session,
        retention: DeadCodeRetention::Trace,
    })
    .map_err(analysis_error)?
    .graph
    .ok_or_else(|| "--base: the base analysis kept no module graph".to_string())?;
    let entries = runtime_entry_paths(&graph, base_root);
    // A base entry is named by its head path, so a renamed entry is one row.
    let mut head_named: Vec<String> = entries
        .iter()
        .map(|path| renames.get(path).cloned().unwrap_or_else(|| path.clone()))
        .collect();
    head_named.sort_unstable();
    Ok((
        head_named,
        BaseGraph {
            graph: Some(graph),
            root: base_root.to_path_buf(),
            entries,
            renames: renames.clone(),
        },
    ))
}

/// The renames since `base_ref`, from the root-relative base path to the
/// root-relative head path.
fn rename_map(root: &Path, base_ref: &str) -> FxHashMap<String, String> {
    // Git names the renamed files under its canonical top-level directory.
    let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    fallow_engine::audit::audit_run::renamed_files(root, base_ref)
        .iter()
        .filter_map(|rename| {
            let from = relative_key_path(&rename.from, &canonical);
            let to = relative_key_path(&rename.to, &canonical);
            // A file that moves into or out of the root has no root-relative
            // path on one side, so it is no rename for this comparison.
            let inside = |path: &str| !Path::new(path).is_absolute();
            (from != to && inside(&from) && inside(&to)).then_some((from, to))
        })
        .collect()
}

/// Keep a match only when it is the runtime entry with the exact path of its
/// selector. Each other match becomes a missing match, so a module that is
/// no runtime entry on one revision counts as an entry that the revision
/// does not have. A selector is an exact path, so a match without the
/// extension, or an ambiguous match, does not count.
fn keep_entries(side: &mut CriticalEntrySide, selectors: &[String], entries: &[String]) {
    let entries: FxHashSet<&str> = entries.iter().map(String::as_str).collect();
    for (entry, selector) in side.entries.iter_mut().zip(selectors) {
        let keep = matches!(entry, CriticalEntryMatch::Found(found)
            if found.path == *selector && entries.contains(found.path.as_str()));
        if !keep {
            *entry = CriticalEntryMatch::Missing;
        }
    }
}
