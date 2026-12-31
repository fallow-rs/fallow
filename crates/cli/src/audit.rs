use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use fallow_config::{AuditGate, AuditWorsened, OutputFormat, WorkspaceDiagnostic};
use fallow_engine::resolved_run::ResolvedRun;
use rustc_hash::{FxHashMap, FxHashSet};

pub use fallow_output::audit_output::{AuditAttribution, AuditSummary, AuditVerdict};

#[cfg(test)]
use crate::base_worktree::git_rev_parse;
use crate::base_worktree::{BaseWorktree, sweep_reusable_caches_for_audit};
use crate::check::CheckResult;
use crate::duplication::DuplicationResult;
use crate::error::emit_input_error;
use crate::exit_codes::exit_invalid_input;
use crate::health::HealthResult;

pub use fallow_engine::audit::audit_run::{
    AuditKeySnapshot, DupeDemotionDiffSource, branching_keys,
};

/// Full audit result containing verdict, summary, and sub-results.
pub struct AuditResult {
    pub verdict: AuditVerdict,
    /// The switch of `--fail-on-findings` when it turned a `warn` verdict into `fail`.
    pub failed_on_warnings: Option<&'static str>,
    /// The `guardrail-weakening` gate. `None` when no flag or config key
    /// armed it.
    pub weakening_gate: Option<WeakeningGateResult>,
    pub summary: AuditSummary,
    pub attribution: AuditAttribution,
    /// Which diff decided the new-only duplication demotion check; `None`
    /// when the check never ran.
    pub dupe_demotion_diff_source: Option<DupeDemotionDiffSource>,
    /// Key snapshot of the base ref for new-vs-inherited attribution. `None`
    /// when the base pass was skipped (`--gate all`) or unavailable. Exposed at
    /// crate scope so test fixtures in sibling modules can construct an
    /// `AuditResult` with `base_snapshot: None`.
    pub base_snapshot: Option<AuditKeySnapshot>,
    /// One-pass introduced-finding classification used by verdict and JSON.
    pub comparison: Option<keys::AuditComparison>,
    pub base_snapshot_skipped: bool,
    pub changed_files_count: usize,
    /// Absolute paths of the files this run re-analyzed. Threaded into the
    /// Fallow Impact per-finding attribution so the frontier diff knows which
    /// files were authoritative this run.
    pub changed_files: Vec<PathBuf>,
    pub base_ref: String,
    /// Human-readable provenance of `base_ref` for the scope line, e.g.
    /// `merge-base with origin/main`. `None` for an explicit `--base` (the ref
    /// the user typed is already self-describing). Not serialized; the JSON
    /// envelope carries the resolved `base_ref` directly.
    pub base_description: Option<String>,
    /// Abbreviated merge base of `base_ref` and `HEAD`, where the compared range
    /// starts. Not serialized; only the scope line prints it.
    pub base_sha: Option<String>,
    /// See [`fallow_engine::repo_refs::ResolvedAuditBase::is_head_of_shallow_clone`].
    pub shallow_clone_without_base: bool,
    pub head_sha: Option<String>,
    pub output: OutputFormat,
    pub performance: bool,
    pub check: Option<CheckResult>,
    pub duplication: Option<DuplicationResult>,
    pub health: Option<HealthResult>,
    pub elapsed: Duration,
    /// Review-brief data, populated only on the brief path. The deltas are
    /// computed from the head sets vs the base snapshot; weakening + routing are
    /// computed from git over the changed files. `None` off the brief path.
    pub review_deltas: Option<crate::audit_brief::ReviewDeltas>,
    pub weakening_signals: Vec<weakening::WeakeningSignal>,
    /// Diff-risk findings of the audit rules (`weakened-test`,
    /// `added-suppression`, `test-only-branch`, `diverged-clone-sibling`,
    /// `added-dependency`, `dropped-mapped-column`). Computed on every audit,
    /// not only the brief path.
    pub diff_risk: fallow_output::DiffRiskReport,
    /// New workspace packages and new internal workspace dependencies of the
    /// change. Advisory, computed on every audit from the changed manifests.
    pub workspace_changes: fallow_output::WorkspaceChangesReport,
    pub routing: Option<fallow_output::RoutingFacts>,
    /// Owner-group reach of the change, computed from the CODEOWNERS file.
    /// Populated only on the brief path when a CODEOWNERS file exists.
    pub ownership: Option<fallow_output::OwnershipFacts>,
    /// Decision surface (the apex): the ranked, capped, signal_id-anchored set
    /// of consequential structural decisions, each framed as a judgment question.
    /// Populated only on the brief path; `None` otherwise.
    pub decision_surface: Option<fallow_output::DecisionSurface>,
    /// Deterministic graph-snapshot hash: a stable hash of the relevant HEAD
    /// graph + diff state (the six key sets plus the resolved base ref + head
    /// sha). Pinned into the walkthrough guide digest so a stale agent JSON
    /// (whose echoed hash != this) is REFUSED on reentry. The verifier is the
    /// graph: a mutated tree changes a key set, changes this hash, refuses the
    /// stale payload. Populated only on the brief path; `None` otherwise.
    pub graph_snapshot_hash: Option<String>,
    /// Per-hunk change anchors derived from the diff: one stable, content-
    /// addressed id per changed region. Emitted in the walkthrough guide so an
    /// agent can anchor a trade-off about a changed region with no graph finding
    /// (and have it post-validated). Also folded into `graph_snapshot_hash` so a
    /// moved region refuses a stale payload. Populated only on the brief path.
    pub change_anchors: Vec<crate::audit_walkthrough::ChangeAnchor>,
    /// Parsed metrics from the exact diff used by the brief path. Retained so
    /// rendering does not re-run git or consult process-global state.
    pub diff_index: Option<fallow_output::DiffIndex>,
    /// The eager closure changes of each `--critical-entry` selector.
    /// Populated only on the brief path with at least one selector.
    pub critical_entries: Option<fallow_output::CriticalEntriesReport>,
    /// Each analysis that the audit leaves out, with the reason.
    pub skipped: Vec<fallow_output::SkippedAnalysis>,
}

impl AuditResult {
    /// The metadata of the type-aware pass, when this run executed one.
    pub fn type_aware_meta(&self) -> Option<&fallow_types::envelope::TypeAwareMeta> {
        self.check.as_ref()?.type_aware_meta.as_ref()
    }
}

fallow_types::flag_set! {
    /// Flags for [`AuditOptions`].
    pub(crate) struct AuditFlags {
        NO_CACHE,
        QUIET,
        ALLOW_REMOTE_EXTENDS,
        CODE_CONFIG_ALLOW,
        CODE_CONFIG_DENY,
        PRODUCTION,
        EXPLAIN,
        EXPLAIN_SKIPPED,
        PERFORMANCE,
        /// Whether `--fail-on-stale-baseline` was passed.
        ///
        /// The gate itself cannot fire here: audit analyzes the files that changed
        /// against its base ref, so every sub-pass is change-scoped and a
        /// whole-project baseline would look stale for reasons that are not rot.
        /// Audit reads the flag only to say so once, in
        /// `notes::note_stale_baseline_gate_inert`, instead of accepting it silently.
        FAIL_ON_STALE_BASELINE,
        /// The file-length check (`health.maxFileLines`) is on in the config.
        FILE_LINES_CHECK,
        /// Gate complexity findings in test files (`audit.gateTestFiles`).
        GATE_TEST_FILES,
        /// Report unused exports in entry files (forwarded to the dead-code sub-pass).
        INCLUDE_ENTRY_EXPORTS,
        /// Keep the export and member findings of unused files (`--show-cascade`).
        SHOW_CASCADE,
        /// `--fail-on-parse-error`, forwarded to the dead-code and health
        /// sub-passes. The audit applies the `parse-error` gate once over both.
        FAIL_ON_PARSE_ERROR,
        /// Run styling analytics (CSS + CSS-in-JS) in the health sub-pass so styling
        /// signals surface in the audit output. Default on; `--no-css` disables.
        /// Descriptive + verdict-neutral (never affects the audit verdict / exit code).
        CSS,
        /// Run the project-wide CSS pass and narrow cross-file findings back to
        /// changed anchors. Default on for audit; `--no-css-deep` disables.
        CSS_DEEP,
        /// Render the deterministic, always-exit-0 review brief (`fallow audit
        /// --brief` / `fallow audit --brief`) instead of the gating audit report. The
        /// audit analysis still runs and the verdict is still computed and carried
        /// informationally; it just never drives the exit code on this path.
        BRIEF,
        /// Emit the agent-contract walkthrough GUIDE (digest + schema + graph-
        /// snapshot pin) instead of the brief body. Implies `brief`. Always exit 0.
        WALKTHROUGH_GUIDE,
        /// Render the existing walkthrough guide as a staged human or markdown tour.
        /// Implies `brief`. Always exit 0.
        WALKTHROUGH,
        /// Expand the Cleared panel in the human or markdown walkthrough tour.
        SHOW_CLEARED,
        /// Expand the de-prioritized units in the human focus map ("show me what
        /// you de-prioritized"). The `deprioritized` list is ALWAYS in the JSON
        /// regardless; this only re-expands the human render (collapse-by-default).
        /// Only consulted on the brief path.
        SHOW_DEPRIORITIZED,
        /// The gate of a coding agent runs the audit (`--gate-marker agent`).
        /// The report then holds the guardrail signals that no gate enforces.
        AGENT_GATE,
    }
}

