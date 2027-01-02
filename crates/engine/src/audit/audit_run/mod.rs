//! The changed-code audit.
//!
//! `fallow audit`, the MCP `audit` tool and [`crate::programmatic::run_audit`] all run an
//! audit through [`run`], so they give the same introduced and inherited split
//! and the same verdict. A surface supplies an [`AuditBackend`]: it runs the
//! three analyses (dead code, duplication, health) and creates the base
//! checkout. This module owns the rest:
//!
//! - the base ref: explicit, then `FALLOW_AUDIT_BASE`, then auto-detection
//!   ([`crate::programmatic::audit_base::resolve_audit_base`]),
//! - the check that lets the head run stand in for the base
//!   ([`can_reuse_current_as_base`]),
//! - rename detection, and the base focus set of changed files plus pre-rename
//!   paths,
//! - the base snapshot: checkout, analysis root, focus remap, dependency scope,
//!   and keys,
//! - the changed `package.json` manifests at head and at base, with the
//!   workspaces that classify them ([`AuditManifestDeltas`]),
//! - the rename remap of base keys, the degraded type-aware comparison, the
//!   clone-group demotion, the verdict, and the introduced flags on the head
//!   findings.

mod base_files;
mod clone_regions;
mod comments;
mod finding_scope;
mod manifests;
mod outcome;
mod own_config;
mod scope;
mod snapshot;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::changed_files::RenamedFile;
use crate::repo_refs::{BaseAnalysisRoot, resolve_base_analysis_root};
use fallow_config::{
    AuditGate, AuditWorsened, ResolvedConfig, RulesConfig, WorkspaceDiagnostic,
    WorkspaceDiagnosticKind,
};
use fallow_output::HealthReport;
use fallow_types::duplication::{CloneGroup, RangeMarkerFinding};
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

pub use crate::audit::audit_moved::take_outside_moves;
pub use base_files::{
    BaseFileReader, BaseRead, BaseReuseOptions, InMemoryBaseFiles, can_reuse_current_as_base,
    can_reuse_current_as_base_with_options, export_names_at_base, inspect_base_files_for_in_memory,
    inspect_base_files_for_in_memory_with_options, is_git_ancestor,
    is_in_memory_base_path_candidate,
};
pub use clone_regions::{CloneChange, CloneRegion, CloneRegions, edits_base_clone};
pub use finding_scope::prefer_unlisted_callers;
use finding_scope::{
    BaseEvidence, ChangeFindings, IgnoredFindings, NarrowedKeys, prefer_changed_unlisted_callers,
    scope_head_findings,
};
pub use manifests::{AuditManifestDeltas, ManifestReadInput};
use outcome::realign_styling_introductions;
pub use outcome::{
    ComparisonOutcome, DupeBase, DupeDemotionDiffSource, RunChange, SharedDiff, VerdictPolicy,
    attribute_clone_regions, clone_group_effective_severity, compare, outcome,
    styling_finding_gates,
};
pub use own_config::{
    OwnConfigKeys, OwnConfigPasses, change_touches_config, own_config_type_aware_compatible,
    own_config_unused_code_keys,
};
use scope::inherited_renamed_files;
pub use scope::{
    BaseCoverageInputs, base_coverage_inputs, base_focus_files, remap_focus_files, renamed_files,
};
pub use snapshot::{AuditKeySnapshot, UnlistedSites, branching_keys};
use snapshot::{
    split_facts_keys, type_aware_attribution_degrade_reason, type_aware_degrade_warning,
};

use crate::audit::audit_keys::{
    AuditComparison, append_compared_findings, clone_compared_findings,
};
use fallow_output::audit_output::{AuditAttribution, AuditSummary, AuditVerdict};

/// The dead-code analysis of one audit side, as the audit reads it.
pub struct DeadCodeView<'a> {
    /// The findings of the whole side. The audit narrows them to the report,
    /// so a surface applies no change scope and no diff to a finding that the
    /// audit compares. Under `--gate all`, a surface can narrow them first.
    pub results: &'a AnalysisResults,
    /// Config that decides the effective severity of each finding.
    pub config: &'a ResolvedConfig,
    /// Root that key paths are relative to.
    pub root: &'a Path,
    /// Type-aware metadata of the pass, when it ran type-aware analysis.
    pub type_aware: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// Dead-code keys before type-aware refinement, when the surface captured
    /// them.
    pub syntactic_keys: Option<&'a FxHashSet<String>>,
    /// Findings of a head side that a baseline or a path scope keeps out of
    /// `results`. The change did not remove them, so the audit does not match
    /// their base findings with other head findings.
    pub hidden: Option<&'a AnalysisResults>,
    /// Keys of the movable findings outside the selected workspaces, collected
    /// before the diff, the type-aware refinement and the baseline. They tell
    /// moved code from copied code, and are never in the report.
    pub other_workspace_moves: Option<&'a FxHashSet<String>>,
    /// Exports-aware public-export keys, when the surface computed them.
    pub public_api: Option<&'a FxHashSet<String>>,
    /// Workspace consumers of each public export, when the surface computed
    /// them (see [`AuditKeySnapshot::public_api_consumers`]).
    pub public_api_consumers: Option<&'a FxHashMap<String, Vec<String>>>,
    /// Signature evidence of each published entry point, when the type-aware
    /// pass asked for it (see [`AuditKeySnapshot::public_api_signatures`]).
    pub public_api_signatures:
        Option<&'a crate::programmatic::public_signature_coverage::PublicSignatureSide>,
    /// Whether the companion failed the batch with the signature query (see
    /// [`AuditKeySnapshot::public_api_signatures_fell_back`]).
    pub public_api_signatures_fell_back: bool,
    /// Keys of the unused code that a base side reports under the config of the
    /// base commit, when the change touched the config (see
    /// [`AuditKeySnapshot::own_config_unused_code`]).
    pub own_config_unused_code: Option<&'a OwnConfigKeys>,
    /// The match and eager closure of each `--critical-entry` selector, when
    /// the surface computed them (see [`AuditKeySnapshot::critical_entries`]).
    pub critical_entries: Option<&'a crate::critical_entries::CriticalEntrySide>,
}

impl DeadCodeView<'_> {
    /// The hidden findings and then the results, in the order that gives equal
    /// findings the same occurrence numbers as the comparison.
    fn with_hidden(&self) -> std::borrow::Cow<'_, AnalysisResults> {
        let Some(hidden) = self.hidden else {
            return std::borrow::Cow::Borrowed(self.results);
        };
        let mut all = clone_compared_findings(hidden);
        append_compared_findings(&mut all, &mut clone_compared_findings(self.results));
        std::borrow::Cow::Owned(all)
    }
}

