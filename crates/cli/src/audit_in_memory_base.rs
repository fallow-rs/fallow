//! In-memory base snapshot execution for `fallow audit`.
//!
//! When an audit only modifies existing standard JS/TS source files (plus
//! optional non-behavioral docs or cache artifacts) and `base_ref` is an
//! ancestor of `HEAD`, this module runs HEAD while capturing reusable state
//! (discovered files, workspaces, plugins, entry points, unchanged parses and
//! import resolutions, duplication token corpus, and unchanged CSS scan state)
//! and replays only the modified base files in memory without creating a base
//! worktree.

use crate::audit::AuditAnalysisSelectionFlags;
use fallow_engine::programmatic::{AuditHost, CombinedPlan};

use crate::audit::AuditFlags;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{IgnoreExportsUsedInFileConfig, PlannedAnalysis};
use fallow_engine::audit::audit_run::{
    AuditAnalysesView, AuditKeySnapshot, AuditRunInput, DeadCodeView, DuplicationView,
    InMemoryBaseFiles, InMemoryBaseOutcome, InMemoryBaseResult, base_focus_files,
    inspect_base_files_for_in_memory_with_options, is_git_ancestor,
    is_in_memory_base_path_candidate, renamed_files,
};
use fallow_engine::audit_delta::{AuditDeadCodeDeltaSlot, AuditDeadCodeDeltaState};
use fallow_engine::changed_files::RenamedFile;
use fallow_engine::duplication::{AuditDupeDeltaSlot, AuditDupeDeltaState};
use fallow_engine::health::{AuditCssDeltaSlot, AuditCssDeltaState, HealthDeltaMode};
use fallow_engine::resolved_run::ResolvedRun;
use rustc_hash::{FxHashMap, FxHashSet};

use super::audit_health::{AuditHealthPass, run_audit_health_with_delta};
use super::cache::AuditBaseSnapshotCacheKey;
use super::dead_code::{CheckPass, run_audit_check_and_duplication};
use super::{
    AuditArtifacts, AuditOptions, AuditTypeAwareOptions, HeadAnalyses,
    compute_brief_changed_exports, compute_brief_co_change_gaps, compute_brief_diff_evidence,
    compute_brief_export_lines, compute_brief_focus_facts, compute_brief_impact_closure,
    compute_brief_internal_consumers, compute_brief_package_importers,
    compute_brief_partition_order, compute_brief_search_gaps, compute_brief_test_adjacency,
    compute_brief_test_reach, compute_brief_test_reach_base_exports, diff_touched_exports,
    review_deltas, shared_diff,
};
use crate::base_worktree::git_rev_parse;
use crate::check::{FindingFilters, RunHandover};
use crate::health::HealthResult;

/// Delta capture slots passed into HEAD's three analyses when attempting
/// in-memory base execution.
struct HeadDeltaSlots<'a> {
    dead_code: &'a AuditDeadCodeDeltaSlot,
    duplication: &'a AuditDupeDeltaSlot,
    css: &'a AuditCssDeltaSlot,
}

/// The head pass can also capture a delta for in-memory replay.
#[derive(Clone, Copy)]
pub(super) struct HeadPass<'a> {
    pub(super) run: &'a ResolvedRun,
    pub(super) plan: CombinedPlan,
    pub(super) changed_files: &'a FxHashSet<PathBuf>,
}

impl<'a> HeadPass<'a> {
    pub(super) fn new(
        opts: &AuditOptions<'_>,
        run: &'a ResolvedRun,
        changed_files: &'a FxHashSet<PathBuf>,
    ) -> Self {
        let plan = fallow_engine::programmatic::AuditPass::new(
            &opts.engine_options(),
            run,
            fallow_engine::programmatic::AuditFiles::Head(changed_files),
            opts.flags.contains(AuditFlags::BRIEF),
        )
        .plan;
        Self {
            run,
            plan,
            changed_files,
        }
    }
}

pub(super) fn run_audit_head_analyses(
    opts: &AuditOptions<'_>,
    head: HeadPass<'_>,
    type_aware: AuditTypeAwareOptions<'_>,
    changed_since: Option<&str>,
) -> Result<HeadAnalyses, ExitCode> {
    run_audit_head_analyses_with_delta(opts, head, type_aware, changed_since, None)
}