pub struct AuditOptions<'a> {
    pub root: &'a std::path::Path,
    pub config_path: &'a Option<std::path::PathBuf>,
    pub cache_dir: &'a std::path::Path,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: AuditFlags,
    pub threads: usize,
    pub changed_since: Option<&'a str>,
    pub production_dead_code: Option<bool>,
    pub production_health: Option<bool>,
    pub production_duplication: Option<bool>,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    pub group_by: Option<crate::GroupBy>,
    /// Baseline file for dead-code analysis (as produced by `fallow dead-code --save-baseline`).
    pub dead_code_baseline: Option<&'a std::path::Path>,
    /// Baseline file for health analysis (as produced by `fallow health --save-baseline`).
    pub health_baseline: Option<&'a std::path::Path>,
    /// Baseline file for duplication analysis (as produced by `fallow duplication --save-baseline`).
    pub duplication_baseline: Option<&'a std::path::Path>,
    /// How the health baseline is matched against current findings.
    pub health_baseline_mode: fallow_engine::baseline::HealthBaselineMode,
    /// Maximum CRAP score threshold (overrides `health.maxCrap` from config).
    /// Functions meeting or exceeding this score cause audit to fail.
    pub max_crap: Option<f64>,
    /// Istanbul or raw V8 coverage input for accurate CRAP scoring in the health sub-pass.
    pub coverage: Option<&'a std::path::Path>,
    /// Prefix to strip from Istanbul source paths before rebasing to `root`.
    pub coverage_root: Option<&'a std::path::Path>,
    pub gate: AuditGate,
    /// How a worsened complexity finding affects the verdict
    /// (`--worsened` / `audit.worsened`).
    pub worsened: AuditWorsened,
    /// Fail the verdict on a counted `warn` finding
    /// (`--fail-on-findings` / `audit.failOnFindings`).
    pub fail_on_findings: FailOnFindings,
    /// The weakening kinds that fail the run
    /// (`--fail-on-weakening` / `audit.failOnWeakening`). Off on the brief.
    pub fail_on_weakening: WeakeningGate,
    /// The sub-analyses to run on head and base, from `--only-analyses`, `--skip-analyses` and
    /// the `audit.*` config. The brief path always runs all of them.
    pub analyses: AuditAnalysisSelection,
    /// Runtime coverage input (V8 directory, V8 JSON, or
    /// Istanbul coverage map). Forwarded into the embedded health pass so
    /// audit surfaces the `hot-path-touched` verdict alongside dead-code
    /// and complexity findings without requiring a second `fallow health`
    /// invocation in CI.
    pub runtime_coverage: Option<&'a std::path::Path>,
    /// Threshold for hot-path classification, forwarded to the sidecar.
    pub min_invocations_hot: u64,
    /// Parsed `--mutation-report` file for the brief. `None`: not measured.
    pub mutation_report: Option<&'a crate::audit_focus::mutation::AuditMutationReport>,
    /// Decision-surface cap (the working-memory limit). Default 4; clamped to
    /// [3, 5] (4 plus or minus 1) by the extractor. Only consulted on the brief
    /// path.
    pub max_decisions: usize,
    /// Changed files to record as viewed in the local walkthrough state ledger
    /// before rendering the tour. Empty off the walkthrough path.
    pub mark_viewed: &'a [std::path::PathBuf],
    /// Path to an agent's judgment JSON to POST-VALIDATE against the live
    /// graph. Implies `brief`. Always exit 0. `None` off the walkthrough path.
    pub walkthrough_file: Option<&'a std::path::Path>,
    /// Positional `[PATH]` scope: root-joined absolute file or directory inside
    /// the root. Narrows the changed-file universe before base focus, head
    /// analyses, attribution, and verdict, so the whole audit reads as the
    /// scoped slice. `None` means whole-project scope.
    pub scope: Option<std::path::PathBuf>,
    /// Normalized `--critical-entry` selectors. The review brief compares the
    /// eager closure of each selected module on base and head.
    pub critical_entries: &'a [String],
}

impl AuditOptions<'_> {
    pub(crate) const fn code_config_trust(&self) -> Option<fallow_config::CodeConfigTrust> {
        if self.flags.contains(AuditFlags::CODE_CONFIG_ALLOW) {
            Some(fallow_config::CodeConfigTrust::Allow)
        } else if self.flags.contains(AuditFlags::CODE_CONFIG_DENY) {
            Some(fallow_config::CodeConfigTrust::Deny)
        } else {
            None
        }
    }
}

#[path = "audit_fail_on_findings.rs"]
mod fail_on_findings;
pub use fail_on_findings::FailOnFindings;
#[path = "audit_empty_result.rs"]
mod empty_result;
use empty_result::empty_audit_result;

#[path = "audit_selection.rs"]
mod selection;
pub use selection::{AuditAnalysisSelection, AuditAnalysisSelectionFlags};

#[derive(Clone, Copy, Default)]
pub struct AuditTypeAwareOptions<'a> {
    /// CLI override: `Some(true)` for `--type-aware`, `Some(false)` for
    /// `--no-type-aware`, `None` when neither flag was passed.
    pub enabled: Option<bool>,
    /// `audit.typeAware` from config, applied below the CLI flags and the
    /// `FALLOW_TYPE_AWARE` environment variable but above `typeAware.enabled`.
    pub config_default: Option<bool>,
    pub projects: &'a [std::path::PathBuf],
    pub require: Option<fallow_config::TypeAwareRequire>,
}

impl AuditTypeAwareOptions<'_> {
    /// Whether `--type-aware` is on the command line. Such a run does not
    /// read or write the base-snapshot cache.
    const fn cli_enabled(&self) -> bool {
        matches!(self.enabled, Some(true))
    }
}

#[path = "audit_staged.rs"]
pub mod staged;
#[path = "audit_worktree_cache.rs"]
pub mod worktree_cache;

#[path = "audit_base_ref.rs"]
pub mod base_ref;
#[path = "audit_cache.rs"]
mod cache;
#[path = "audit_cleared_complexity.rs"]
pub mod cleared_complexity;
#[path = "audit_critical_entries.rs"]
pub mod critical_entries;
#[path = "audit_decision_surface_run.rs"]
mod decision_surface_run;
#[path = "audit_notes.rs"]
mod notes;
pub use decision_surface_run::run_decision_surface;
#[path = "audit_snapshot_hash.rs"]
mod snapshot_hash;
#[cfg(test)]
#[path = "audit_test_fixture.rs"]
pub mod test_fixture;

use base_ref::{audit_changed_files, resolve_base_ref};
pub use cache::sweep_base_snapshot_cache;
#[cfg(test)]
use cache::{
    AUDIT_BASE_SNAPSHOT_CACHE_VERSION, CachedAuditKeySnapshot, MAX_AUDIT_BASE_SNAPSHOT_FILES,
    audit_base_snapshot_cache_dir, audit_base_snapshot_cache_file, cached_from_snapshot,
    ensure_audit_base_snapshot_cache_dir, snapshot_from_cached,
};
use cache::{
    AuditBaseSnapshotCacheKey, audit_base_snapshot_cache_key, audit_ignore_workspaces,
    audit_workspace_patterns, load_cached_base_snapshot, save_cached_base_snapshot, sorted_keys,
};
use fallow_engine::repo_refs::short_head_sha;
use snapshot_hash::compute_graph_snapshot_hash;

#[cfg(test)]
use std::time::SystemTime;

#[cfg(test)]
use crate::base_worktree::{
    ReusableWorktreeLock, WorktreeCleanupGuard, audit_worktree_pid, is_fallow_audit_worktree_path,
    is_reusable_audit_worktree_path, list_audit_worktrees, materialize_base_dependency_context,
    parse_worktree_list, paths_equal, process_is_alive, record_last_used, remove_audit_worktree,
    reusable_audit_worktree_path, reusable_worktree_last_used_path, reusable_worktree_lock_path,
    reusable_worktree_sha_path, sweep_orphan_audit_worktrees_in,
};

pub use fallow_engine::audit::audit_keys as keys;

#[path = "audit_backend.rs"]
mod backend;
#[path = "audit_git_env_hint.rs"]
mod git_env_hint;
#[path = "audit_review_deltas.rs"]
pub mod review_deltas;

#[path = "audit_weakening.rs"]
pub mod weakening;

#[path = "audit_ownership.rs"]
mod ownership;
#[path = "audit_security_scan.rs"]
mod security_scan;
use ownership::compute_ownership;
#[path = "audit_weakening_gate.rs"]
pub mod weakening_gate;
use security_scan::compute_security_step_signals;
pub use weakening_gate::{WeakeningGate, WeakeningGateResult};

#[path = "audit_base_run.rs"]
mod base_run;
use base_run::BaseRunInputs;
#[path = "audit_dead_code.rs"]
mod dead_code;
use dead_code::{CheckPass, run_audit_check_and_duplication, validate_audit_type_aware_options};
#[path = "audit_in_memory_base.rs"]
mod in_memory_base;
use in_memory_base::{HeadPass, run_audit_head_analyses};
#[path = "audit_runs.rs"]
pub mod runs;

#[path = "audit_manifest_deltas.rs"]
pub mod manifest_deltas;
#[path = "audit_routing.rs"]
pub mod routing;

use crate::report::ci::diff_filter::shared_diff;
use fallow_engine::audit::audit_run::{
    AuditAnalyses, AuditAnalysesView, AuditManifestDeltas, AuditRun, AuditRunInput, BaseCheckout,
    DeadCodeView, SharedDiff,
};