/// The duplication analysis of one audit side, as the audit reads it.
pub struct DuplicationView<'a> {
    /// Invalid range markers in output order.
    pub range_marker_problems: &'a [RangeMarkerFinding],
    /// Clone groups in output order.
    pub clone_groups: Vec<&'a CloneGroup>,
    /// Clone groups that `duplication.ignoredClones` hid.
    pub ignored_groups: &'a [crate::duplication::IgnoredCloneGroup],
    /// Root that key paths are relative to.
    pub root: &'a Path,
    /// Duplicated share of the analyzed code, in percent.
    pub duplication_percentage: f64,
    /// Duplication percentage above which an introduced group fails the
    /// audit. An absent value disables the gate.
    pub threshold: Option<f64>,
    /// Config whose `introduced-clone-group` rule and `overrides` decide how
    /// a clone group takes part in the verdict.
    pub config: &'a ResolvedConfig,
}

/// The health analysis of one audit side, as the audit reads it.
pub struct HealthView<'a> {
    /// Health report with complexity and styling findings.
    pub report: &'a HealthReport,
    /// Root that key paths are relative to.
    pub root: &'a Path,
    /// Resolved config for diff-risk rules, overrides, and `audit.approvedDependencies`
    /// when the run has no dead-code config. A styling finding carries its own severity.
    pub config: &'a ResolvedConfig,
    /// Branching totals per file, when the surface computed them.
    pub branching: Option<&'a crate::health::BranchingByFile>,
    /// Split facts per file, when the surface computed them.
    pub split_facts: Option<&'a crate::health::SplitFactsByFile>,
}

/// The analyses of one audit side. An analysis the surface did not run is
/// `None`.
#[derive(Default)]
pub struct AuditAnalysesView<'a> {
    /// Dead-code analysis.
    pub dead_code: Option<DeadCodeView<'a>>,
    /// Duplication analysis.
    pub duplication: Option<DuplicationView<'a>>,
    /// Health analysis.
    pub health: Option<HealthView<'a>>,
}

/// The analyses a surface ran for one audit side.
pub trait AuditAnalyses {
    /// A read view of the analyses.
    fn view(&self) -> AuditAnalysesView<'_>;
    /// The dead-code findings, for the dependency scope and the introduced
    /// flags.
    fn dead_code_results_mut(&mut self) -> Option<&mut AnalysisResults>;
    /// The range markers, for the introduced flags.
    fn range_marker_problems_mut(&mut self) -> &mut [RangeMarkerFinding];
    /// The health report, for the introduced flags.
    fn health_report_mut(&mut self) -> Option<&mut HealthReport>;
    /// Named projects used by the base pass. A host whose view carries the
    /// head policy supplies the base run's selection separately.
    fn base_project_paths(&self) -> Vec<PathBuf> {
        self.view()
            .dead_code
            .filter(|side| side.config.type_aware.enabled)
            .map_or_default(|side| {
                side.config
                    .type_aware
                    .projects
                    .iter()
                    .map(PathBuf::from)
                    .collect()
            })
    }

    /// Record the warning of a degraded type-aware comparison on the
    /// type-aware metadata of the run.
    fn record_type_aware_warning(&mut self, warning: &str);
    /// Add a diagnostic of the base comparison to the dead-code diagnostics
    /// of the run.
    fn record_dead_code_diagnostic(&mut self, diagnostic: WorkspaceDiagnostic);
}

/// A checkout of the base commit.
pub trait BaseCheckout {
    /// Root of the checkout.
    fn path(&self) -> &Path;
}

impl BaseCheckout for crate::repo_refs::TemporaryBaseWorktree {
    fn path(&self) -> &Path {
        Self::path(self)
    }
}

/// Outcome of a backend attempt to run HEAD and compute the base snapshot in
/// memory from HEAD's parsed and resolved state.
pub enum InMemoryBaseOutcome<A, K> {
    /// The HEAD run stands in for the base snapshot (`can_reuse_current_as_base`).
    ReusedHead {
        /// Completed HEAD analyses.
        analyses: A,
    },
    /// A cached base snapshot matched the resolved focus set.
    Cached {
        /// Completed HEAD analyses.
        analyses: A,
        /// Renames between base and HEAD.
        renames: Vec<RenamedFile>,
        /// Base focus files (HEAD changed files plus pre-rename paths).
        focus: FxHashSet<PathBuf>,
        /// Loaded base snapshot.
        snapshot: AuditKeySnapshot,
    },
    /// Base snapshot was computed in memory without creating a base worktree.
    Computed {
        /// Completed HEAD analyses.
        analyses: A,
        /// Renames between base and HEAD.
        renames: Vec<RenamedFile>,
        /// Base focus files.
        focus: FxHashSet<PathBuf>,
        /// Optional base cache key for persisting `snapshot`.
        cache_key: Option<K>,
        /// In-memory base snapshot.
        snapshot: AuditKeySnapshot,
    },
    /// Pre-filter accepted the run and HEAD completed, but post-HEAD checks
    /// declined in-memory replay. The caller runs the base worktree pass
    /// without re-running HEAD.
    Fallback {
        /// Completed HEAD analyses.
        analyses: A,
        /// Renames between base and HEAD.
        renames: Vec<RenamedFile>,
        /// Base focus files.
        focus: FxHashSet<PathBuf>,
        /// Optional base cache key resolved during the HEAD pass.
        cache_key: Option<K>,
    },
}

/// Return type of [`AuditBackend::run_head_with_in_memory_base`].
pub type InMemoryBaseResult<A, K, E> = Result<Option<InMemoryBaseOutcome<A, K>>, E>;

/// How one surface runs the analyses of an audit.
pub trait AuditBackend: Sync {
    /// A declared page can change the graph even if no script file changed.
    fn has_changed_markdown_source(&self, _changed: &FxHashSet<PathBuf>) -> bool {
        false
    }

    /// A changed file that a code config imports, reads or matches with
    /// `ctx.fs.glob(...)` can change the resolved config even if it is a
    /// non-behavioral file such as a doc.
    fn has_changed_code_config_glob(&self, _changed: &FxHashSet<PathBuf>) -> bool {
        false
    }

    /// Whether the project has a stylesheet. Without one, a Markdown edit
    /// cannot leave a CSS class unreferenced. The answer can cost a file walk,
    /// so the audit asks only when a Markdown edit decides the base path.
    fn has_stylesheet(&self) -> bool {
        true
    }

    /// The analyses of one side.
    type Analyses: AuditAnalyses + Send;
    /// A checkout of the base commit. The base pass keeps it until the base
    /// analyses complete.
    type Checkout: BaseCheckout + Send;
    /// Key of a cached base snapshot.
    type CacheKey: Send + Sync;
    /// The error of the surface.
    type Error: Send;

    /// Called when the run needs a real base snapshot for best-effort
    /// housekeeping (such as reclaiming stale base caches). Skipped under
    /// `--gate all` and when the head run stands in for the base. May run
    /// concurrently with head or base analyses, after `create_base_checkout`
    /// on an uncached base pass.
    fn prepare(&self) {}

    /// Run the head analyses, scoped to `changed_files`. The dead-code
    /// findings that the audit compares cover the whole project under the
    /// `new-only` gate (see [`DeadCodeView::results`]).
    ///
    /// # Errors
    ///
    /// Returns the surface error when an analysis fails.
    fn run_head(&self, changed_files: &FxHashSet<PathBuf>) -> Result<Self::Analyses, Self::Error>;