fn run_audit_head_analyses_with_delta(
    opts: &AuditOptions<'_>,
    head: HeadPass<'_>,
    type_aware: AuditTypeAwareOptions<'_>,
    changed_since: Option<&str>,
    delta: Option<HeadDeltaSlots<'_>>,
) -> Result<HeadAnalyses, ExitCode> {
    let HeadPass {
        run,
        plan,
        changed_files,
    } = head;
    let share_dead_code_parse_with_health = plan.contains(CombinedPlan::SHARE_HEALTH);
    let pass = CheckPass {
        run,
        changed_since,
        changed_files: Some(changed_files),
        retain_modules_for_health: share_dead_code_parse_with_health,
        public_api_signatures: opts.flags.contains(AuditFlags::BRIEF),
        snapshot: fallow_config::AnalysisSnapshot::Current,
        handover: RunHandover {
            delta_base: delta.as_ref().map(|d| d.dead_code),
            ..RunHandover::default()
        },
        delta_duplication: delta.as_ref().map(|d| d.duplication),
    };
    let (mut check, duplication) = run_audit_check_and_duplication(opts, type_aware, pass, plan)?;
    let brief_diff_evidence = if opts.flags.contains(AuditFlags::BRIEF)
        && let Some(ref mut check) = check
    {
        populate_head_brief_facts(opts, check, changed_since, changed_files)
    } else {
        None
    };
    let shared_parse = if share_dead_code_parse_with_health {
        check.as_mut().and_then(|r| r.shared_parse.take())
    } else {
        None
    };
    let reusable_changed_files =
        (opts.scope.is_none() && opts.walkthrough_file.is_none()).then_some(changed_files);
    let health_delta = delta.map(|d| HealthDeltaMode::Capture {
        changed_files,
        slot: d.css,
    });
    let health = run_audit_health_with_delta(AuditHealthPass {
        opts,
        run,
        changed_since,
        changed_files: reusable_changed_files,
        shared_parse,
        coverage_relocated: false,
        delta_mode: health_delta,
    })?;
    if let Some(check) = check.as_mut() {
        check.shared_parse = None;
    }
    Ok(Box::new(super::AuditReports {
        check,
        duplication,
        health,
        brief_diff_evidence,
        own_config_unused_code: None,
    }))
}