// Move one pointer through each audit branch and Rayon join. Moving the
// reports by value generates long sequences of stack loads and stores.
type HeadAnalyses = Box<AuditReports>;

struct AuditReports {
    check: Option<CheckResult>,
    duplication: Option<DuplicationResult>,
    health: Option<HealthResult>,
    /// The HEAD diff evidence of the brief pass, which the brief data reuses.
    brief_diff_evidence: Option<BriefDiffEvidence>,
    /// Unused-code keys of a base side under the config of the base commit.
    own_config_unused_code: Option<fallow_engine::audit::audit_run::OwnConfigKeys>,
}

impl AuditAnalyses for HeadAnalyses {
    fn view(&self) -> AuditAnalysesView<'_> {
        let mut view = analyses_view(
            self.check.as_ref(),
            self.duplication.as_ref(),
            self.health.as_ref(),
        );
        if let Some(dead_code) = view.dead_code.as_mut() {
            dead_code.own_config_unused_code = self.own_config_unused_code.as_ref();
        }
        view
    }

    fn dead_code_results_mut(&mut self) -> Option<&mut fallow_types::results::AnalysisResults> {
        self.check.as_mut().map(|check| &mut check.results)
    }

    fn range_marker_problems_mut(
        &mut self,
    ) -> &mut [fallow_types::duplication::RangeMarkerFinding] {
        self.duplication.as_mut().map_or(&mut [], |d| {
            &mut std::sync::Arc::make_mut(&mut d.report).range_marker_problems
        })
    }

    fn health_report_mut(&mut self) -> Option<&mut fallow_output::HealthReport> {
        self.health.as_mut().map(|health| &mut health.report)
    }

    fn record_type_aware_warning(&mut self, warning: &str) {
        if let Some(check) = self.check.as_mut() {
            check.type_aware_warnings.push(warning.to_owned());
            if let Some(meta) = check.type_aware_meta.as_mut() {
                meta.warnings.push(warning.to_owned());
                meta.warning_count = meta.warnings.len();
            }
        }
    }

    fn record_dead_code_diagnostic(&mut self, diagnostic: WorkspaceDiagnostic) {
        if let Some(check) = self.check.as_mut() {
            check.workspace_diagnostics.push(diagnostic);
        }
    }
}

/// The audit view of the CLI analysis results.
fn analyses_view<'a>(
    check: Option<&'a CheckResult>,
    duplication: Option<&'a DuplicationResult>,
    health: Option<&'a HealthResult>,
) -> AuditAnalysesView<'a> {
    AuditAnalysesView {
        dead_code: check.map(|check| DeadCodeView {
            results: &check.results,
            config: &check.config,
            root: &check.config.root,
            type_aware: check.type_aware_meta.as_ref(),
            syntactic_keys: check.syntactic_dead_code_keys.as_ref(),
            hidden: check.hidden_findings.as_ref(),
            other_workspace_moves: check.other_workspace_moves.as_ref(),
            public_api: check.public_api_keys.as_ref(),
            public_api_consumers: check.public_api_consumers.as_ref(),
            public_api_signatures: check.public_api_signatures.side(),
            public_api_signatures_fell_back: check.public_api_signatures.fell_back(),
            own_config_unused_code: None,
            critical_entries: check.critical_entries.as_ref(),
        }),
        duplication: duplication.map(DuplicationResult::audit_view),
        health: health.map(HealthResult::audit_view),
    }
}

impl BaseCheckout for BaseWorktree {
    fn path(&self) -> &Path {
        Self::path(self)
    }
}

/// Retained reports, base cache and worktree inputs for a CLI audit.
struct AuditArtifacts<'a> {
    opts: &'a AuditOptions<'a>,
    /// The resolved run of the head side.
    head: &'a ResolvedRun,
    /// The checkout that owns the base worktree and its reusable cache. It
    /// differs from `opts.root` for `--staged`, which analyzes a temporary
    /// worktree.
    host_root: &'a Path,
    type_aware: AuditTypeAwareOptions<'a>,
    base_ref: &'a str,
    /// Resolved on first use, so an audit without changes reads no config.
    base_run: OnceLock<BaseRunInputs>,
}

impl AuditArtifacts<'_> {
    /// The `workspaces.patterns` that the base checkout and its cache key use.
    fn config_workspace_patterns(&self) -> &[String] {
        self.head
            .config()
            .workspaces
            .as_ref()
            .map_or(&[][..], |settings| &settings.patterns)
    }

    fn base_run(&self) -> &BaseRunInputs {
        self.base_run
            .get_or_init(|| BaseRunInputs::resolve(self.opts))
    }
}

/// The roots of one base pass.
#[derive(Clone, Copy)]
struct BaseAnalysisRoots<'a> {
    /// The checkout whose cache directory the base pass mirrors. It is
    /// `opts.root`, except for `--staged`.
    host: &'a Path,
    /// The analysis root inside the base worktree.
    base: &'a Path,
    /// The base ref of the audit. The base pass maps each `--critical-entry`
    /// selector through the renames since this ref. `None` without a ref.
    base_ref: Option<&'a str>,
}

/// Run the base analyses in the base worktree. `focus` scopes dead code and
/// duplication to the changed files and the pre-rename paths; without it, the
/// results stay unscoped.
fn run_audit_base_analyses(
    opts: &AuditOptions<'_>,
    base_run: &BaseRunInputs,
    head: &ResolvedRun,
    type_aware: AuditTypeAwareOptions<'_>,
    roots: BaseAnalysisRoots<'_>,
    side: fallow_engine::programmatic::AuditPass<'_>,
) -> Result<HeadAnalyses, ExitCode> {
    let base_root = roots.base;
    // The head and base passes run at the same time, so the base pass gets
    // its own cache directory inside the base worktree.
    let base_cache_dir = worktree_cache::cache_dir(base_root);
    let _base_parse_cache = worktree_cache::lend_to_base(opts, roots.host, base_root);
    let base_opts = base_run.options(opts, base_root, &base_run.config_path, &base_cache_dir);
    let run = side.run;
    let focus = side.files.focus();
    let share_dead_code_parse_with_health = side
        .plan
        .contains(fallow_engine::programmatic::CombinedPlan::SHARE_HEALTH);
    let pass = CheckPass {
        run,
        changed_since: None,
        changed_files: focus,
        retain_modules_for_health: share_dead_code_parse_with_health
            || opts.flags.contains(AuditFlags::BRIEF),
        public_api_signatures: opts.flags.contains(AuditFlags::BRIEF),
        snapshot: fallow_config::AnalysisSnapshot::Base,
        handover: crate::check::RunHandover::default(),
        delta_duplication: None,
    };
    let (mut check, duplication) =
        run_audit_check_and_duplication(&base_opts, type_aware, pass, side.plan)?;
    // The public-export set of the base graph is brief-only. The pass keeps
    // the graph for it, as the base options turn the brief off.
    if opts.flags.contains(AuditFlags::BRIEF)
        && let Some(check) = check.as_mut()
    {
        check.public_api_keys = Some(review_deltas::public_api_keys_from_check(
            Some(check),
            base_root,
        ));
        check.public_api_consumers = Some(review_deltas::public_api_consumers_from_check(
            check, base_root,
        ));
        let selectors =
            critical_entries::base_selectors(opts.critical_entries, opts.root, roots.base_ref);
        check.critical_entries = critical_entries::side_from_check(check, &selectors, false);
    }
    let shared_parse = if share_dead_code_parse_with_health {
        check.as_mut().and_then(|r| r.shared_parse.take())
    } else {
        None
    };
    let health = run_audit_health(&base_opts, run, None, None, shared_parse, true)?;
    if let Some(check) = check.as_mut() {
        check.shared_parse = None;
    }
    let own_config_unused_code =
        dead_code::base_own_config_unused_code(&dead_code::BaseOwnConfigInput {
            opts,
            type_aware,
            head,
            base_root,
            base_cache_dir: &base_cache_dir,
            base_run,
            focus,
            base_check: check.as_ref(),
        });
    Ok(Box::new(AuditReports {
        check,
        duplication,
        health,
        brief_diff_evidence: None,
        own_config_unused_code,
    }))
}

struct AuditResultParts {
    verdict: AuditVerdict,
    weakening_gate: Option<WeakeningGateResult>,
    failed_on_warnings: Option<&'static str>,
    summary: AuditSummary,
    attribution: AuditAttribution,
    dupe_demotion_diff_source: Option<DupeDemotionDiffSource>,
    base_snapshot: Option<AuditKeySnapshot>,
    comparison: Option<keys::AuditComparison>,
    base_snapshot_skipped: bool,
    changed_files_count: usize,
    changed_files: FxHashSet<PathBuf>,
    base_ref: String,
    base_description: Option<String>,
    base_sha: Option<String>,
    head_sha: Option<String>,
    output: OutputFormat,
    performance: bool,
    check: Option<CheckResult>,
    duplication: Option<DuplicationResult>,
    health: Option<HealthResult>,
    elapsed: Duration,
    review_deltas: Option<crate::audit_brief::ReviewDeltas>,
    weakening_signals: Vec<weakening::WeakeningSignal>,
    diff_risk: fallow_output::DiffRiskReport,
    workspace_changes: fallow_output::WorkspaceChangesReport,
    routing: Option<fallow_output::RoutingFacts>,
    ownership: Option<fallow_output::OwnershipFacts>,
    decision_surface: Option<fallow_output::DecisionSurface>,
    graph_snapshot_hash: Option<String>,
    change_anchors: Vec<crate::audit_walkthrough::ChangeAnchor>,
    diff_index: Option<fallow_output::DiffIndex>,
    critical_entries: Option<fallow_output::CriticalEntriesReport>,
    skipped: Vec<fallow_output::SkippedAnalysis>,
}