    /// Create a checkout of `base_ref`. `base_sha` is the full SHA when a
    /// cache key resolved it.
    ///
    /// # Errors
    ///
    /// Returns the surface error when the checkout cannot be created.
    fn create_base_checkout(
        &self,
        base_ref: &str,
        base_sha: Option<&str>,
    ) -> Result<Self::Checkout, Self::Error>;

    /// Run the base analyses in `base_root`. With `focus`, scope the clone
    /// groups to those files; without it, leave them unscoped. The dead-code
    /// findings always cover the whole base.
    ///
    /// # Errors
    ///
    /// Returns the surface error when an analysis fails.
    fn run_base(
        &self,
        base_root: &Path,
        focus: Option<&FxHashSet<PathBuf>>,
    ) -> Result<Self::Analyses, Self::Error>;

    /// The cache key of the base snapshot for `base_ref` and `focus`, or
    /// `None` when the surface keeps no cache.
    ///
    /// # Errors
    ///
    /// Returns the surface error when the key inputs cannot be read.
    fn base_cache_key(
        &self,
        _base_ref: &str,
        _focus: &FxHashSet<PathBuf>,
    ) -> Result<Option<Self::CacheKey>, Self::Error> {
        Ok(None)
    }

    /// The full base SHA that `key` records.
    fn cached_base_sha<'k>(&self, _key: &'k Self::CacheKey) -> Option<&'k str> {
        None
    }

    /// A cached base snapshot for `key`.
    fn load_cached_base(&self, _key: &Self::CacheKey) -> Option<AuditKeySnapshot> {
        None
    }

    /// Store a fresh base snapshot under `key`.
    fn save_cached_base(&self, _key: &Self::CacheKey, _snapshot: &AuditKeySnapshot) {}

    /// The opt-in shared diff of the run, when one is active.
    fn shared_diff(&self) -> Option<SharedDiff<'_>> {
        None
    }

    /// The opt-in diff that narrows the inherited dead-code findings to the
    /// lines of the change. An introduced finding stays without a line in it.
    fn finding_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.shared_diff().map(|diff| diff.index)
    }

    /// The `workspaces.patterns` of the resolved config. [`run`] asks for
    /// them only when a `package.json` changed.
    fn workspace_patterns(&self) -> Vec<String> {
        Vec::new()
    }

    /// The `ignoreWorkspaces` matcher of the resolved config. [`run`] asks for
    /// it only when a `package.json` changed.
    fn ignore_workspaces(&self) -> fallow_config::IgnoreWorkspacesMatcher {
        fallow_config::IgnoreWorkspacesMatcher::empty()
    }

    /// The workspace selection of the run (`--workspace`,
    /// `--changed-workspaces`) resolved against `workspaces`. `None` selects
    /// every workspace.
    fn workspace_scope(
        &self,
        _workspaces: &[fallow_config::WorkspaceInfo],
        _ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
    ) -> Option<crate::workspace_scope::WorkspaceScope> {
        None
    }

    /// The surface that evaluates a policy change on the head files. `None`
    /// gives an `unknown` record for each changed policy key.
    fn policy_evaluator(
        &self,
    ) -> Option<Box<dyn crate::diff_risk::policy_witness::PolicyEvaluator + '_>> {
        None
    }

    /// Rule severities for the diff-risk scan when known before `run_head`.
    ///
    /// Returning `Some` lets [`run`] overlap the diff-risk scan with `run_head`
    /// whenever no base clone groups are compared. Implementations must return
    /// the same effective rules and overrides that [`AuditAnalyses::view`]
    /// exposes to `diff_risk_of`.
    fn early_diff_risk_rules(&self) -> Option<crate::diff_risk::DiffRiskRules<'_>> {
        None
    }

    /// The config file that the run names explicitly, such as `--config`.
    /// `None` makes the diff-risk scan compare the config file that the
    /// loader finds from the root.
    fn explicit_config_file(&self) -> Option<&Path> {
        None
    }

    /// Trusted scoped approvals for config-locked guardrail weakenings.
    fn config_approvals(&self) -> &[crate::diff_risk::approvals::ScopedConfigApproval] {
        &[]
    }

    /// Attempt to run HEAD and resolve or compute the base snapshot in memory
    /// without creating a base worktree.
    ///
    /// Returns `Ok(None)` immediately when the run is not eligible, in which
    /// case [`run`] executes the standard parallel HEAD + base worktree path.
    ///
    /// # Errors
    ///
    /// Returns the surface error when HEAD or base analysis fails.
    fn run_head_with_in_memory_base(
        &self,
        _input: &AuditRunInput<'_>,
    ) -> InMemoryBaseResult<Self::Analyses, Self::CacheKey, Self::Error> {
        Ok(None)
    }
}

/// Inputs of one audit run.
pub struct AuditRunInput<'a> {
    /// Head analysis root.
    pub root: &'a Path,
    /// Gate mode. `new-only` compares with the base snapshot.
    pub gate: AuditGate,
    /// How a worsened complexity finding affects the verdict.
    pub worsened: AuditWorsened,
    /// Fail the verdict on a counted `warn` finding (`--fail-on-findings`).
    pub fail_on_findings: bool,
    /// Gate complexity findings in test files (`audit.gateTestFiles`).
    pub gate_test_files: bool,
    /// The commit that the run compares with.
    pub base_ref: &'a str,
    /// Cache directory of the run. A changed file inside it never blocks the
    /// reuse of the head run as the base snapshot.
    pub cache_dir: Option<&'a Path>,
    /// Changed files of the run, after any narrowing of the surface.
    pub changed_files: FxHashSet<PathBuf>,
    /// The changed files before a path scope narrowed them, `None` without a
    /// scope. An edit outside the scope can introduce a finding inside it, so
    /// the base side covers all of them.
    pub unscoped_changed_files: Option<FxHashSet<PathBuf>>,
    /// Commits whose findings are inherited in addition to the base, see
    /// [`crate::repo_refs::merged_default_branch_refs`].
    pub inherited_base_refs: &'a [String],
    /// The changes that block the reuse of the head run as the base.
    pub base_reuse: BaseReuseOptions,
}

impl AuditRunInput<'_> {
    /// The changed files that decide what the base side compares.
    fn compared_files(&self) -> &FxHashSet<PathBuf> {
        self.unscoped_changed_files
            .as_ref()
            .unwrap_or(&self.changed_files)
    }
}

/// The base snapshot that attribution compares with.
#[derive(Debug, Default)]
pub struct AuditBase {
    /// The snapshot; `None` under `--gate all`.
    pub snapshot: Option<AuditKeySnapshot>,
    /// `true` when the head keys stand in for the base (no finding can have
    /// changed), so every finding is inherited.
    pub skipped: bool,
    /// Snapshots of the inherited bases, with head paths. Attribution absorbs
    /// them into `snapshot` after the rename remap of the primary base.
    pub inherited: Vec<AuditKeySnapshot>,
}