fn populate_head_brief_facts(
    opts: &AuditOptions<'_>,
    check: &mut crate::check::CheckResult,
    changed_since: Option<&str>,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<super::BriefDiffEvidence> {
    check.impact_closure = compute_brief_impact_closure(opts.root, check, changed_files);
    check.brief_churn = fallow_engine::programmatic::routing::audit_churn(opts.root, &check.config);
    check.co_change_gaps = compute_brief_co_change_gaps(opts, check, changed_files);
    check.public_api_keys = Some(review_deltas::public_api_keys_from_check(
        Some(check),
        opts.root,
    ));
    check.partition_order = compute_brief_partition_order(opts.root, check, changed_files);
    check.critical_entries =
        super::critical_entries::side_from_check(check, opts.critical_entries, true);
    check.focus_facts = compute_brief_focus_facts(opts.root, check, changed_files);
    check.export_lines = compute_brief_export_lines(opts.root, check, changed_files);
    let diff_evidence = changed_since
        .map(|base_ref| compute_brief_diff_evidence(opts.root, base_ref, opts.walkthrough_file));
    let changed_exports =
        compute_brief_changed_exports(opts.root, check, changed_files).map(|exports| {
            diff_touched_exports(
                exports,
                diff_evidence
                    .as_ref()
                    .and_then(|evidence| evidence.diff_index.as_ref()),
            )
        });
    check.brief_mutation_survivors = opts.mutation_report.map(|report| {
        let diff_index = diff_evidence.as_ref().and_then(|e| e.diff_index.as_ref());
        report.brief_survivors(
            opts.root,
            opts.flags.contains(AuditFlags::QUIET),
            diff_index,
        )
    });
    check.search_gaps =
        compute_brief_search_gaps(opts.root, check, changed_files, changed_exports.as_deref());
    check.test_reach = compute_brief_test_reach(opts.root, check, changed_exports.as_deref());
    check.test_reach_base_exports = changed_since.and_then(|base_ref| {
        compute_brief_test_reach_base_exports(
            opts.root,
            base_ref,
            check.test_reach.as_ref()?,
            diff_evidence
                .as_ref()
                .and_then(|evidence| evidence.diff_index.as_ref())?,
        )
    });
    check.contract_deltas = changed_since.map(|base_ref| {
        let Some(sp) = check.shared_parse.as_ref() else {
            return fallow_output::ContractDeltas::default();
        };
        let Some(out) = sp.analysis_output.as_ref() else {
            return fallow_output::ContractDeltas::default();
        };
        let Some(graph) = out.graph.as_ref() else {
            return fallow_output::ContractDeltas::default();
        };
        fallow_engine::programmatic::contract_deltas::compute_contract_deltas(
            fallow_engine::programmatic::contract_deltas::ContractDeltaInput {
                root: opts.root,
                base_ref,
                graph,
                changed_files,
                unresolved_imports: &out.results.unresolved_imports,
                parsed_modules: Some(sp.modules.as_ref()),
                diff_index: diff_evidence
                    .as_ref()
                    .and_then(|evidence| evidence.diff_index.as_ref()),
                scope_to_diff: shared_diff().is_some(),
                max_file_size_bytes: check.config.max_file_size_bytes,
            },
        )
    });
    let declarations = signature_declaration_files(opts.root, check);
    check.internal_consumers =
        compute_brief_internal_consumers(opts.root, check, changed_files, &declarations);
    check.test_adjacency = compute_brief_test_adjacency(opts.root, check, changed_files);
    check.package_importers = compute_brief_package_importers(check, changed_files);
    diff_evidence
}

/// The declaration files of the head public signatures. A change of a
/// dependency can change a signature while its declaration file stays the
/// same. The decision of that signature still needs the importers of the
/// declaration file. Empty when the run collected no signatures.
fn signature_declaration_files(
    root: &Path,
    check: &crate::check::CheckResult,
) -> FxHashSet<PathBuf> {
    check
        .public_api_signatures
        .side()
        .into_iter()
        .flat_map(|side| side.entry_points.values())
        .flat_map(|entry| &entry.signatures)
        .filter_map(|(key, _)| key.split_once("::"))
        .map(|(path, _)| root.join(path))
        .collect()
}

struct PreparedCachedBase {
    renames: Vec<RenamedFile>,
    focus: FxHashSet<PathBuf>,
    snapshot: AuditKeySnapshot,
}

struct PreparedNeedBase {
    renames: Vec<RenamedFile>,
    focus: FxHashSet<PathBuf>,
    cache_key: Option<AuditBaseSnapshotCacheKey>,
    base_is_ancestor: bool,
    inspected: InMemoryBaseFiles,
}

enum PreparedBaseGit {
    ReuseHead,
    Cached(Box<PreparedCachedBase>),
    NeedBase(Box<PreparedNeedBase>),
}

/// Whether the run uses the type-aware companion, by the precedence of the
/// command: the flags, `FALLOW_TYPE_AWARE`, `audit.typeAware`, then
/// `typeAware.enabled`. Settings that the command cannot use count as
/// type-aware, so the normal path reports them.
fn is_type_aware_run(
    backend: &AuditArtifacts<'_>,
    section: &fallow_config::TypeAwareConfig,
) -> bool {
    let request = backend.type_aware.request();
    crate::check::type_aware_values(Some(backend.head), &request, section, backend.opts.root)
        .map_or(true, |values| values.enabled)
}

fn is_pre_head_eligible(backend: &AuditArtifacts<'_>, input: &AuditRunInput<'_>) -> bool {
    let opts = backend.opts;
    let Some(dead_code) = super::runs::sub_analysis(backend.head, PlannedAnalysis::DeadCode, true)
    else {
        return false;
    };
    let head_cfg = dead_code.config();
    backend.host_root == opts.root
        && opts
            .analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DEAD_CODE)
        && (opts
            .analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::HEALTH)
            || opts.flags.contains(AuditFlags::BRIEF))
        && backend.head.production_modes().all_match()
        && !is_type_aware_run(backend, &head_cfg.type_aware)
        && !head_cfg.production()
        && head_cfg.contract_consumers.is_empty()
        && head_cfg.ignore_exports_used_in_file == IgnoreExportsUsedInFileConfig::default()
        && !head_cfg.reads_security_facts()
        && !config_file_in_changed(
            backend.base_run().config_path.as_deref(),
            &input.changed_files,
        )
        && !code_config_inputs_in_changed(head_cfg, &input.changed_files)
        && opts.coverage.is_none()
        && opts.scope.is_none()
        && opts.walkthrough_file.is_none()
        && opts.changed_workspaces.is_none()
        && shared_diff().is_none()
        && is_in_memory_base_path_candidate(&input.changed_files, input.cache_dir)
}