#[derive(Default)]
struct AuditBriefData {
    review_deltas: Option<crate::audit_brief::ReviewDeltas>,
    weakening_signals: Vec<weakening::WeakeningSignal>,
    routing: Option<fallow_output::RoutingFacts>,
    ownership: Option<fallow_output::OwnershipFacts>,
    decision_surface: Option<fallow_output::DecisionSurface>,
    graph_snapshot_hash: Option<String>,
    change_anchors: Vec<crate::audit_walkthrough::ChangeAnchor>,
    diff_index: Option<fallow_output::DiffIndex>,
}

struct AuditBriefDataInput<'a> {
    opts: &'a AuditOptions<'a>,
    rule_packs: Option<&'a fallow_config::ResolvedConfig>,
    check: Option<&'a CheckResult>,
    duplication: Option<&'a DuplicationResult>,
    health: Option<&'a HealthResult>,
    base_snapshot: Option<&'a AuditKeySnapshot>,
    changed_files: &'a FxHashSet<PathBuf>,
    base_ref: &'a str,
    head_sha: Option<&'a str>,
    /// The diff evidence that the HEAD analyses already read, if any.
    diff_evidence: Option<BriefDiffEvidence>,
    /// Diff-risk findings of the run. The brief weakening signals for tests,
    /// thresholds and suppressions come from this report.
    diff_risk: &'a fallow_output::DiffRiskReport,
    /// The changed manifests of the run, read by the shared audit runner.
    manifests: &'a AuditManifestDeltas,
}

/// Owned production-analysis inputs for the stable review-brief benchmark.
/// This is not a supported API.
#[doc(hidden)]
pub struct AuditReviewBenchmarkCorpus {
    root: PathBuf,
    state: Option<AuditReviewBenchmarkState>,
    head_sources: FxHashMap<String, String>,
}

struct AuditReviewBenchmarkState {
    head: HeadAnalyses,
    base_snapshot: AuditKeySnapshot,
    changed_files: FxHashSet<PathBuf>,
    external: AuditBriefExternalData,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AuditReviewBenchmarkResult {
    pub introduced_count: usize,
    pub inherited_count: usize,
    pub public_api_added_count: usize,
    pub decision_count: usize,
    pub rendered_bytes: usize,
}

/// Compute the impact closure for the review brief from the check result's
/// retained graph against the changed-file set.
///
/// Delegates changed-path resolution and graph traversal to the engine, then
/// returns `{ in_diff, affected_not_shown, coordination_gap }`. Returns `None`
/// when the graph was not retained (off the brief path) or no changed file maps
/// to a known module.
fn compute_brief_impact_closure(
    root: &std::path::Path,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<fallow_engine::module_graph::ImpactClosurePaths> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::impact_closure_for_changed_paths(graph, root, changed_files)
}

fn compute_brief_co_change_gaps(
    opts: &AuditOptions<'_>,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Vec<fallow_output::CoChangeGapFact> {
    let root = opts.root;
    let Some(graph) = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())
    else {
        return Vec::new();
    };
    // The check already reported an invalid workspace selection.
    let ws_roots = fallow_engine::workspace_scope::resolve_workspace_scope(
        root,
        opts.workspace,
        opts.changed_workspaces,
        &check.workspaces,
        &check.config.ignore_workspaces,
    )
    .ok()
    .flatten();
    fallow_engine::programmatic::brief::co_change_gaps(
        root,
        &check.config,
        Some(graph),
        check.brief_churn.as_ref(),
        ws_roots.as_ref(),
        changed_files,
    )
}

/// Compute the partition + order for the review brief's stage 2 from the
/// check result's retained graph against the changed-file set.
///
/// Maps each changed absolute path to its graph `FileId`, groups the changed
/// files into by-module units, and computes a dependency-sensible review order
/// over those units. Returns `None` when the graph was not retained (off the
/// brief path) or no changed file maps to a known module.
fn compute_brief_partition_order(
    root: &std::path::Path,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<fallow_engine::module_graph::PartitionOrderPaths> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::partition_order_for_changed_paths(graph, root, changed_files)
}

/// Precompute the per-changed-file `rel_path -> [(export-name, 1-based line)]` map
/// for the decision surface, from the retained graph's export spans + each file's
/// line offsets, BEFORE health drops the graph. Lets a coordination / public-API
/// decision anchor to the exact export line. `None` when the graph is not retained.
fn compute_brief_export_lines(
    root: &std::path::Path,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<FxHashMap<String, Vec<(String, u32)>>> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::export_lines_for_changed_paths(graph, root, changed_files)
}

/// Keep the changed exports whose declaration statement overlaps an added
/// diff line. The brief reports only these exports, so the search gap and the
/// test reach passes skip the other exports. Without a diff, keep all exports.
fn diff_touched_exports(
    mut exports: Vec<fallow_engine::module_graph::ChangedExport>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> Vec<fallow_engine::module_graph::ChangedExport> {
    let Some(diff_index) = diff_index else {
        return exports;
    };
    exports.retain(|export| {
        let key = diff_index.key_for_root_relative(&export.file);
        let (start, end) = export.declaration_lines;
        diff_index.range_overlaps_added(&key, u64::from(start), u64::from(end))
    });
    exports
}

/// List the exports of the changed files with their declaration lines, BEFORE
/// health drops the graph. The literal-search gap and the test reach passes
/// share this one parse. `None` when the graph is not retained.
fn compute_brief_changed_exports(
    root: &std::path::Path,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<Vec<fallow_engine::module_graph::ChangedExport>> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::changed_exports_for_changed_paths(graph, root, changed_files)
}

/// Precompute the literal-search gaps of the changed exports for the brief,
/// BEFORE health drops the graph. The brief keeps only the exports whose
/// declaration the diff touches. `None` when the graph is not retained.
fn compute_brief_search_gaps(
    root: &std::path::Path,
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
    changed_exports: Option<&[fallow_engine::module_graph::ChangedExport]>,
) -> Option<Vec<fallow_engine::module_graph::ExportSearchGapPaths>> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::search_gaps_for_changed_paths(
        graph,
        root,
        changed_files,
        changed_exports?,
    )
}

/// Precompute how tests reach the value exports of the changed files, BEFORE
/// health drops the graph. The brief keeps only the exports whose declaration
/// the diff touches. Uses the same test-path classification as the weakening
/// scan. `None` when the graph is not retained.
fn compute_brief_test_reach(
    root: &std::path::Path,
    check: &CheckResult,
    changed_exports: Option<&[fallow_engine::module_graph::ChangedExport]>,
) -> Option<fallow_engine::module_graph::TestReachPaths> {
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())?;

    fallow_engine::module_graph::test_reach_for_changed_paths(
        graph,
        root,
        changed_exports?,
        &|path| fallow_engine::test_paths::is_test_code_path_str(root, path),
    )
}

/// Read the export names of the test reach files at the base side of the
/// diff. The brief labels an export `new` only when its name is not among
/// them. A renamed file is read at its path before the rename. `None` when
/// the project has no tests, because the brief then lists no rows.
use fallow_engine::programmatic::brief::compute_brief_test_reach_base_exports;

/// Run the audit of `opts` with the run that its options resolve.
#[cfg(test)]
fn execute_audit(opts: &AuditOptions<'_>) -> Result<AuditResult, ExitCode> {
    let head = runs::options_run(opts)?;
    fallow_engine::thread_pool::in_audit_pool(|| {
        execute_audit_for_host(opts, AuditTypeAwareOptions::default(), opts.root, &head)
    })
}

/// An empty diff skips all analysis passes. Check the requested inputs
/// here because those passes normally read the baseline sections.
fn validate_empty_audit_baselines(opts: &AuditOptions<'_>) -> Result<(), ExitCode> {
    use fallow_engine::baseline::{BaselineFile, BaselineKind};

    for (kind, path) in [
        (BaselineKind::DeadCode, opts.dead_code_baseline),
        (BaselineKind::Health, opts.health_baseline),
        (BaselineKind::Duplication, opts.duplication_baseline),
    ] {
        let Some(path) = path else { continue };
        let shown = fallow_output::display_path(path);
        let content =
            fallow_engine::saved_file::read_saved_file(opts.root, path).map_err(|error| {
                emit_input_error(&format!("failed to read baseline: {error}"), opts.output)
            })?;
        let file = BaselineFile::parse(&content).map_err(|error| {
            let error = BaselineFile::with_migration_path(
                &error,
                path,
                opts.root,
                opts.config_path.as_deref(),
            );
            emit_input_error(
                &format!("failed to parse baseline {shown}: {error}"),
                opts.output,
            )
        })?;
        let present = match kind {
            BaselineKind::DeadCode => file.dead_code.is_some(),
            BaselineKind::Health => file.health.is_some(),
            BaselineKind::Duplication => file.duplication.is_some(),
        };
        if !present {
            return Err(emit_input_error(
                &format!(
                    "failed to parse baseline {shown}: no {} section in the baseline",
                    kind.as_str()
                ),
                opts.output,
            ));
        }
    }
    Ok(())
}