/// Inputs of [`attribute`].
pub struct AuditAttributionInput<'a> {
    /// Head analysis root.
    pub root: &'a Path,
    /// Gate mode.
    pub gate: AuditGate,
    /// How a worsened complexity finding affects the verdict.
    pub worsened: AuditWorsened,
    /// Fail the verdict on a counted `warn` finding (`--fail-on-findings`).
    pub fail_on_findings: bool,
    /// Gate complexity findings in test files (`audit.gateTestFiles`).
    /// When `false`, each one gets the gate exemption `test-file`.
    pub gate_test_files: bool,
    /// Resolved base ref, for the demotion diff.
    pub base_ref: &'a str,
    /// The base snapshot.
    pub base: AuditBase,
    /// Renames between base and head.
    pub renames: &'a [RenamedFile],
    /// Changed files of the run. A dead-code finding outside them stays only
    /// when the base does not report it.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// The changed files before a path scope narrowed them (see
    /// [`AuditRunInput::unscoped_changed_files`]).
    pub unscoped_changed_files: Option<&'a FxHashSet<PathBuf>>,
    /// The opt-in shared diff of the run.
    pub shared_diff: Option<SharedDiff<'a>>,
    /// The diff that narrows the inherited dead-code findings (see
    /// [`AuditBackend::finding_diff`]).
    pub finding_diff: Option<&'a fallow_output::DiffIndex>,
}

/// Attribution result of one audit run.
#[derive(Debug)]
pub struct AuditOutcome {
    /// Overall verdict.
    pub verdict: AuditVerdict,
    /// `true` when `--fail-on-findings` turned a `warn` verdict into `fail`.
    pub failed_on_warnings: bool,
    /// Per-domain counts.
    pub summary: AuditSummary,
    /// Introduced and inherited counts, and the gate.
    pub attribution: AuditAttribution,
    /// The classification of every head finding.
    pub comparison: AuditComparison,
    /// The base snapshot after the rename remap.
    pub base_snapshot: Option<AuditKeySnapshot>,
    /// `true` when the head keys stood in for the base.
    pub base_snapshot_skipped: bool,
    /// Which diff decided the clone-group demotion; `None` when it did not
    /// run.
    pub dupe_demotion_diff_source: Option<DupeDemotionDiffSource>,
    /// The warning of a degraded type-aware comparison, already recorded on
    /// the head analyses.
    pub type_aware_degrade_warning: Option<String>,
    /// Diff-risk findings. Every one is introduced by the change. Empty until
    /// [`run`] computes them, and in [`attribute`] alone.
    pub diff_risk: fallow_output::DiffRiskReport,
    /// The changed manifests at head and at base. Empty until [`run`] reads
    /// them, and in [`attribute`] alone.
    pub manifests: AuditManifestDeltas,
}

impl AuditOutcome {
    /// Store the diff-risk findings and fold their severity into the verdict:
    /// an `error` finding fails the audit, a `warn` finding turns a pass into
    /// a warn. A diff-risk `error` fails the audit also without
    /// `--fail-on-findings`, so that flag is then not the reason of the fail.
    fn apply_diff_risk(&mut self, report: fallow_output::DiffRiskReport) {
        if report.has_errors() {
            self.verdict = AuditVerdict::Fail;
            self.failed_on_warnings = false;
        } else if !report.is_empty() && self.verdict == AuditVerdict::Pass {
            self.verdict = AuditVerdict::Warn;
        }
        self.diff_risk = report;
    }
}

/// Compare the split facts of the base snapshot with the head run. `None`
/// without a base snapshot, or when the change cleared no complexity finding.
#[must_use]
pub fn cleared_complexity(
    base: Option<&AuditKeySnapshot>,
    head: &crate::health::SplitFactsByFile,
    root: &Path,
) -> Option<fallow_output::ClearedComplexityReport> {
    let base = base.filter(|base| !base.split_facts.is_empty())?;
    let report = fallow_output::ClearedComplexityReport::compare(
        &base.split_facts,
        &split_facts_keys(head, root),
    );
    (!report.functions.is_empty()).then_some(report)
}

/// The base snapshot of the typed audit output. When the head keys stood in
/// for the base, the head keys are the base snapshot, so this keeps them.
pub(crate) fn programmatic_base_snapshot(
    outcome: &AuditOutcome,
) -> Option<fallow_output::runtime_output::AuditProgrammaticKeySnapshot> {
    outcome
        .base_snapshot
        .as_ref()
        .map(AuditKeySnapshot::to_programmatic)
}

/// One completed audit run.
pub struct AuditRun<A> {
    /// Head analyses, with introduced flags on dead-code and health findings
    /// when a base snapshot exists.
    pub analyses: A,
    /// Changed files of the run.
    pub changed_files: FxHashSet<PathBuf>,
    /// Attribution result.
    pub outcome: AuditOutcome,
}

/// Whether the `new-only` gate needs a base pass, because a changed file can
/// change a finding (see [`can_reuse_current_as_base`]).
fn needs_real_base<B: AuditBackend>(backend: &B, input: &AuditRunInput<'_>) -> bool {
    let reuses_head = |options| {
        can_reuse_current_as_base_with_options(
            input.root,
            input.cache_dir,
            input.base_ref,
            input.compared_files(),
            options,
        )
    };
    let compares_markdown = || input.base_reuse.compare_markdown_css && backend.has_stylesheet();
    matches!(input.gate, AuditGate::NewOnly)
        && (!reuses_head(input.base_reuse.without_markdown())
            || (compares_markdown() && !reuses_head(input.base_reuse)))
}

enum ResolvedBasePass<B: AuditBackend> {
    AllGate {
        renames: Vec<RenamedFile>,
        precomputed_diff_risk: Option<Detection>,
    },
    ReusedHead {
        precomputed_diff_risk: Option<Detection>,
    },
    Cached {
        renames: Vec<RenamedFile>,
        focus: FxHashSet<PathBuf>,
        snapshot: AuditKeySnapshot,
    },
    Fresh {
        renames: Vec<RenamedFile>,
        focus: FxHashSet<PathBuf>,
        cache_key: Option<B::CacheKey>,
        snapshot: AuditKeySnapshot,
        checkout: Option<B::Checkout>,
    },
}

/// A diff-risk report with the plan of its policy evaluation.
type Detection = (
    fallow_output::DiffRiskReport,
    Option<crate::diff_risk::policy_witness::PolicyPlan>,
);

fn early_diff_risk<B: AuditBackend>(
    backend: &B,
    input: &AuditRunInput<'_>,
    renames: &[RenamedFile],
) -> Option<Detection> {
    let rules = backend.early_diff_risk_rules()?;
    Some(crate::diff_risk::detect_with_policy(
        &crate::diff_risk::DiffRiskInput {
            root: input.root,
            base_ref: input.base_ref,
            changed_files: &input.changed_files,
            renames,
            rules,
            base_clone_groups: None,
            head_clone_groups: Vec::new(),
            config_file: backend.explicit_config_file(),
            supplied_diff: backend.shared_diff().map(|diff| diff.index),
            config_approvals: backend.config_approvals(),
        },
    ))
}