struct BaseGitInputs {
    base_sha: String,
    renames: Vec<RenamedFile>,
    base_is_ancestor: bool,
    inspected: InMemoryBaseFiles,
}

fn inspect_base_git_inputs(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
) -> Option<BaseGitInputs> {
    // A branch can move between reading its files and keying the snapshot.
    let base_sha = git_rev_parse(input.root, &format!("{}^{{commit}}", input.base_ref))?;
    let (renames, base_is_ancestor, inspected) = std::thread::scope(|scope| {
        let renames_handle = scope.spawn(|| renamed_files(input.root, &base_sha));
        let ancestor_handle = scope.spawn(|| is_git_ancestor(input.root, &base_sha));
        let inspect = |options| {
            inspect_base_files_for_in_memory_with_options(
                input.root,
                input.cache_dir,
                &base_sha,
                &input.changed_files,
                options,
            )
        };
        let mut inspected = inspect(input.base_reuse.without_markdown());
        if matches!(inspected, InMemoryBaseFiles::ReuseHead)
            && input.base_reuse.compare_markdown_css
            && fallow_engine::programmatic::has_stylesheet(backend.head)
        {
            inspected = inspect(input.base_reuse);
        }
        let renames = renames_handle.join().unwrap_or_default();
        let base_is_ancestor = ancestor_handle.join().unwrap_or(false);
        (renames, base_is_ancestor, inspected)
    });
    Some(BaseGitInputs {
        base_sha,
        renames,
        base_is_ancestor,
        inspected,
    })
}

fn prepare_base_git_inputs(
    backend: &AuditArtifacts<'_>,
    changed_files: &FxHashSet<PathBuf>,
    git: BaseGitInputs,
) -> Result<PreparedBaseGit, ExitCode> {
    let BaseGitInputs {
        base_sha,
        renames,
        base_is_ancestor,
        inspected,
    } = git;
    if matches!(inspected, InMemoryBaseFiles::ReuseHead) {
        return Ok(PreparedBaseGit::ReuseHead);
    }
    let focus = base_focus_files(changed_files, &renames);
    let cache_key = backend.base_cache_key(&base_sha, &focus)?;
    if let Some(snapshot) = cache_key
        .as_ref()
        .and_then(|key| backend.load_cached_base(key))
    {
        backend.prepare();
        return Ok(PreparedBaseGit::Cached(Box::new(PreparedCachedBase {
            renames,
            focus,
            snapshot,
        })));
    }
    Ok(PreparedBaseGit::NeedBase(Box::new(PreparedNeedBase {
        renames,
        focus,
        cache_key,
        base_is_ancestor,
        inspected,
    })))
}

fn config_file_in_changed(config_path: Option<&Path>, changed_files: &FxHashSet<PathBuf>) -> bool {
    let Some(path) = config_path else {
        return false;
    };
    if changed_files.contains(path) {
        return true;
    }
    dunce::canonicalize(path).is_ok_and(|canonical| changed_files.contains(&canonical))
}