/// Run the audit of `opts.root` with the resolved run `head`. `host_root` is
/// the checkout that owns the base worktree. It is not `opts.root` when
/// `opts.root` is the temporary worktree of `--staged`.
fn execute_audit_for_host(
    opts: &AuditOptions<'_>,
    type_aware: AuditTypeAwareOptions<'_>,
    host_root: &Path,
    head: &ResolvedRun,
) -> Result<AuditResult, ExitCode> {
    let _single_error = crate::error::SingleError::start();
    // The base cache stores the installed files that the run reads.
    let _installed_reads = (!opts.flags.contains(AuditFlags::NO_CACHE))
        .then(fallow_engine::installed_reads::InstalledReadRecording::start);
    let start = Instant::now();

    let base = resolve_base_ref(opts)?;

    let mut changed_files = audit_changed_files(opts, &base.git_ref)?;
    if let Some(walkthrough_file) = opts.walkthrough_file
        && let Ok(walkthrough_file) = dunce::canonicalize(walkthrough_file)
    {
        changed_files.remove(&walkthrough_file);
    }
    let unscoped_changed_files = opts.scope.as_deref().map(|scope| {
        let unscoped = changed_files.clone();
        changed_files.retain(|file| crate::scope_path::scope_covers(scope, file));
        unscoped
    });
    let changed_files_count = changed_files.len();

    let staged = (host_root != opts.root)
        .then(|| runs::staged_run(head, opts.root, opts))
        .transpose()?;
    let active_head = staged.as_ref().unwrap_or(head);
    validate_audit_type_aware_options(opts, type_aware, active_head)?;
    let skipped = fallow_engine::programmatic::runtime::skipped_analyses(
        active_head,
        opts.analyses.architecture,
    );
    // An edit outside the scope can introduce a dead-code finding inside it.
    let edits_outside_scope = unscoped_changed_files
        .as_ref()
        .is_some_and(|files| !files.is_empty())
        && matches!(opts.gate, fallow_config::AuditGate::NewOnly)
        && opts
            .analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DEAD_CODE);
    if changed_files.is_empty() && !edits_outside_scope {
        validate_empty_audit_baselines(opts)?;
        return Ok(empty_audit_result(base, opts, skipped, start.elapsed()));
    }
    let rule_packs = weakening::rule_pack_config(active_head);
    let host = AuditArtifacts {
        opts,
        head: active_head,
        host_root,
        type_aware,
        base_ref: &base.git_ref,
        base_run: OnceLock::new(),
    };
    let options = opts.engine_options();
    let compare_commit = base.compare_commit(opts.root);
    let audit = fallow_engine::programmatic::run_audit(host.prepared(
        &options,
        (changed_files, unscoped_changed_files),
        &compare_commit,
        &base.inherited_refs,
    ))?;
    let Some(run) = audit
        .comparison
        .filter(|run| changed_files_count > 0 || run.outcome.attribution.dead_code_introduced > 0)
    else {
        return Ok(empty_audit_result(base, opts, skipped, start.elapsed()));
    };
    Ok(finish_audit_result(
        AuditFinishInput {
            opts,
            rule_packs,
            changed_files_count,
            base_ref: base.git_ref,
            base_description: base.description,
            inherited_refs: base.inherited_refs,
            staged_host: (host_root != opts.root).then_some(host_root),
            shas: AuditShas {
                base_sha: audit.base_sha,
                head_sha: audit.head_sha,
            },
            start,
            skipped,
        },
        run,
        compute_audit_brief_data,
    ))
}

/// Inputs threaded from the audit prelude into [`finish_audit_result`].
struct AuditFinishInput<'a> {
    opts: &'a AuditOptions<'a>,
    /// The head config with the rule packs, for the trusted-file scan.
    rule_packs: Option<&'a fallow_config::ResolvedConfig>,
    changed_files_count: usize,
    base_ref: String,
    base_description: Option<String>,
    inherited_refs: Vec<String>,
    /// The checkout of a staged audit.
    staged_host: Option<&'a Path>,
    shas: AuditShas,
    start: Instant,
    skipped: Vec<fallow_output::SkippedAnalysis>,
}

struct AuditShas {
    base_sha: Option<String>,
    head_sha: Option<String>,
}

fn print_audit_warnings(
    opts: &AuditOptions<'_>,
    outcome: &fallow_engine::audit::audit_run::AuditOutcome,
) {
    if let Some(message) = outcome.attribution.worsened_diagnostic
        && !matches!(opts.output, fallow_config::OutputFormat::Json)
    {
        errln!("{message}");
    }
    if !matches!(opts.output, fallow_config::OutputFormat::Human)
        || opts.flags.contains(AuditFlags::QUIET)
    {
        return;
    }
    let skipped = outcome
        .base_snapshot
        .as_ref()
        .and_then(AuditKeySnapshot::skipped_projects_warning);
    for warning in [
        skipped.as_deref(),
        outcome.type_aware_degrade_warning.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        errln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                format_args!("Type-aware: {warning}")
            )
        );
    }
}

/// JSON and the GitHub summary point to the first caller. The changed files
/// already respect the requested path. If none of the callers changed, prefer
/// a caller under that path and keep the other sites in their original order.
fn prefer_scoped_callers(check: &mut CheckResult, scope: &Path, changed: &FxHashSet<PathBuf>) {
    fn prefer<T>(
        sites: &mut [T],
        path: impl Fn(&T) -> &Path,
        scope: &Path,
        changed: &FxHashSet<PathBuf>,
    ) {
        let first = sites
            .iter()
            .position(|site| changed.contains(path(site)))
            .or_else(|| {
                sites
                    .iter()
                    .position(|site| crate::scope_path::scope_covers(scope, path(site)))
            });
        if let Some(index) = first {
            sites[..=index].rotate_right(1);
        }
    }

    for finding in &mut check.results.unlisted_dependencies {
        prefer(
            &mut finding.dep.imported_from,
            |site| &site.path,
            scope,
            changed,
        );
    }
    for finding in &mut check.results.unlisted_binaries {
        prefer(
            &mut finding.binary.used_in,
            |site| &site.path,
            scope,
            changed,
        );
    }
}