fn resolve_and_run_base<B: AuditBackend>(
    backend: &B,
    input: &AuditRunInput<'_>,
    changed_page: bool,
) -> Result<ResolvedBasePass<B>, B::Error> {
    if !matches!(input.gate, AuditGate::NewOnly) {
        let renames = renamed_files(input.root, input.base_ref);
        let precomputed_diff_risk = early_diff_risk(backend, input, &renames);
        return Ok(ResolvedBasePass::AllGate {
            renames,
            precomputed_diff_risk,
        });
    }
    let (needs_base, renames) = rayon::join(
        || changed_page || needs_real_base(backend, input),
        || renamed_files(input.root, input.base_ref),
    );
    if !needs_base {
        let precomputed_diff_risk = early_diff_risk(backend, input, &[]);
        return Ok(ResolvedBasePass::ReusedHead {
            precomputed_diff_risk,
        });
    }
    let focus = base_focus_files(input.compared_files(), &renames);
    let cache_key = backend.base_cache_key(input.base_ref, &focus)?;
    if let Some(snapshot) = cache_key
        .as_ref()
        .and_then(|key| backend.load_cached_base(key))
    {
        backend.prepare();
        return Ok(ResolvedBasePass::Cached {
            renames,
            focus,
            snapshot,
        });
    }
    let base_sha = cache_key
        .as_ref()
        .and_then(|key| backend.cached_base_sha(key));
    let (snapshot, checkout) =
        base_snapshot_with_checkout(backend, input.root, input.base_ref, &focus, base_sha, true)?;
    Ok(ResolvedBasePass::Fresh {
        renames,
        focus,
        cache_key,
        snapshot,
        checkout,
    })
}

struct BuiltAuditBase<C> {
    renames: Vec<RenamedFile>,
    base: AuditBase,
    checkout: Option<C>,
    precomputed_diff_risk: Option<Detection>,
}

fn build_audit_base<B: AuditBackend>(
    backend: &B,
    root: &Path,
    inherited_base_refs: &[String],
    analyses: &B::Analyses,
    resolved_base: ResolvedBasePass<B>,
) -> BuiltAuditBase<B::Checkout> {
    match resolved_base {
        ResolvedBasePass::AllGate {
            renames,
            precomputed_diff_risk,
        } => BuiltAuditBase {
            renames,
            base: AuditBase::default(),
            checkout: None,
            precomputed_diff_risk,
        },
        ResolvedBasePass::ReusedHead {
            precomputed_diff_risk,
        } => BuiltAuditBase {
            renames: Vec::new(),
            base: AuditBase {
                snapshot: Some(AuditKeySnapshot::from_view(&analyses.view())),
                skipped: true,
                inherited: Vec::new(),
            },
            checkout: None,
            precomputed_diff_risk,
        },
        ResolvedBasePass::Cached {
            renames,
            focus,
            snapshot,
        } => BuiltAuditBase {
            renames,
            base: AuditBase {
                snapshot: Some(snapshot),
                skipped: false,
                inherited: inherited_snapshots(backend, root, inherited_base_refs, &focus),
            },
            checkout: None,
            precomputed_diff_risk: None,
        },
        ResolvedBasePass::Fresh {
            renames,
            focus,
            cache_key,
            snapshot,
            mut checkout,
        } => {
            if let Some(key) = cache_key.as_ref() {
                backend.save_cached_base(key, &snapshot);
            }
            // Drop the primary checkout before running inherited base passes so
            // they never contend on the same per-repository reusable worktree lock.
            if !inherited_base_refs.is_empty() {
                drop(checkout.take());
            }
            BuiltAuditBase {
                renames,
                base: AuditBase {
                    snapshot: Some(snapshot),
                    skipped: false,
                    inherited: inherited_snapshots(backend, root, inherited_base_refs, &focus),
                },
                checkout,
                precomputed_diff_risk: None,
            }
        }
    }
}

fn resolve_in_memory_base<B: AuditBackend>(
    backend: &B,
    input: &AuditRunInput<'_>,
    outcome: InMemoryBaseOutcome<B::Analyses, B::CacheKey>,
) -> Result<(B::Analyses, ResolvedBasePass<B>), B::Error> {
    match outcome {
        InMemoryBaseOutcome::ReusedHead { analyses } => Ok((
            analyses,
            ResolvedBasePass::ReusedHead {
                precomputed_diff_risk: None,
            },
        )),
        InMemoryBaseOutcome::Cached {
            analyses,
            renames,
            focus,
            snapshot,
        } => Ok((
            analyses,
            ResolvedBasePass::Cached {
                renames,
                focus,
                snapshot,
            },
        )),
        InMemoryBaseOutcome::Computed {
            analyses,
            renames,
            focus,
            cache_key,
            snapshot,
        } => Ok((
            analyses,
            ResolvedBasePass::Fresh {
                renames,
                focus,
                cache_key,
                snapshot,
                checkout: None,
            },
        )),
        InMemoryBaseOutcome::Fallback {
            analyses,
            renames,
            focus,
            cache_key,
        } => {
            let base_sha = cache_key
                .as_ref()
                .and_then(|key| backend.cached_base_sha(key));
            let (snapshot, checkout) = base_snapshot_with_checkout(
                backend,
                input.root,
                input.base_ref,
                &focus,
                base_sha,
                true,
            )?;
            Ok((
                analyses,
                ResolvedBasePass::Fresh {
                    renames,
                    focus,
                    cache_key,
                    snapshot,
                    checkout,
                },
            ))
        }
    }
}

fn run_head_and_base<B: AuditBackend>(
    backend: &B,
    input: &AuditRunInput<'_>,
) -> Result<(B::Analyses, ResolvedBasePass<B>), B::Error> {
    // The in-memory comparison treats Markdown as documentation. A source
    // page needs the imports and clone groups of the actual base revision.
    let changed_page = backend.has_changed_markdown_source(input.compared_files())
        || backend.has_changed_code_config_glob(input.compared_files());
    if matches!(input.gate, AuditGate::NewOnly)
        && !changed_page
        && let Some(in_memory) = backend.run_head_with_in_memory_base(input)?
    {
        return resolve_in_memory_base(backend, input, in_memory);
    }
    let (head, base) = rayon::join(
        || backend.run_head(&input.changed_files),
        || resolve_and_run_base(backend, input, changed_page),
    );
    Ok((head?, base?))
}