/// Whether the change touches a file that the code config imports, reads or
/// matches with a glob. Such an edit can change the resolved config.
fn code_config_inputs_in_changed(
    config: &fallow_config::ResolvedConfig,
    changed_files: &FxHashSet<PathBuf>,
) -> bool {
    fallow_engine::diff_risk::head_code_touched_by(
        config.code.as_ref(),
        &config.root,
        changed_files,
    )
}

fn head_config_allows_in_memory(
    backend: &AuditArtifacts<'_>,
    analyses: &super::AuditReports,
    changed_files: &FxHashSet<PathBuf>,
) -> bool {
    let Some(check) = analyses.check.as_ref() else {
        return false;
    };
    check.type_aware_meta.is_none()
        && !check.config.type_aware.enabled
        && !check.config.production()
        && check.config.contract_consumers.is_empty()
        && check.config.ignore_exports_used_in_file == IgnoreExportsUsedInFileConfig::default()
        && !check.config.reads_security_facts()
        && !config_file_in_changed(backend.base_run().config_path.as_deref(), changed_files)
        && !code_config_inputs_in_changed(&check.config, changed_files)
}

/// Attempt to run HEAD and compute the base snapshot in memory without
/// creating a base worktree. Returns `Ok(None)` before starting HEAD when
/// pre-HEAD eligibility or git base inspection declines in-memory replay, so
/// the caller can run HEAD and the base worktree in parallel.
pub(super) fn run_head_with_in_memory_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, ExitCode> {
    if !is_pre_head_eligible(backend, input) {
        return Ok(None);
    }
    let Some(git) = inspect_base_git_inputs(backend, input) else {
        return Ok(None);
    };
    match prepare_base_git_inputs(backend, &input.changed_files, git)? {
        PreparedBaseGit::ReuseHead => run_head_reusing_base(backend, input),
        PreparedBaseGit::Cached(cached) => run_head_with_cached_base(backend, input, *cached),
        PreparedBaseGit::NeedBase(need) => run_head_capturing_base_delta(backend, input, *need),
    }
}

fn run_head_reusing_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, ExitCode> {
    let analyses = run_audit_head_analyses_with_delta(
        backend.opts,
        HeadPass::new(backend.opts, backend.head, &input.changed_files),
        backend.type_aware,
        Some(backend.base_ref),
        None,
    )?;
    Ok(Some(InMemoryBaseOutcome::ReusedHead { analyses }))
}

fn run_head_with_cached_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
    cached: PreparedCachedBase,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, ExitCode> {
    let analyses = run_audit_head_analyses_with_delta(
        backend.opts,
        HeadPass::new(backend.opts, backend.head, &input.changed_files),
        backend.type_aware,
        Some(backend.base_ref),
        None,
    )?;
    Ok(Some(InMemoryBaseOutcome::Cached {
        analyses,
        renames: cached.renames,
        focus: cached.focus,
        snapshot: cached.snapshot,
    }))
}