/// Build the final `AuditResult` from a completed audit run: report a degraded
/// type-aware comparison, compute the review-brief data, and keep every part
/// the renderers read.
fn finish_audit_result(
    input: AuditFinishInput<'_>,
    run: AuditRun<HeadAnalyses>,
    build_brief: impl FnOnce(AuditBriefDataInput<'_>) -> AuditBriefData,
) -> AuditResult {
    let opts = input.opts;
    let AuditRun {
        analyses,
        changed_files,
        outcome,
    } = run;
    print_audit_warnings(opts, &outcome);
    let summary = outcome.summary;
    let findings =
        summary.dead_code_findings + summary.complexity_findings + summary.duplication_clone_groups;
    crate::run_facts::observe(|facts| facts.note_final_result_count(findings));
    let AuditShas { base_sha, head_sha } = input.shas;
    let AuditReports {
        mut check,
        duplication,
        health,
        brief_diff_evidence,
        own_config_unused_code: _,
    } = *analyses;
    let critical_entries = critical_entries::report(
        opts,
        check.as_ref(),
        outcome.base_snapshot.as_ref(),
        &changed_files,
    );
    let brief = build_brief(AuditBriefDataInput {
        opts,
        rule_packs: input.rule_packs,
        check: check.as_ref(),
        duplication: duplication.as_ref(),
        health: health.as_ref(),
        base_snapshot: outcome.base_snapshot.as_ref(),
        changed_files: &changed_files,
        base_ref: &input.base_ref,
        head_sha: head_sha.as_deref(),
        diff_evidence: brief_diff_evidence,
        diff_risk: &outcome.diff_risk,
        manifests: &outcome.manifests,
    });
    let weakening_gate = weakening_gate::evaluate(
        opts.fail_on_weakening,
        &outcome.diff_risk,
        weakening_gate::SecurityScanInput {
            config: input.rule_packs,
            root: opts.root,
            base_ref: &input.base_ref,
            changed_files: &changed_files,
            inherited_refs: &input.inherited_refs,
            staged_host: input.staged_host,
            agent_gate: opts.flags.contains(AuditFlags::AGENT_GATE),
        },
    );

    if let (Some(check), Some(scope)) = (&mut check, opts.scope.as_deref()) {
        prefer_scoped_callers(check, scope, &changed_files);
    }

    build_audit_result(AuditResultParts {
        verdict: outcome.verdict,
        weakening_gate,
        failed_on_warnings: outcome
            .failed_on_warnings
            .then(|| opts.fail_on_findings.switch())
            .flatten(),
        summary,
        attribution: outcome.attribution,
        dupe_demotion_diff_source: outcome.dupe_demotion_diff_source,
        base_snapshot: outcome.base_snapshot,
        comparison: Some(outcome.comparison),
        base_snapshot_skipped: outcome.base_snapshot_skipped,
        changed_files_count: input.changed_files_count,
        changed_files,
        base_ref: input.base_ref,
        base_description: input.base_description,
        base_sha,
        head_sha,
        output: opts.output,
        performance: opts.flags.contains(AuditFlags::PERFORMANCE),
        check,
        duplication,
        health,
        elapsed: input.start.elapsed(),
        review_deltas: brief.review_deltas,
        weakening_signals: brief.weakening_signals,
        diff_risk: outcome.diff_risk,
        workspace_changes: outcome.manifests.workspace_changes(),
        routing: brief.routing,
        ownership: brief.ownership,
        decision_surface: brief.decision_surface,
        graph_snapshot_hash: brief.graph_snapshot_hash,
        change_anchors: brief.change_anchors,
        diff_index: brief.diff_index,
        critical_entries,
        skipped: input.skipped,
    })
}

fn compute_audit_brief_data(input: AuditBriefDataInput<'_>) -> AuditBriefData {
    if !input.opts.flags.contains(AuditFlags::BRIEF) {
        return AuditBriefData::default();
    }

    let root = input
        .check
        .map_or_default(|check| check.config.root.clone());
    let max_file_size_bytes = input
        .check
        .and_then(|check| check.config.max_file_size_bytes);
    let head_source = |rel: &str| {
        fallow_engine::project_text::read_project_text(&root, Path::new(rel), max_file_size_bytes)
            .ok()
    };
    compute_audit_brief_data_with_lookups(input, None, &head_source)
}

struct AuditBriefExternalData {
    security_step_signals: Vec<weakening::WeakeningSignal>,
    routing: Option<fallow_output::RoutingFacts>,
    diff_evidence: BriefDiffEvidence,
    dependency_anchors: Vec<fallow_engine::programmatic::decision_surface::DependencyAnchor>,
    workspace_packages_added: Vec<String>,
}

fn prepare_audit_brief_external_data(
    opts: &AuditOptions<'_>,
    check: Option<&CheckResult>,
    changed_files: &FxHashSet<PathBuf>,
    base_ref: &str,
) -> AuditBriefExternalData {
    let security_step_signals =
        compute_security_step_signals(opts.root, base_ref, changed_files).signals;
    let routing = check.map(|check| routing::brief_routing(opts.root, check, changed_files));
    let diff_evidence = compute_brief_diff_evidence(opts.root, base_ref, opts.walkthrough_file);
    let (dependency_anchors, workspace_packages_added) =
        manifest_deltas::preloaded_manifest_deltas(opts, check, changed_files, base_ref);
    AuditBriefExternalData {
        security_step_signals,
        routing,
        diff_evidence,
        dependency_anchors,
        workspace_packages_added,
    }
}

#[path = "audit_brief_diff_evidence.rs"]
mod brief_diff_evidence;
#[path = "audit_brief_graph_facts.rs"]
mod brief_graph_facts;
use brief_diff_evidence::{BriefDiffEvidence, compute_brief_diff_evidence, diff_rename_old_path};
use brief_graph_facts::{
    compute_brief_focus_facts, compute_brief_internal_consumers, compute_brief_package_importers,
    compute_brief_test_adjacency,
};
#[path = "audit_preloaded_run.rs"]
mod preloaded_run;
use preloaded_run::attribute_preloaded_run;
#[path = "audit_benchmark_options.rs"]
mod benchmark_options;
use benchmark_options::*;

/// Build the analysis corpus and preload every external input used by the
/// review-brief assembly benchmark. This is not a supported API.
#[doc(hidden)]
pub fn create_audit_review_benchmark_corpus(
    root: &Path,
    changed_files: &[PathBuf],
    threads: usize,
) -> Result<AuditReviewBenchmarkCorpus, ExitCode> {
    let (root, changed_files) = runs::canonical_changed_files(root, changed_files);
    let root = root.as_path();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache-benchmark");
    let opts = audit_review_benchmark_options(root, &config_path, &cache_dir, threads);
    let run = runs::options_run(&opts)?;
    let mut head = run_audit_head_analyses(
        &opts,
        HeadPass::new(&opts, &run, &changed_files),
        AuditTypeAwareOptions::default(),
        None,
    )?;

    // The benchmark targets review assembly. Keeping the duplication and health
    // domains empty prevents their optional diff and snapshot side effects from
    // entering the timed path while dead-code attribution remains scalable.
    head.duplication = None;
    head.health = None;
    if let Some(check) = head.check.as_mut() {
        check.public_api_keys = Some(
            changed_files
                .iter()
                .filter_map(|path| {
                    let relative = path.strip_prefix(root).ok()?;
                    let index = path.file_stem()?.to_str()?.strip_prefix("module")?;
                    let relative = relative.to_string_lossy().replace('\\', "/");
                    Some([
                        format!("{relative}::used{index}"),
                        format!("{relative}::unused{index}"),
                    ])
                })
                .flatten()
                .collect(),
        );
    }
    let mut base_snapshot = AuditKeySnapshot::from_view(&head.view());
    let dead_code_keys = sorted_keys(&base_snapshot.dead_code);
    for key in dead_code_keys.into_iter().step_by(2) {
        base_snapshot.dead_code.remove(&key);
        base_snapshot.unscoped_dead_code.remove(&key);
    }
    let public_api_keys = sorted_keys(&base_snapshot.public_api);
    for key in public_api_keys.into_iter().step_by(2) {
        base_snapshot.public_api.remove(&key);
    }

    let external = prepare_audit_brief_external_data(
        &opts,
        head.check.as_ref(),
        &changed_files,
        "benchmark-base",
    );
    let head_sources = changed_files
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(root).ok()?;
            let source = std::fs::read_to_string(path).ok()?;
            Some((relative.to_string_lossy().replace('\\', "/"), source))
        })
        .collect();

    Ok(AuditReviewBenchmarkCorpus {
        root: root.to_path_buf(),
        state: Some(AuditReviewBenchmarkState {
            head,
            base_snapshot,
            changed_files,
            external,
        }),
        head_sources,
    })
}

/// Finding counts that the audit analyses benchmark checks after each run.
/// This is not a supported API.
#[doc(hidden)]
#[derive(Debug, PartialEq, Eq)]
pub struct AuditAnalysesBenchmarkResult {
    pub introduced_count: usize,
    pub inherited_count: usize,
    pub clone_group_count: usize,
    pub health_finding_count: usize,
}

/// Run the HEAD analyses and the focused base analyses of one audit in
/// parallel, as the production audit does, then attribute the dead-code
/// findings. The base side reads a prepared tree instead of a git worktree,
/// so no git process runs. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_audit_analyses(
    head_root: &Path,
    base_root: &Path,
    changed_files: &[PathBuf],
    threads: usize,
) -> Result<AuditAnalysesBenchmarkResult, ExitCode> {
    let (head_root, changed_files) = runs::canonical_changed_files(head_root, changed_files);
    let head_root = head_root.as_path();
    let config_path = None;
    let cache_dir = head_root.join(".fallow-cache-benchmark");
    let mut opts = audit_review_benchmark_options(head_root, &config_path, &cache_dir, threads);
    // The review brief has its own benchmark and reads git history.
    opts.flags = opts.flags.without(AuditFlags::BRIEF);
    let focus = fallow_engine::audit::audit_run::base_focus_files(&changed_files, &[]);
    // Production canonicalizes the base root, because a session
    // canonicalizes its root and a focus set under a symbolic link would
    // match no finding.
    let base_root = dunce::canonicalize(base_root).unwrap_or_else(|_| base_root.to_path_buf());
    let base_root = base_root.as_path();
    let base_focus =
        fallow_engine::audit::audit_run::remap_focus_files(&focus, head_root, base_root);
    let run = runs::options_run(&opts)?;
    let base_run = BaseRunInputs::resolve(&opts);
    let (head, base) = crate::run_facts::join(
        || {
            let type_aware = AuditTypeAwareOptions::default();
            run_audit_head_analyses(
                &opts,
                HeadPass::new(&opts, &run, &changed_files),
                type_aware,
                None,
            )
        },
        || {
            let base = runs::worktree_run(&run, base_root, &opts, "--base")?;
            run_audit_base_analyses(
                &opts,
                &base_run,
                &run,
                AuditTypeAwareOptions::default(),
                BaseAnalysisRoots {
                    host: opts.root,
                    base: base_root,
                    base_ref: None,
                },
                fallow_engine::programmatic::AuditPass::new(
                    &opts.engine_options(),
                    &base,
                    fallow_engine::programmatic::AuditFiles::Base(base_focus.as_ref()),
                    opts.flags.contains(AuditFlags::BRIEF),
                ),
            )
        },
    );
    let (head, base) = (head?, base?);
    let base_snapshot = AuditKeySnapshot::from_base_view(&base.view(), base_focus.as_ref());
    let run = attribute_preloaded_run(&opts, head, base_snapshot, changed_files);
    let clone_group_count = run
        .analyses
        .duplication
        .as_ref()
        .map_or(0, |duplication| duplication.report.clone_groups.len());
    let health_finding_count = run
        .analyses
        .health
        .as_ref()
        .map_or(0, |health| health.report.findings.len());
    Ok(AuditAnalysesBenchmarkResult {
        introduced_count: run.outcome.attribution.dead_code_introduced,
        inherited_count: run.outcome.attribution.dead_code_inherited,
        clone_group_count,
        health_finding_count,
    })
}

/// Run production audit assembly and compact tagged review-brief JSON rendering
/// over a fully preloaded corpus. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_audit_review_brief_many_changed_files_json(
    corpus: &mut AuditReviewBenchmarkCorpus,
) -> Result<AuditReviewBenchmarkResult, ExitCode> {
    benchmark_audit_review_brief_started_at(corpus, Instant::now())
}