/// Run one audit. Returns `None` when the run has no changed files.
///
/// # Errors
///
/// Returns the error of the backend when an analysis or the base checkout
/// fails.
pub fn run<B: AuditBackend>(
    backend: &B,
    input: AuditRunInput<'_>,
) -> Result<Option<AuditRun<B::Analyses>>, B::Error> {
    if input.compared_files().is_empty() {
        return Ok(None);
    }
    let (mut analyses, resolved_base) = run_head_and_base(backend, &input)?;
    let AuditRunInput {
        root,
        gate,
        worsened,
        fail_on_findings,
        gate_test_files,
        base_ref,
        cache_dir: _,
        changed_files,
        unscoped_changed_files,
        inherited_base_refs,
        base_reuse: _,
    } = input;

    // A reused head has no introduced finding. Narrow it before it stands in
    // for the base, so the base keys match the report.
    if matches!(resolved_base, ResolvedBasePass::ReusedHead { .. }) {
        let change = RunChange::new(root, base_ref, backend.shared_diff(), &changed_files);
        narrow_head_findings(&mut analyses, &change, backend.finding_diff(), None);
    }
    let BuiltAuditBase {
        renames,
        base,
        checkout: deferred_checkout,
        precomputed_diff_risk,
    } = build_audit_base(backend, root, inherited_base_refs, &analyses, resolved_base);

    let (manifests, outcome) = rayon::join(
        || {
            drop(deferred_checkout);
            AuditManifestDeltas::read(
                &ManifestReadInput {
                    root,
                    base_ref,
                    changed_files: &changed_files,
                    renames: &renames,
                    shared_diff: backend.shared_diff().map(|diff| diff.index),
                },
                || backend.workspace_patterns(),
                || backend.ignore_workspaces(),
                |workspaces, ignore_workspaces| {
                    backend.workspace_scope(workspaces, ignore_workspaces)
                },
            )
        },
        || {
            let mut outcome = attribute(
                &mut analyses,
                AuditAttributionInput {
                    root,
                    gate,
                    worsened,
                    fail_on_findings,
                    gate_test_files,
                    base_ref,
                    base,
                    renames: &renames,
                    changed_files: &changed_files,
                    unscoped_changed_files: unscoped_changed_files.as_ref(),
                    shared_diff: backend.shared_diff(),
                    finding_diff: backend.finding_diff(),
                },
            );
            let (diff_risk, policy_plan) = precomputed_diff_risk.unwrap_or_else(|| {
                diff_risk_of(
                    &analyses,
                    &outcome,
                    DiffRiskScope {
                        root,
                        base_ref,
                        changed_files: &changed_files,
                        renames: &renames,
                        config_file: backend.explicit_config_file(),
                        supplied_diff: backend.shared_diff().map(|diff| diff.index),
                        config_approvals: backend.config_approvals(),
                    },
                )
            });
            outcome.apply_diff_risk(diff_risk);
            (outcome, policy_plan)
        },
    );
    let (mut outcome, policy_plan) = outcome;
    // The policy passes run after the head pass, so the two never write the
    // same cache directory at the same time.
    if let Some(plan) = policy_plan {
        outcome
            .diff_risk
            .policy_changes
            .extend(crate::diff_risk::policy_witness::evaluate(
                &plan,
                backend.policy_evaluator().as_deref(),
            ));
    }
    outcome.manifests = manifests;
    Ok(Some(AuditRun {
        analyses,
        changed_files,
        outcome,
    }))
}

/// Copy the comparison onto the findings in the health report.
fn annotate_health_report(report: &mut HealthReport, comparison: &AuditComparison) {
    for ((finding, introduced), class) in report
        .findings
        .iter_mut()
        .zip(comparison.health.introduced())
        .zip(&comparison.health_classes)
    {
        finding.introduced = Some(introduced);
        let attribution = class.attribution();
        finding.attribution = Some(attribution);
        finding.audit_budget = class.budget.filter(|_| class.is_worsened());
        finding.worsened_metrics.clone_from(&class.worsened_metrics);
        finding.audit_base = class
            .base
            .filter(|_| attribution == fallow_output::AuditFindingAttribution::Inherited);
    }
    for (finding, introduced) in report
        .styling_findings
        .iter_mut()
        .zip(comparison.styling.introduced())
    {
        finding.internal.introduced = Some(introduced);
    }
    for (row, introduced) in report
        .threshold_findings
        .iter_mut()
        .zip(comparison.invalid_thresholds.introduced())
    {
        row.introduced = Some(introduced);
    }
}

/// Lower the gate severity of the complexity findings that must not fail
/// the verdict: estimated-CRAP-only findings under the `new-only` gate, and
/// test-file findings unless `gate_test_files` is set.
fn lower_complexity_gate_severities<A: AuditAnalyses>(
    analyses: &mut A,
    root: &Path,
    gate: AuditGate,
    gate_test_files: bool,
) {
    let Some(report) = analyses.health_report_mut() else {
        return;
    };
    if matches!(gate, AuditGate::NewOnly) {
        crate::audit::audit_complexity::demote_estimated_crap_gates(&mut report.findings);
    }
    if !gate_test_files {
        crate::audit::audit_complexity::exempt_test_file_gates(&mut report.findings, root);
    }
}

fn record_comparison_warnings(
    analyses: &mut impl AuditAnalyses,
    base: Option<&AuditKeySnapshot>,
    degradation: Option<&str>,
) {
    if let Some(warning) = base.and_then(AuditKeySnapshot::skipped_projects_warning) {
        analyses.record_type_aware_warning(&warning);
    }
    if let Some(warning) = degradation {
        analyses.record_type_aware_warning(warning);
    }
}

/// Compare head analyses with a base snapshot, decide the verdict, and set
/// the introduced flags on the dead-code, complexity and styling findings.
///
/// Under the `new-only` gate, a complexity finding that exceeds only CRAP from
/// estimated coverage gets the gate severity `warn` first, so it does not fail
/// the verdict. Under every gate, a complexity finding in a test file gets the
/// gate severity `warn` and the gate exemption `test-file`, unless
/// `gate_test_files` is set.
///
/// After attribution, unlisted dependency and binary findings rotate the first
/// changed caller to the front of their caller list while keeping every caller
/// in relative order, so CLI, MCP, and programmatic outputs lead with a changed
/// file.
pub fn attribute<A: AuditAnalyses>(
    analyses: &mut A,
    input: AuditAttributionInput<'_>,
) -> AuditOutcome {
    let AuditAttributionInput {
        root,
        gate,
        worsened,
        fail_on_findings,
        gate_test_files,
        base_ref,
        base,
        renames,
        changed_files,
        unscoped_changed_files,
        shared_diff,
        finding_diff,
    } = input;
    let AuditBase {
        snapshot: mut base_snapshot,
        skipped,
        inherited,
    } = base;
    lower_complexity_gate_severities(analyses, root, gate, gate_test_files);
    let mut change = RunChange::new(root, base_ref, shared_diff, changed_files)
        .with_unscoped_files(unscoped_changed_files);
    // The head keys that stand in for a skipped base are head paths already.
    if !skipped && let Some(snapshot) = base_snapshot.as_mut() {
        snapshot.remap_for_renames(renames, root);
        settle_base_snapshot(analyses, snapshot, inherited, &change, finding_diff);
    }
    let degrade_reason = {
        let view = analyses.view();
        type_aware_attribution_degrade_reason(
            base_snapshot.as_ref(),
            view.dead_code
                .as_ref()
                .and_then(|dead_code| dead_code.type_aware),
        )
    };
    let mut narrowed = narrow_head_findings(
        analyses,
        &change,
        finding_diff,
        base_snapshot
            .as_ref()
            .map(|snapshot| (snapshot, degrade_reason.is_some())),
    );
    change.hidden_introduced = std::mem::take(&mut narrowed.hidden_introduced);
    if !skipped && let Some(snapshot) = base_snapshot.as_mut() {
        apply_base_gaps(analyses, snapshot, root);
        snapshot.settle_dead_code(&narrowed);
    }
    let type_aware_degrade_warning = degrade_reason.map(type_aware_degrade_warning);
    record_comparison_warnings(
        analyses,
        base_snapshot.as_ref(),
        type_aware_degrade_warning.as_deref(),
    );

    let (comparison, dupe_demotion_diff_source, result, dead_code_root) = {
        let view = analyses.view();
        let dead_code_root = view.dead_code.as_ref().map(|dc| dc.root.to_path_buf());
        let degraded = degrade_reason.is_some();
        let mut comparison = compare(&view, base_snapshot.as_ref(), degraded, &change);
        comparison.clear_worsened_when_off(worsened);
        let source = attribute_clone_regions(
            &mut comparison,
            &view,
            &change,
            base_snapshot
                .as_ref()
                .map(|snapshot| dupe_base(snapshot, skipped, renames)),
        );
        realign_styling_introductions(&mut comparison, &view, base_snapshot.as_ref(), &change);
        let policy = VerdictPolicy {
            gate,
            worsened,
            fail_on_findings,
        };
        let result = outcome(policy, &view, &comparison, base_snapshot.is_some());
        (comparison, source, result, dead_code_root)
    };

    if base_snapshot.is_some() {
        annotate_introductions(analyses, &comparison);
    }
    if let Some(results) = analyses.dead_code_results_mut() {
        prefer_changed_unlisted_callers(
            results,
            dead_code_root.as_deref().unwrap_or(root),
            changed_files,
        );
    }

    AuditOutcome {
        verdict: result.verdict,
        failed_on_warnings: result.failed_on_warnings,
        summary: result.summary,
        attribution: result.attribution,
        comparison,
        base_snapshot,
        base_snapshot_skipped: skipped,
        dupe_demotion_diff_source,
        type_aware_degrade_warning,
        diff_risk: fallow_output::DiffRiskReport::default(),
        manifests: AuditManifestDeltas::default(),
    }
}