fn run_head_capturing_base_delta(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
    need: PreparedNeedBase,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, ExitCode> {
    if !need.base_is_ancestor
        || !need.renames.is_empty()
        || !matches!(need.inspected, InMemoryBaseFiles::Eligible { .. })
    {
        return Ok(None);
    }
    let dead_code_delta_slot = AuditDeadCodeDeltaSlot::default();
    let dupe_delta_slot = AuditDupeDeltaSlot::default();
    let css_delta_slot = AuditCssDeltaSlot::default();
    let (head_res, ()) = crate::run_facts::join(
        || {
            run_audit_head_analyses_with_delta(
                backend.opts,
                HeadPass::new(backend.opts, backend.head, &input.changed_files),
                backend.type_aware,
                Some(backend.base_ref),
                Some(HeadDeltaSlots {
                    dead_code: &dead_code_delta_slot,
                    duplication: &dupe_delta_slot,
                    css: &css_delta_slot,
                }),
            )
        },
        || backend.prepare(),
    );
    let analyses = head_res?;
    finish_in_memory_base(
        backend,
        input,
        analyses,
        need,
        CapturedBaseDeltas {
            dead_code: dead_code_delta_slot.into_inner().ok().flatten(),
            duplication: dupe_delta_slot.into_inner().ok().flatten(),
            css: css_delta_slot.into_inner().ok().flatten(),
        },
    )
}

struct CapturedBaseDeltas {
    dead_code: Option<Box<AuditDeadCodeDeltaState>>,
    duplication: Option<AuditDupeDeltaState>,
    css: Option<Box<AuditCssDeltaState>>,
}

fn finish_in_memory_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
    analyses: HeadAnalyses,
    need: PreparedNeedBase,
    deltas: CapturedBaseDeltas,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, ExitCode> {
    let PreparedNeedBase {
        renames,
        focus,
        cache_key,
        base_is_ancestor,
        inspected,
    } = need;
    let uncached = cache_key.is_none();
    let need_base_styling = !uncached
        || analyses
            .health
            .as_ref()
            .is_some_and(|health| !health.report.styling_findings.is_empty());
    let snapshot = try_compute_in_memory_base(
        backend,
        input,
        &analyses,
        &renames,
        &focus,
        base_is_ancestor,
        uncached,
        need_base_styling,
        inspected,
        deltas,
    )?;
    Ok(Some(match snapshot {
        Some(snapshot) => InMemoryBaseOutcome::Computed {
            analyses,
            renames,
            focus,
            cache_key,
            snapshot,
        },
        None => InMemoryBaseOutcome::Fallback {
            analyses,
            renames,
            focus,
            cache_key,
        },
    }))
}

#[expect(
    clippy::too_many_arguments,
    reason = "in-memory base eligibility and replay takes the prepared git and captured delta parts directly"
)]
fn try_compute_in_memory_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
    analyses: &super::AuditReports,
    renames: &[RenamedFile],
    focus: &FxHashSet<PathBuf>,
    base_is_ancestor: bool,
    uncached: bool,
    need_base_styling: bool,
    inspected: InMemoryBaseFiles,
    deltas: CapturedBaseDeltas,
) -> Result<Option<AuditKeySnapshot>, ExitCode> {
    let InMemoryBaseFiles::Eligible {
        sources,
        markdown_sources,
        added_docs,
    } = inspected
    else {
        return Ok(None);
    };
    let duplication_ready = !backend
        .opts
        .analyses
        .flags
        .contains(AuditAnalysisSelectionFlags::DUPLICATION)
        || deltas.duplication.is_some();
    if !renames.is_empty()
        || !base_is_ancestor
        || !duplication_ready
        || !head_config_allows_in_memory(backend, analyses, &input.changed_files)
    {
        return Ok(None);
    }
    let (Some(dead_code_delta), Some(head_check)) = (deltas.dead_code, analyses.check.as_ref())
    else {
        return Ok(None);
    };
    // `--brief` compares base `boundary_edges` and `cycles` in
    // `compute_review_deltas`, so keep full base rules when brief is active.
    // A dead-code baseline hides findings from `head_check.results`, so an
    // empty collection there does not show that a base rule has no work.
    let head_results_for_pruning = (uncached
        && !backend.opts.flags.contains(AuditFlags::BRIEF)
        && head_check.hidden_findings.is_none()
        && backend.opts.dead_code_baseline.is_none())
    .then_some(&head_check.results);
    compute_in_memory_base_snapshot(
        backend,
        &head_check.config,
        head_results_for_pruning,
        *dead_code_delta,
        deltas.duplication,
        deltas.css,
        uncached,
        need_base_styling,
        &input.changed_files,
        &sources,
        &markdown_sources,
        &added_docs,
        focus,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "in-memory base orchestration threads captured delta states and source maps directly"
)]
fn compute_in_memory_base_snapshot(
    backend: &AuditArtifacts<'_>,
    head_config: &fallow_config::ResolvedConfig,
    head_results_for_pruning: Option<&fallow_types::results::AnalysisResults>,
    dead_code_delta: AuditDeadCodeDeltaState,
    dupe_delta: Option<AuditDupeDeltaState>,
    css_delta: Option<Box<AuditCssDeltaState>>,
    uncached: bool,
    need_base_styling: bool,
    changed_files: &FxHashSet<PathBuf>,
    base_sources: &FxHashMap<PathBuf, String>,
    base_markdown_sources: &FxHashMap<PathBuf, String>,
    added_docs: &[PathBuf],
    focus: &FxHashSet<PathBuf>,
) -> Result<Option<AuditKeySnapshot>, ExitCode> {
    let opts = backend.opts;
    let ws_roots = crate::check::resolve_workspace_scope(
        opts.root,
        opts.workspace,
        None,
        &head_config.workspace_patterns,
        &head_config.ignore_workspaces,
        opts.output,
    )?;
    let ws_roots = fallow_engine::workspace_scope::WorkspaceScope::with_root(ws_roots, None);
    let duplication_files = dupe_delta
        .is_some()
        .then(|| dead_code_delta.files().to_vec());
    let (base_dead_code, base_duplication) = crate::run_facts::join(
        || {
            dead_code_delta.run_base_delta(
                base_sources,
                added_docs,
                opts.analyses
                    .flags
                    .contains(AuditAnalysisSelectionFlags::HEALTH),
                head_results_for_pruning,
            )
        },
        || {
            run_base_duplication_delta(
                dupe_delta,
                duplication_files.as_deref(),
                base_sources,
                focus,
                ws_roots.as_ref(),
                head_config,
            )
        },
    );
    let Some(base_dead_code) = base_dead_code else {
        return Ok(None);
    };
    let mut base_opts = backend.base_run().options(
        opts,
        opts.root,
        &backend.base_run().config_path,
        opts.cache_dir,
    );
    // When base snapshot caching is off and HEAD produced no styling findings,
    // no consumer reads base styling keys.
    if !need_base_styling {
        base_opts.flags = base_opts.flags.without(AuditFlags::CSS);
    }
    let PreparedBaseDeadCode {
        results: base_results,
        config: base_config,
        other_workspace_moves,
        public_api: base_public_api,
        public_api_consumers: base_public_api_consumers,
        critical_entries: base_critical_entries,
        shared_parse,
    } = prepare_base_dead_code(opts, base_dead_code, ws_roots.as_ref());

    // When caching and base styling are both off, HEAD only reads base
    // complexity, branching, and split facts for files in `focus`.
    let base_health_changed_files = (uncached && !need_base_styling).then_some(focus);
    let base_health = run_audit_health_with_delta(AuditHealthPass {
        opts: &base_opts,
        run: backend.head,
        changed_since: None,
        changed_files: base_health_changed_files,
        shared_parse,
        coverage_relocated: true,
        delta_mode: Some(HealthDeltaMode::Replay {
            css_delta,
            changed_files,
            base_sources,
            base_markdown_sources,
        }),
    })?;
    let view = AuditAnalysesView {
        dead_code: Some(DeadCodeView {
            results: &base_results,
            config: &base_config,
            root: &base_config.root,
            type_aware: None,
            syntactic_keys: None,
            hidden: None,
            other_workspace_moves: other_workspace_moves.as_ref(),
            public_api: base_public_api.as_ref(),
            public_api_consumers: base_public_api_consumers.as_ref(),
            public_api_signatures: None,
            public_api_signatures_fell_back: false,
            own_config_unused_code: None,
            critical_entries: base_critical_entries.as_ref(),
        }),
        duplication: base_duplication.as_ref().map(|analysis| DuplicationView {
            range_marker_problems: &analysis.report.range_marker_problems,
            clone_groups: analysis.report.clone_groups.iter().collect(),
            ignored_groups: &analysis.ignored_clone_groups,
            root: &base_config.root,
            duplication_percentage: analysis.report.stats.duplication_percentage,
            threshold: base_config.duplication.threshold,
            config: &base_config,
        }),
        health: base_health.as_ref().map(HealthResult::audit_view),
    };
    Ok(Some(AuditKeySnapshot::from_base_view(&view, Some(focus))))
}