/// Benchmark body with an explicit start time, so tests can simulate a slow
/// timed path without sleeping.
fn benchmark_audit_review_brief_started_at(
    corpus: &mut AuditReviewBenchmarkCorpus,
    start: Instant,
) -> Result<AuditReviewBenchmarkResult, ExitCode> {
    let AuditReviewBenchmarkState {
        head,
        base_snapshot,
        changed_files,
        external,
    } = corpus.state.take().ok_or_else(exit_invalid_input)?;
    let config_path = None;
    let cache_dir = corpus.root.join(".fallow-cache-benchmark");
    let opts = audit_review_benchmark_options(&corpus.root, &config_path, &cache_dir, 1);
    let head_source = |relative: &str| corpus.head_sources.get(relative).cloned();
    let changed_files_count = changed_files.len();
    // The next iteration reuses the preloaded manifest deltas, so the
    // benchmark never reads git.
    let dependency_anchors = external.dependency_anchors.clone();
    let workspace_packages_added = external.workspace_packages_added.clone();
    let run = attribute_preloaded_run(&opts, head, base_snapshot, changed_files);
    let mut result = finish_audit_result(
        AuditFinishInput {
            opts: &opts,
            rule_packs: None,
            changed_files_count,
            base_ref: "benchmark-base".to_owned(),
            base_description: None,
            inherited_refs: Vec::new(),
            staged_host: None,
            shas: AuditShas {
                base_sha: None,
                head_sha: Some("benchmark-head".to_owned()),
            },
            start,
            skipped: Vec::new(),
        },
        run,
        |input| compute_audit_brief_data_with_lookups(input, Some(external), &head_source),
    );
    if result.verdict != AuditVerdict::Fail {
        return Err(exit_invalid_input());
    }
    let decision_count = result
        .decision_surface
        .as_ref()
        .map_or(0, |surface| surface.decisions.len());
    // The wall clock and the process-wide telemetry run id are ambient inputs.
    // They must not change the rendered size between two runs of one corpus.
    result.elapsed = Duration::ZERO;
    let output = crate::audit_brief::build_brief_json(&result, result.diff_index.as_ref())?;
    let value =
        fallow_output::serialize_review_brief_json_output(output, result.type_aware_meta(), None)
            .map_err(|_| exit_invalid_input())?;
    if value.get("kind").and_then(serde_json::Value::as_str) != Some("audit-brief") {
        return Err(exit_invalid_input());
    }
    let rendered = crate::json_style::JsonStyle::Compact
        .serialize_report(value)
        .map_err(|_| exit_invalid_input())?;
    let benchmark_result = AuditReviewBenchmarkResult {
        introduced_count: result.attribution.dead_code_introduced,
        inherited_count: result.attribution.dead_code_inherited,
        public_api_added_count: result
            .review_deltas
            .as_ref()
            .map_or(0, |deltas| deltas.public_api_added.len()),
        decision_count,
        rendered_bytes: rendered.len(),
    };
    let changed_files: FxHashSet<PathBuf> = result.changed_files.drain(..).collect();
    corpus.state = Some(AuditReviewBenchmarkState {
        head: Box::new(AuditReports {
            check: result.check.take(),
            duplication: result.duplication.take(),
            health: result.health.take(),
            brief_diff_evidence: None,
            own_config_unused_code: None,
        }),
        base_snapshot: result.base_snapshot.take().ok_or_else(exit_invalid_input)?,
        changed_files,
        external: AuditBriefExternalData {
            // Keep only the brief-local CI signals: the next iteration projects
            // the diff-risk signals from its own report again.
            security_step_signals: std::mem::take(&mut result.weakening_signals)
                .into_iter()
                .filter(|signal| signal.kind == weakening::WeakeningKind::SecurityCheckRemoved)
                .collect(),
            routing: result.routing.take(),
            diff_evidence: BriefDiffEvidence {
                change_anchors: std::mem::take(&mut result.change_anchors),
                diff_index: result.diff_index.take(),
            },
            dependency_anchors,
            workspace_packages_added,
        },
    });
    Ok(benchmark_result)
}

fn compute_audit_brief_data_with_lookups(
    input: AuditBriefDataInput<'_>,
    preloaded: Option<AuditBriefExternalData>,
    head_source: &dyn Fn(&str) -> Option<String>,
) -> AuditBriefData {
    if !input.opts.flags.contains(AuditFlags::BRIEF) {
        return AuditBriefData::default();
    }

    let mut review_deltas = Some(review_deltas::compute_review_deltas(&input));
    // Every git-backed pass (security steps, routing, diff evidence, manifest
    // diff) comes from the preloaded package when one exists, so the benchmark
    // path never re-spawns git per iteration.
    let (preloaded_diff_evidence, preloaded) = match preloaded {
        Some(external) => (
            Some(external.diff_evidence),
            Some((
                external.security_step_signals,
                external.routing,
                external.dependency_anchors,
                external.workspace_packages_added,
            )),
        ),
        None => (None, None),
    };
    let trusted_file_signals = weakening::trusted_file_signals_of(&input);
    let diff_evidence = preloaded_diff_evidence
        .or(input.diff_evidence)
        .unwrap_or_else(|| {
            compute_brief_diff_evidence(
                input.opts.root,
                input.base_ref,
                input.opts.walkthrough_file,
            )
        });
    let rename_old_path = |rel: &str| diff_rename_old_path(diff_evidence.diff_index.as_ref(), rel);
    // A consumer path is a base path. A renamed file is in the diff under its
    // head path, so its base path counts too.
    let rename_sources: FxHashSet<String> = input
        .changed_files
        .iter()
        .filter_map(|path| path.strip_prefix(input.opts.root).ok())
        .filter_map(|rel| rename_old_path(&rel.to_string_lossy().replace('\\', "/")))
        .collect();
    let in_diff = |rel: &str| {
        rename_sources.contains(rel) || input.changed_files.contains(&input.opts.root.join(rel))
    };
    let (security_step_signals, routing, dependency_anchors, workspace_packages_added) = preloaded
        .unwrap_or_else(|| {
            let anchors = input.manifests.dependency_anchors(
                input
                    .check
                    .and_then(|check| check.package_importers.as_ref()),
            );
            let workspace_packages = input.manifests.workspace_packages_added();
            (
                compute_security_step_signals(input.opts.root, input.base_ref, input.changed_files)
                    .signals,
                input.check.map(|check| {
                    routing::brief_routing(input.opts.root, check, input.changed_files)
                }),
                anchors,
                workspace_packages,
            )
        });
    let has_base_snapshot = manifest_deltas::fill_review_deltas(
        &mut review_deltas,
        &dependency_anchors,
        workspace_packages_added,
    );
    let weakening_signals =
        weakening::brief_signals(input.diff_risk, security_step_signals, trusted_file_signals);

    // Decision surface: classify the SOLID-3 candidates, rank, cap, and route.
    let decision_surface = Some(compute_decision_surface_with_lookups(
        input.opts,
        input.check,
        review_deltas.as_ref().filter(|_| has_base_snapshot),
        routing.as_ref(),
        &DecisionSurfaceLookups {
            dependency_anchors: &dependency_anchors,
            head_source,
            rename_old_path: &rename_old_path,
            in_diff: &in_diff,
        },
    ));

    let change_anchors = diff_evidence.change_anchors;

    // Graph-snapshot hash pins key sets, resolved base, head sha, and anchors.
    let graph_snapshot_hash = Some(compute_graph_snapshot_hash(
        input.check,
        input.duplication,
        input.health,
        input.base_ref,
        input.head_sha,
        &change_anchors,
    ));

    let ownership = input
        .check
        .and_then(|check| compute_ownership(check, input.changed_files));

    AuditBriefData {
        review_deltas,
        weakening_signals,
        routing,
        ownership,
        decision_surface,
        graph_snapshot_hash,
        change_anchors,
        diff_index: diff_evidence.diff_index,
    }
}

/// Compute the decision surface from the assembled brief inputs: gather the
/// boundary anchors (one representative per introduced zone-pair), the
/// coordination gaps, and the impact-closure blast magnitude, then run the
/// extractor. The cap is taken from the audit options (clamped to [3, 5] by the
/// extractor). Returns an empty surface when no check result is available.
/// The per-run lookups the decision extractor needs beyond the brief data:
/// head sources for suppression checks, the rename map for review memory, and
/// the dependency candidates read from the changed manifests.
struct DecisionSurfaceLookups<'a> {
    dependency_anchors: &'a [fallow_engine::programmatic::decision_surface::DependencyAnchor],
    head_source: &'a dyn Fn(&str) -> Option<String>,
    rename_old_path: &'a dyn Fn(&str) -> Option<String>,
    in_diff: &'a dyn Fn(&str) -> bool,
}