/// The clone groups of the base. A skipped base reuses the head keys, so each
/// group matches by key.
fn dupe_base<'a>(
    snapshot: &'a AuditKeySnapshot,
    skipped: bool,
    renames: &'a [RenamedFile],
) -> DupeBase<'a> {
    let (groups, accepted) = if skipped {
        (&[][..], &[][..])
    } else {
        (
            snapshot.dupe_groups.as_slice(),
            snapshot.accepted_dupe_groups.as_slice(),
        )
    };
    DupeBase {
        keys: &snapshot.duplication,
        groups,
        accepted,
        renames,
    }
}

/// Settle each base with the config of its own commit, add the inherited
/// commits, and forget the unlisted packages and binaries that got a new
/// caller. Every snapshot must already use head paths.
fn settle_base_snapshot<A: AuditAnalyses>(
    analyses: &A,
    snapshot: &mut AuditKeySnapshot,
    inherited: Vec<AuditKeySnapshot>,
    change: &RunChange<'_>,
    diff: Option<&fallow_output::DiffIndex>,
) {
    let view = analyses.view();
    let dead_code = view.dead_code.as_ref();
    if let Some(dead_code) = dead_code {
        snapshot.settle_own_config(dead_code);
    }
    for mut inherited in inherited {
        if let Some(dead_code) = dead_code {
            inherited.settle_own_config(dead_code);
        }
        snapshot.absorb_inherited(inherited);
    }
    if let Some(dead_code) = dead_code {
        let scope = ChangeFindings::new(
            dead_code.root,
            change.changed_files,
            diff.map(|diff| (diff, change.root)),
            IgnoredFindings::of(dead_code.config),
        );
        snapshot.forget_new_unlisted_sites(
            dead_code,
            change.all_changed_files(),
            (change.changed_files, &scope),
        );
    }
}

/// Narrow the head dead-code findings to the report of the audit (see
/// [`scope_head_findings`]).
///
/// `base` is the base snapshot, and whether the comparison is degraded to
/// syntactic keys.
fn narrow_head_findings<A: AuditAnalyses>(
    analyses: &mut A,
    run_change: &RunChange<'_>,
    diff: Option<&fallow_output::DiffIndex>,
    base: Option<(&AuditKeySnapshot, bool)>,
) -> NarrowedKeys {
    let (dead_code_root, ignored, hidden, base, base_suppression_lines) = {
        let view = analyses.view();
        let Some(dead_code) = view.dead_code.as_ref() else {
            return NarrowedKeys::default();
        };
        let suppression_lines = base.and_then(|(snapshot, _)| {
            (!snapshot.suppression_lines.is_empty()).then_some(&snapshot.suppression_lines)
        });
        (
            dead_code.root.to_path_buf(),
            IgnoredFindings::of(dead_code.config),
            dead_code.hidden.cloned(),
            base.map(|(snapshot, syntactic)| {
                let head_syntactic = dead_code.syntactic_keys.filter(|_| syntactic).cloned();
                BaseEvidence::new(snapshot, syntactic, head_syntactic)
            }),
            suppression_lines,
        )
    };
    let Some(results) = analyses.dead_code_results_mut() else {
        return NarrowedKeys::default();
    };
    let change = ChangeFindings::new(
        &dead_code_root,
        run_change.changed_files,
        diff.map(|diff| (diff, run_change.root)),
        ignored,
    );
    let on_added_line = |path: &str, line: u32| {
        run_change.full_diff().is_some_and(|diff| {
            diff.key_for(&dead_code_root.join(path), run_change.root)
                .is_some_and(|key| diff.line_is_added(&key, u64::from(line)))
        })
    };
    let touched_paths: FxHashSet<String> = if base_suppression_lines.is_some() {
        run_change
            .all_changed_files()
            .iter()
            .map(|path| crate::module_graph::relative_key_path(path, &dead_code_root))
            .collect()
    } else {
        FxHashSet::default()
    };
    let order = crate::audit::audit_keys::EqualFindingOrder {
        on_added_line: &on_added_line,
        touched_paths: &touched_paths,
        base_suppression_lines,
    };
    scope_head_findings(
        results,
        hidden.as_ref(),
        &dead_code_root,
        &change,
        base.as_ref(),
        &order,
    )
}

/// Treat the head findings that the base could not check as inherited.
/// Records one diagnostic for each tsconfig that did not load at the base and
/// that affects a head finding.
fn apply_base_gaps<A: AuditAnalyses>(
    analyses: &mut A,
    snapshot: &mut AuditKeySnapshot,
    root: &Path,
) {
    let unchecked = {
        let view = analyses.view();
        let Some(dead_code) = view.dead_code.as_ref() else {
            return;
        };
        snapshot.inherit_unprovable_dead_code(dead_code);
        snapshot.inherit_assumed_used_types(dead_code)
    };
    for (config, finding_count) in unchecked {
        let kind = WorkspaceDiagnosticKind::AuditBaseTsconfigUnresolved { finding_count };
        analyses.record_dead_code_diagnostic(
            WorkspaceDiagnostic::new(root, root.join(config), kind).into_root_relative(root),
        );
    }
}