struct PreparedBaseDeadCode {
    results: fallow_types::results::AnalysisResults,
    config: fallow_config::ResolvedConfig,
    other_workspace_moves: Option<FxHashSet<String>>,
    public_api: Option<FxHashSet<String>>,
    public_api_consumers: Option<rustc_hash::FxHashMap<String, Vec<String>>>,
    critical_entries: Option<fallow_engine::critical_entries::CriticalEntrySide>,
    shared_parse: Option<fallow_engine::health::HealthSharedParseData>,
}

fn prepare_base_dead_code(
    opts: &AuditOptions<'_>,
    base_dead_code: fallow_engine::audit_delta::BaseDeadCodeDeltaOutput,
    ws_roots: Option<&fallow_engine::workspace_scope::WorkspaceScope>,
) -> PreparedBaseDeadCode {
    let mut results = base_dead_code.results;
    let config = base_dead_code.config;
    if ws_roots.is_some() {
        let scope = fallow_engine::dead_code::DeadCodeScope {
            workspace_roots: ws_roots,
            changes: None,
            diff: None,
            files: None,
        };
        fallow_engine::dead_code::apply_scope_with_moves(&mut results, &scope, &config, true);
    }

    let health_results = opts
        .analyses
        .flags
        .contains(AuditAnalysisSelectionFlags::HEALTH)
        .then(|| results.clone());
    let filters = FindingFilters {
        architecture_selection: opts.analyses.architecture,
        ..FindingFilters::default()
    };
    filters.apply(&mut results);
    crate::check::rules::apply_rules(&mut results, &config);
    filters.architecture_selection.apply(&mut results);
    let other_workspace_moves = ws_roots.map(|scope| {
        fallow_engine::audit::audit_run::take_outside_moves(&mut results, &config.root, scope)
    });
    let public_api = opts.flags.contains(AuditFlags::BRIEF).then(|| {
        review_deltas::public_export_keys_for(
            &base_dead_code.graph,
            &config,
            &base_dead_code.workspaces,
            &config.root,
        )
    });
    let public_api_consumers = opts.flags.contains(AuditFlags::BRIEF).then(|| {
        review_deltas::public_export_consumers_for(
            &base_dead_code.graph,
            &config,
            &base_dead_code.workspaces,
            &config.root,
        )
    });
    let critical_entries =
        (opts.flags.contains(AuditFlags::BRIEF) && !opts.critical_entries.is_empty()).then(|| {
            fallow_engine::critical_entries::critical_entry_side(
                &base_dead_code.graph,
                &config.root,
                opts.critical_entries,
                false,
            )
        });
    let shared_parse = opts
        .analyses
        .flags
        .contains(AuditAnalysisSelectionFlags::HEALTH)
        .then(|| {
            fallow_engine::health::shared_parse_data_from_artifacts(
                fallow_engine::health::SharedDeadCodeResults {
                    health: health_results.as_ref().unwrap_or(&results),
                    report: &results,
                },
                Some(base_dead_code.graph),
                Some(base_dead_code.modules),
                Some(base_dead_code.files),
                base_dead_code.workspaces,
                base_dead_code.script_used_packages,
            )
        })
        .flatten();
    PreparedBaseDeadCode {
        results,
        config,
        other_workspace_moves,
        public_api,
        public_api_consumers,
        critical_entries,
        shared_parse,
    }
}

fn run_base_duplication_delta(
    dupe_delta: Option<AuditDupeDeltaState>,
    files: Option<&[fallow_types::discover::DiscoveredFile]>,
    base_sources: &FxHashMap<PathBuf, String>,
    focus: &FxHashSet<PathBuf>,
    ws_roots: Option<&fallow_engine::workspace_scope::WorkspaceScope>,
    base_config: &fallow_config::ResolvedConfig,
) -> Option<fallow_engine::duplication::DuplicationAnalysis> {
    let delta = dupe_delta?;
    let files = files?;
    let duplication_config =
        fallow_engine::duplication::with_stale_marker_check(&base_config.duplication, base_config);
    let mut analysis = delta.run_base_delta(
        &base_config.root,
        files,
        &duplication_config,
        Some(focus),
        base_sources,
    );
    if ws_roots.is_some() {
        fallow_engine::duplication::apply_scope(
            &mut analysis.report,
            &fallow_engine::duplication::DuplicationScope {
                changes: None,
                diff: None,
                workspace_roots: ws_roots,
            },
            &base_config.root,
        );
    }
    Some(analysis)
}

#[cfg(test)]
#[path = "audit_in_memory_base_tests.rs"]
mod tests;