fn compute_decision_surface_with_lookups(
    opts: &AuditOptions<'_>,
    check: Option<&CheckResult>,
    review_deltas: Option<&crate::audit_brief::ReviewDeltas>,
    routing: Option<&fallow_output::RoutingFacts>,
    lookups: &DecisionSurfaceLookups<'_>,
) -> fallow_output::DecisionSurface {
    use fallow_engine::programmatic::decision_surface::{
        CoordinationAnchor, DecisionInputs, extract_decision_surface,
    };

    let (Some(check), Some(deltas)) = (check, review_deltas) else {
        return fallow_output::DecisionSurface::default();
    };
    let root = &check.config.root;

    let boundary_anchors = decision_boundary_anchors(check, deltas, root);

    // Coordination gaps projected to the public-API/contract decision shape.
    // Aggregate per changed file: ONE contract decision per changed file (R1
    // batch-consolidate), counting its distinct non-diff consumers as the blast.
    let closure = check.impact_closure.as_ref();
    let mut coordination: Vec<CoordinationAnchor> =
        closure.map_or_default(|c| review_deltas::aggregate_coordination_gaps(&c.coordination_gap));
    let affected_not_shown = closure.map_or(0, |c| c.affected_not_shown.len() as u64);

    let empty_routing = fallow_output::RoutingFacts::default();
    let routing = routing.unwrap_or(&empty_routing);

    // Resolve a contract symbol's 1-based declaration line from the per-file
    // export-line map precomputed on the brief path (the graph is already dropped
    // by health here, so we cannot re-derive it now). Lets coordination /
    // public-API decisions deep-link to the exact export instead of the file head.
    for anchor in &mut coordination {
        anchor.line = review_deltas::resolve_export_line(
            check.export_lines.as_ref(),
            &anchor.changed_file,
            &anchor.consumed_symbols,
        );
    }
    let export_lines = check.export_lines.as_ref();
    let public_api_anchor_line =
        review_deltas::first_export_key_line(export_lines, &deltas.public_api_added);
    let public_api_changed_anchor_line = review_deltas::first_changed_signature_line(
        check.public_api_signatures.side(),
        &deltas.public_api_changed,
    );

    // Honest per-anchor consumer count, looked up from the map precomputed before
    // the graph drop. `0` for an anchor with no recorded importers (a new file).
    let internal_consumers_map = check.internal_consumers.as_ref();
    let internal_consumers = |rel: &str| -> u64 {
        internal_consumers_map
            .and_then(|map| map.get(rel))
            .copied()
            .unwrap_or(0)
    };

    extract_decision_surface(&DecisionInputs {
        deltas,
        boundary_anchors: &boundary_anchors,
        coordination: &coordination,
        dependency_anchors: lookups.dependency_anchors,
        public_api_anchor_line,
        public_api_changed_anchor_line,
        affected_not_shown,
        routing,
        head_source: lookups.head_source,
        rename_old_path: lookups.rename_old_path,
        internal_consumers: &internal_consumers,
        in_diff: lookups.in_diff,
        cap: opts.max_decisions,
    })
}

fn decision_boundary_anchors(
    check: &CheckResult,
    deltas: &crate::audit_brief::ReviewDeltas,
    root: &std::path::Path,
) -> Vec<fallow_engine::programmatic::decision_surface::BoundaryAnchor> {
    use fallow_engine::programmatic::decision_surface::BoundaryAnchor;

    let mut boundary_anchors: Vec<BoundaryAnchor> = Vec::new();
    let mut seen_pairs: FxHashSet<String> = FxHashSet::default();
    for finding in &check.results.boundary_violations {
        let key = review_deltas::boundary_edge_key(finding);
        if !deltas.boundary_introduced.contains(&key) || !seen_pairs.insert(key.clone()) {
            continue;
        }
        boundary_anchors.push(BoundaryAnchor {
            zone_pair_key: key,
            from_file: fallow_engine::module_graph::relative_key_path(
                &finding.violation.from_path,
                root,
            ),
            from_zone: finding.violation.from_zone.clone(),
            to_zone: finding.violation.to_zone.clone(),
            line: finding.violation.line,
        });
    }
    boundary_anchors
}

fn build_audit_result(parts: AuditResultParts) -> AuditResult {
    AuditResult {
        verdict: parts.verdict,
        failed_on_warnings: parts.failed_on_warnings,
        weakening_gate: parts.weakening_gate,
        summary: parts.summary,
        attribution: parts.attribution,
        dupe_demotion_diff_source: parts.dupe_demotion_diff_source,
        base_snapshot: parts.base_snapshot,
        comparison: parts.comparison,
        base_snapshot_skipped: parts.base_snapshot_skipped,
        changed_files_count: parts.changed_files_count,
        changed_files: parts.changed_files.into_iter().collect(),
        base_ref: parts.base_ref,
        base_description: parts.base_description,
        base_sha: parts.base_sha,
        shallow_clone_without_base: false,
        head_sha: parts.head_sha,
        output: parts.output,
        performance: parts.performance,
        check: parts.check,
        duplication: parts.duplication,
        health: parts.health.map(HealthResult::with_listed_findings_gate),
        elapsed: parts.elapsed,
        review_deltas: parts.review_deltas,
        weakening_signals: parts.weakening_signals,
        diff_risk: parts.diff_risk,
        workspace_changes: parts.workspace_changes,
        routing: parts.routing,
        ownership: parts.ownership,
        decision_surface: parts.decision_surface,
        graph_snapshot_hash: parts.graph_snapshot_hash,
        change_anchors: parts.change_anchors,
        diff_index: parts.diff_index,
        critical_entries: parts.critical_entries,
        skipped: parts.skipped,
    }
}

#[path = "audit_health.rs"]
mod audit_health;
use audit_health::run_audit_health;

#[path = "audit_impact_record.rs"]
mod impact_record;
#[path = "audit_output.rs"]
mod output;
use impact_record::record_audit_impact;

pub use output::audit_json_header_input;
pub use output::{
    insert_audit_dead_code_json, insert_audit_duplication_json, insert_audit_health_json,
    print_audit_findings, print_audit_result, print_audit_result_for_brief,
};

/// Run and print one audit with the resolved run `head`. `host_root` is the
/// checkout of `--staged` when `opts.root` is its temporary worktree,
/// otherwise `None`.
pub fn run_audit_with_type_aware(
    opts: &AuditOptions<'_>,
    head: &ResolvedRun,
    gate_marker: Option<&str>,
    type_aware: AuditTypeAwareOptions<'_>,
    host_root: Option<&Path>,
) -> ExitCode {
    let host_root = host_root.unwrap_or(opts.root);
    if let Err(e) = fallow_engine::health::validate_coverage_root_absolute(opts.coverage_root) {
        return crate::error::emit_input_error_with_style(&e, opts.output, opts.json_style);
    }
    let coverage_resolved = opts
        .coverage
        .map(|p| crate::health::scoring::resolve_relative_to_root(p, Some(opts.root)));
    let runtime_coverage_resolved = opts
        .runtime_coverage
        .map(|p| crate::health::scoring::resolve_relative_to_root(p, Some(opts.root)));
    let resolved_opts = AuditOptions {
        coverage: coverage_resolved.as_deref(),
        runtime_coverage: runtime_coverage_resolved.as_deref(),
        scope: opts.scope.clone(),
        ..*opts
    };
    match execute_audit_for_host(&resolved_opts, type_aware, host_root, head) {
        Ok(mut result) => {
            let _ = record_audit_impact(opts, host_root, gate_marker, &result);
            notes::record_incomplete_comparison(opts, &result);
            let report_exit = print_audit_command_result(opts, &mut result, opts.json_style);
            notes::print_run_notes(opts, &result, head);
            if crate::requests::run_incomplete() {
                return exit_invalid_input();
            }
            if report_exit != ExitCode::SUCCESS {
                return report_exit;
            }
            type_aware_require_exit(&result)
        }
        Err(code) => code,
    }
}

/// The exit code of the `--type-aware-require` gate: the gate failure code
/// when the type-aware analysis is less complete than the run requires.
fn type_aware_require_exit(result: &AuditResult) -> ExitCode {
    ExitCode::from(type_aware_require_code(result.type_aware_meta()))
}

/// The exit code of an advisory audit report, such as the brief. Only the
/// `--type-aware-require` gate fails it.
pub fn type_aware_require_code(meta: Option<&fallow_types::envelope::TypeAwareMeta>) -> u8 {
    crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::TypeAwareRequire,
        type_aware_meta_completeness_failed(meta),
    )
}

/// Print one advisory JSON report that carries the exit code of the run. A
/// report that does not serialize prints nothing, because the brief never
/// fails on it.
///
/// The result says only whether the report rendered, because `--json-file`
/// reads it that way. The caller returns the gate code from
/// [`type_aware_require_exit`].
pub fn emit_advisory_json(
    report: Result<serde_json::Value, serde_json::Error>,
    kind: &str,
    style: crate::json_style::JsonStyle,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> ExitCode {
    report.map_or(ExitCode::SUCCESS, |mut value| {
        value["exit_code"] = type_aware_require_code(type_aware).into();
        crate::report::emit_report_json(value, kind, style)
    })
}

fn type_aware_meta_completeness_failed(
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> bool {
    crate::report::ci::required_type_aware_incomplete(meta)
}

fn print_audit_command_result(
    opts: &AuditOptions<'_>,
    result: &mut AuditResult,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if opts.flags.contains(AuditFlags::WALKTHROUGH_GUIDE) {
        return crate::audit_brief::print_walkthrough_guide_result(result, json_style);
    }
    if opts.flags.contains(AuditFlags::WALKTHROUGH) {
        return crate::audit_brief::print_walkthrough_human_result(
            result,
            opts.root,
            opts.cache_dir,
            opts.mark_viewed,
            opts.flags.contains(AuditFlags::SHOW_CLEARED),
            opts.flags.contains(AuditFlags::QUIET),
            json_style,
        );
    }
    if let Some(path) = opts.walkthrough_file {
        return crate::audit_brief::print_walkthrough_file_result(result, path, json_style);
    }
    if opts.flags.contains(AuditFlags::BRIEF) {
        if matches!(json_style, crate::json_style::JsonStyle::Summary { .. })
            && matches!(result.output, fallow_config::OutputFormat::Human)
        {
            output::print_audit_summary(result);
            return ExitCode::SUCCESS;
        }
        return crate::audit_brief::print_brief_result(
            result,
            result.diff_index.as_ref(),
            opts.flags.contains(AuditFlags::QUIET),
            opts.flags.contains(AuditFlags::EXPLAIN),
            opts.flags.contains(AuditFlags::SHOW_DEPRIORITIZED),
            json_style,
        );
    }
    output::print_audit_report(opts, result, json_style)
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