/// Copy the comparison onto the findings before the surfaces render them.
fn annotate_introductions<A: AuditAnalyses>(analyses: &mut A, comparison: &AuditComparison) {
    if let Some(results) = analyses.dead_code_results_mut() {
        comparison.dead_code.annotate_results(results);
    }
    if let Some(report) = analyses.health_report_mut() {
        annotate_health_report(report, comparison);
    }
    for (row, introduced) in analyses
        .range_marker_problems_mut()
        .iter_mut()
        .zip(comparison.invalid_markers.introduced())
    {
        row.introduced = Some(introduced);
    }
}

/// Run the diff-risk rules over the changed files of one audit.
fn diff_risk_of<A: AuditAnalyses>(
    analyses: &A,
    outcome: &AuditOutcome,
    scope: DiffRiskScope<'_>,
) -> Detection {
    let DiffRiskScope {
        root,
        base_ref,
        changed_files,
        renames,
        config_file,
        supplied_diff,
        config_approvals,
    } = scope;
    let view = analyses.view();
    let default_rules = RulesConfig::default();
    let rules = if let Some(dead_code) = view.dead_code.as_ref() {
        crate::diff_risk::DiffRiskRules::Config(dead_code.config)
    } else if let Some(health) = view.health.as_ref() {
        crate::diff_risk::DiffRiskRules::Config(health.config)
    } else if let Some(duplication) = view.duplication.as_ref() {
        crate::diff_risk::DiffRiskRules::Config(duplication.config)
    } else {
        crate::diff_risk::DiffRiskRules::Rules(&default_rules)
    };
    let head_clone_groups = view.duplication.as_ref().map_or_default(|duplication| {
        duplication
            .clone_groups
            .iter()
            .map(|group| crate::diff_risk::clone_spans(group, duplication.root))
            .collect()
    });
    // A skipped base pass reuses the head keys, so no clone copy can differ.
    let base_clone_groups = if outcome.base_snapshot_skipped || view.duplication.is_none() {
        None
    } else {
        outcome
            .base_snapshot
            .as_ref()
            .map(|snapshot| snapshot.dupe_groups.as_slice())
    };
    crate::diff_risk::detect_with_policy(&crate::diff_risk::DiffRiskInput {
        root,
        base_ref,
        changed_files,
        renames,
        rules,
        base_clone_groups,
        head_clone_groups,
        config_file,
        supplied_diff,
        config_approvals,
    })
}

/// The change that [`diff_risk_of`] scans.
#[derive(Clone, Copy)]
struct DiffRiskScope<'a> {
    root: &'a Path,
    base_ref: &'a str,
    changed_files: &'a FxHashSet<PathBuf>,
    renames: &'a [RenamedFile],
    config_file: Option<&'a Path>,
    supplied_diff: Option<&'a fallow_output::DiffIndex>,
    config_approvals: &'a [crate::diff_risk::approvals::ScopedConfigApproval],
}

/// Take the snapshot of each inherited base, with its keys on head paths.
///
/// An inherited base only lowers the introduced count, so a base that fails
/// (no worktree, a failed analysis) is left out. The audit then keeps the
/// stricter comparison with the primary base.
fn inherited_snapshots<B: AuditBackend>(
    backend: &B,
    root: &Path,
    refs: &[String],
    focus: &FxHashSet<PathBuf>,
) -> Vec<AuditKeySnapshot> {
    refs.iter()
        .filter_map(|inherited_ref| inherited_snapshot(backend, root, inherited_ref, focus).ok())
        .collect()
}

fn inherited_snapshot<B: AuditBackend>(
    backend: &B,
    root: &Path,
    inherited_ref: &str,
    focus: &FxHashSet<PathBuf>,
) -> Result<AuditKeySnapshot, B::Error> {
    let renames = inherited_renamed_files(root, inherited_ref);
    let inherited_focus = base_focus_files(focus, &renames);
    let cache_key = backend.base_cache_key(inherited_ref, &inherited_focus)?;
    if let Some(mut cached) = cache_key
        .as_ref()
        .and_then(|key| backend.load_cached_base(key))
    {
        cached.remap_for_renames(&renames, root);
        return Ok(cached);
    }
    let base_sha = cache_key
        .as_ref()
        .and_then(|key| backend.cached_base_sha(key));
    let mut snapshot = base_snapshot(backend, root, inherited_ref, &inherited_focus, base_sha)?;
    if let Some(key) = cache_key.as_ref() {
        backend.save_cached_base(key, &snapshot);
    }
    snapshot.remap_for_renames(&renames, root);
    Ok(snapshot)
}

/// Analyze the base checkout and take its attribution keys.
fn base_snapshot<B: AuditBackend>(
    backend: &B,
    root: &Path,
    base_ref: &str,
    focus: &FxHashSet<PathBuf>,
    base_sha: Option<&str>,
) -> Result<AuditKeySnapshot, B::Error> {
    let (snapshot, checkout) =
        base_snapshot_with_checkout(backend, root, base_ref, focus, base_sha, false)?;
    drop(checkout);
    Ok(snapshot)
}

fn base_snapshot_with_checkout<B: AuditBackend>(
    backend: &B,
    root: &Path,
    base_ref: &str,
    focus: &FxHashSet<PathBuf>,
    base_sha: Option<&str>,
    run_prepare: bool,
) -> Result<(AuditKeySnapshot, Option<B::Checkout>), B::Error> {
    let checkout = backend.create_base_checkout(base_ref, base_sha)?;
    let base_root = match resolve_base_analysis_root(root, checkout.path()) {
        // The canonical spelling: an analysis session canonicalizes its root,
        // so a focus set spelled through a symbolic link (the macOS temporary
        // directory) would match no finding and empty the base snapshot.
        BaseAnalysisRoot::Present(base_root) => {
            dunce::canonicalize(&base_root).unwrap_or(base_root)
        }
        // A root that the base commit does not contain (a package added on
        // the branch) has an empty base snapshot, so every finding under it
        // is introduced.
        BaseAnalysisRoot::NewInHead(_) => {
            if run_prepare {
                backend.prepare();
            }
            return Ok((AuditKeySnapshot::default(), Some(checkout)));
        }
    };
    let base_focus = remap_focus_files(focus, root, &base_root);
    let base_res = if run_prepare {
        let ((), base_res) = rayon::join(
            || backend.prepare(),
            || backend.run_base(&base_root, base_focus.as_ref()),
        );
        base_res
    } else {
        backend.run_base(&base_root, base_focus.as_ref())
    };
    let base = base_res?;
    let mut snapshot = AuditKeySnapshot::from_base_view(&base.view(), base_focus.as_ref());
    snapshot.skipped_projects = base
        .base_project_paths()
        .into_iter()
        .filter(|path| !base_root.join(path).exists())
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    snapshot.skipped_projects.sort();
    snapshot.skipped_projects.dedup();
    Ok((snapshot, Some(checkout)))
}
