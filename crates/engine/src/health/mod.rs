//! Command-neutral health execution options and runners.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fallow_config::{EmailMode, WorkspaceInfo};
use fallow_output::{
    DiffIndex, EffortEstimate, FindingSeverity, GroupByMode, RuntimeCoverageReport,
};
use fallow_types::output_format::OutputFormat;
use fallow_types::path_util::is_absolute_path_any_platform;
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::module_graph::RetainedModuleGraph;
use crate::results::DeadCodeAnalysisArtifacts;

mod actions;
mod analysis_data;
mod assembly;
mod baseline_io;
pub(crate) mod branching;
mod split_facts;
pub use branching::BranchingByFile;
use branching::branching_by_file;
pub use split_facts::SplitFactsByFile;
use split_facts::split_facts_by_file;
mod change_coupling_section;
mod churn_file;
mod component_rollup;
mod contributor;
mod core_pipeline;
mod coverage_gaps;
pub mod coverage_input;
mod coverage_intelligence;
mod coverage_settings;
#[cfg(feature = "coverage")]
pub mod coverage_v8;
#[cfg(not(feature = "coverage"))]
#[path = "coverage_v8/probe.rs"]
mod coverage_v8;
mod css_analytics;
mod cycle_files;
mod cyclomatic_policy;
mod derived_sections;
pub(crate) mod diagnostics;
mod execute;
mod file_lines;
mod file_scores;
mod filters;
mod finding_sort;
mod findings;
mod findings_pipeline;
mod framework_health;
mod grouping;
mod mocked_seams;
pub use grouping::validate_group_filter;
mod health_error;
mod hotspots;
pub(crate) mod ignore;
mod inline;
pub use inline::{InlineComplexity, inline_complexity};
mod dependency_classes;
mod large_functions;
mod output_build;
pub mod ownership;
mod package_json;
mod pipeline;
mod react_hooks;
mod result;
mod runner;
mod runtime_filter;
mod runtime_sections;
mod scope;
/// File health scoring: maintainability index, CRAP risk, triage concern
/// classification, and Istanbul coverage ingestion.
pub mod scoring;
mod shallow_directories;
pub mod styling_score;
mod subset_filter;
mod tailwind_theme;
mod targets;
mod test_reach;
mod threshold_overrides;
mod timings;
mod vital_data;
mod vital_signs_scope;

pub use crate::results::{HealthAnalysisResult, HealthFindingsGate};
pub use churn_file::validate_health_churn_file;
pub use css_analytics::{
    AuditCssDeltaSlot, AuditCssDeltaState, HealthDeltaMode, StylingAnalysisArtifacts,
};
use derived_sections::{
    HealthDerivedSectionInput, HealthDerivedSections, prepare_health_derived_sections,
};
use execute::HealthOptions;
pub(crate) use execute::execute_health_inner_with_delta;
use file_scores::{
    FileScoresAndChurnInput, compute_file_scores_and_churn, health_file_scores_slice,
    print_slow_churn_note,
};
use finding_sort::sort_findings;
pub use health_error::HealthError;
pub use hotspots::{
    TargetChurnEvidence, TargetChurnOptions, TargetChurnOutcome, analyze_target_churn,
};
pub use pipeline::{HealthPipelineInputs, HealthScopeInputs};
pub(crate) use runner::{
    SessionHealthInputs, prepare_uncached_health,
    run_ungrouped_health_with_session_artifacts_and_provider,
};
pub use runner::{
    UngroupedHealthSession, run_ungrouped_health_with_session,
    run_ungrouped_health_with_session_artifacts,
};
pub use test_reach::TestReachGraph;
use vital_data::{HealthVitalData, HealthVitalDataInput, prepare_health_vital_data};
use vital_signs_scope::{
    VitalSignsAndCountsInput, apply_duplication_metrics, compute_vital_signs_and_counts,
};

pub(crate) fn build_styling_analysis_artifacts(
    files: &[crate::discover::DiscoveredFile],
    modules: &[crate::source::ModuleInfo],
    config: &fallow_config::ResolvedConfig,
) -> StylingAnalysisArtifacts {
    css_analytics::build_styling_analysis_artifacts(files, modules, config)
}

/// Dead-code result sets forwarded into health from a combined or audit run.
#[derive(Clone, Copy)]
pub struct SharedDeadCodeResults<'a> {
    /// Pre-filter findings used for health metrics and scores.
    pub health: &'a AnalysisResults,
    /// Filtered report findings used for `css-dead-surface` style-export findings.
    pub report: &'a AnalysisResults,
}

/// Build health shared parse data from retained dead-code artifacts.
#[must_use]
pub fn shared_parse_data_from_artifacts(
    results: SharedDeadCodeResults<'_>,
    graph: Option<RetainedModuleGraph>,
    modules: Option<Arc<[crate::source::ModuleInfo]>>,
    files: Option<Vec<crate::discover::DiscoveredFile>>,
    workspaces: Vec<WorkspaceInfo>,
    script_used_packages: impl IntoIterator<Item = String>,
) -> Option<HealthSharedParseData> {
    let (Some(modules), Some(files)) = (modules, files) else {
        return None;
    };
    let script_used_packages: FxHashSet<String> = script_used_packages.into_iter().collect();
    // The vital signs and file scores measure the code, not the report, so
    // they count the findings that the cascade filter hid. Standalone
    // `health` runs no rule pass and sees the same set.
    let mut metrics_results = results.health.clone();
    metrics_results.restore_cascade_findings();
    let analysis_output = graph.map(|graph| DeadCodeAnalysisArtifacts {
        results: metrics_results,
        timings: None,
        graph: Some(graph),
        modules: None,
        files: None,
        script_used_packages: script_used_packages.clone(),
        trace_provenance: crate::trace::TraceProvenance::default(),
        file_hashes: FxHashMap::default(),
    });
    Some(HealthSharedParseData {
        files,
        modules,
        dead_code_results: Some(results.report.clone()),
        workspaces,
        analysis_output,
    })
}

/// Return true when health sections will need dead-code analysis artifacts.
///
/// Callers that already have a session and parsed modules can precompute these
/// artifacts once, then pass them into [`HealthPipelineInputs`] to avoid a
/// second graph and dead-code analysis inside the health pipeline.
#[must_use]
pub(crate) fn should_precompute_dead_code_analysis(
    options: &HealthExecutionOptions<'_>,
    config: &fallow_config::ResolvedConfig,
) -> bool {
    let max_crap = options
        .thresholds
        .max_crap
        .unwrap_or(config.health.max_crap);
    options.flags.contains(HealthExecutionFlags::FILE_SCORES)
        || options.flags.contains(HealthExecutionFlags::COVERAGE_GAPS)
        || options
            .flags
            .contains(HealthExecutionFlags::SHALLOW_DIRECTORIES)
        || options
            .flags
            .contains(HealthExecutionFlags::CONFIG_ACTIVATES_COVERAGE_GAPS)
        || options.flags.contains(HealthExecutionFlags::HOTSPOTS)
        || options.flags.contains(HealthExecutionFlags::TARGETS)
        || options.flags.contains(HealthExecutionFlags::FORCE_FULL)
        || max_crap > 0.0
        || options.runtime_coverage.is_some()
}

/// Command-neutral grouping resolver contract for `--group-by` health output.
///
/// The CLI owns the concrete resolver (CODEOWNERS parsing, package discovery);
/// the engine grouping pass only needs the mode label and the group of a path,
/// so it stays generic over the resolver instead of depending on the CLI type.
pub trait HealthGroupResolver {
    /// Stable label for the active grouping mode (`owner` / `directory` / ...).
    fn mode_label(&self) -> &'static str;
    /// Resolve a repo-relative path to its group.
    fn group_of<'a>(&'a self, rel_path: &'a Path) -> PathGroup<'a>;
}

/// Group of one path, borrowed from the resolver or from the path.
#[derive(Debug, Clone, Copy)]
pub struct PathGroup<'a> {
    /// Group key, as the JSON `key` field shows it.
    pub key: &'a str,
    /// Default owners of the section. `Some` only in section mode, for a
    /// path that an owning rule matches.
    pub section_owners: Option<&'a [String]>,
}

/// Placeholder grouping resolver for runs without `--group-by` (the programmatic
/// API path). Constructed only as `None`, so its methods are never invoked.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::empty_enums,
    reason = "NoGroupResolver must be uninhabited so that no code can construct it"
)]
pub enum NoGroupResolver {}

#[expect(
    clippy::uninhabited_references,
    reason = "NoGroupResolver is uninhabited; these methods are unreachable and exist only to satisfy the trait bound for the group-less programmatic path"
)]
impl HealthGroupResolver for NoGroupResolver {
    fn mode_label(&self) -> &'static str {
        match *self {}
    }
    fn group_of<'a>(&'a self, _rel_path: &'a Path) -> PathGroup<'a> {
        match *self {}
    }
}

pub mod runtime_inventory;
pub use fallow_output::runtime_coverage_wire::RuntimeCoverageFailure;

/// Joins an owned static inventory to a runtime capture.
pub trait RuntimeCoverageProvider: Sync {
    /// Return the report or a diagnostic for the host to render once.
    fn analyze(
        &self,
        request: &fallow_output::runtime_coverage_wire::RuntimeCoverageRequest,
    ) -> Result<RuntimeCoverageReport, RuntimeCoverageFailure>;
}

/// CLI-supplied callbacks the command-neutral health pipeline needs.
///
/// The pipeline itself stays cli-free; these are the seams the CLI threads in.
pub struct HealthSeams<'a> {
    /// Runs the runtime coverage sidecar (only when runtime coverage is set).
    pub runtime_coverage_provider: Option<&'a dyn RuntimeCoverageProvider>,
    /// Records module-graph structure facts (graph node count, edge count) into
    /// the CLI's process-global telemetry sinks. Best-effort; the engine never
    /// owns telemetry state.
    pub note_graph_structure: &'a dyn Fn(usize, usize),
}

/// Command-neutral sort criteria for health complexity findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthSort {
    /// Worst first: exceeded-threshold class, then severity, CRAP presence,
    /// and raw complexity metrics as tie-breakers.
    Severity,
    /// Descending cyclomatic complexity.
    Cyclomatic,
    /// Descending cognitive complexity.
    Cognitive,
    /// Descending function line count.
    Lines,
}

/// Command-neutral threshold overrides for health complexity findings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HealthThresholdOverrides {
    /// Overrides the configured maximum cyclomatic complexity threshold.
    pub max_cyclomatic: Option<u16>,
    /// Overrides the configured maximum cognitive complexity threshold.
    pub max_cognitive: Option<u16>,
    /// Maximum CRAP score threshold. Functions meeting or exceeding this score
    /// are reported as complexity findings.
    pub max_crap: Option<f64>,
    /// Overrides the configured file-length ceiling (`health.maxFileLines`)
    /// in physical lines. `0` turns the check off.
    pub max_file_lines: Option<u32>,
}

/// Where a run reads which coverage evidence can raise a CRAP finding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CrapCoverageChoice {
    /// `health.crapCoverage`.
    #[default]
    Config,
    /// The `--crap-coverage` option.
    Option(fallow_config::CrapCoverage),
    /// `fallow audit` always uses the estimate, because its base pass loads a
    /// relocated map that matches fewer functions. No option or config key
    /// changes this, so a health baseline with either value applies.
    Audit,
}

impl CrapCoverageChoice {
    /// The evidence that this run uses with `config` as `health.crapCoverage`.
    #[must_use]
    pub const fn resolve(self, config: fallow_config::CrapCoverage) -> fallow_config::CrapCoverage {
        match self {
            Self::Config => config,
            Self::Option(coverage) => coverage,
            Self::Audit => fallow_config::CrapCoverage::Estimate,
        }
    }
}

/// Command-neutral Istanbul coverage inputs for health CRAP scoring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HealthCoverageInputs<'a> {
    /// Path to an Istanbul `coverage-final.json` used for CRAP scoring.
    pub coverage: Option<&'a Path>,
    /// Absolute coverage-path prefix to strip before rebasing files onto the
    /// project root.
    pub coverage_root: Option<&'a Path>,
    /// The coverage map was recorded against a different checkout of this
    /// project (the audit base-worktree pass), so function line numbers may
    /// have drifted arbitrarily. Enables the distance-free unambiguous-name
    /// match in the Istanbul lookup; keep `false` for same-checkout coverage,
    /// where the bounded fuzz protects against stale data (#2347).
    pub coverage_relocated: bool,
    /// Which coverage evidence can raise a CRAP finding.
    pub crap_coverage: CrapCoverageChoice,
}

/// Validate that a coverage-data root is absolute under Unix or Windows path
/// conventions.
///
/// Istanbul coverage paths often come from a Linux CI runner even when fallow
/// is invoked on another host, so POSIX-rooted paths and Windows drive paths
/// are both accepted on every platform.
pub fn validate_coverage_root_absolute(coverage_root: Option<&Path>) -> Result<(), String> {
    if let Some(path) = coverage_root
        && !is_absolute_path_any_platform(path)
    {
        return Err(format!(
            "--coverage-root expects an absolute path prefix from the coverage data, got '{}'. Use the checkout prefix from the machine that generated coverage, for example '/home/runner/work/myapp'.",
            path.display()
        ));
    }
    Ok(())
}

fallow_types::flag_set! {
    /// Flags for [`HealthGateOptions`].
    pub struct HealthGateFlags {
        /// Render the score and findings but never fail CI on a health gate.
        REPORT_ONLY,
        /// Fail the run when a loaded `--baseline` has entries that match nothing.
        FAIL_ON_STALE_BASELINE,
        /// Fail the run when a source file did not parse cleanly (the
        /// `parse-error` gate). Set from `--fail-on-parse-error`; the CLI adds the
        /// `failOnParseError` config key before the gate is evaluated.
        FAIL_ON_PARSE_ERROR,
        /// Raise every `warn` complexity finding to `error`, for
        /// `--fail-on-findings`. Dead-code `warn` findings are raised the same way,
        /// so every finding of such a run fails it.
        FAIL_ON_FINDINGS,
        /// Fail the run when the coverage map does not match a function whose
        /// estimated CRAP score reaches the threshold, or when no map is loaded.
        /// The CLI sets it from `--fail-on-unmatched-coverage` or
        /// `health.failOnUnmatchedCoverage`.
        FAIL_ON_UNMATCHED_COVERAGE,
    }
}

/// Command-neutral health exit gate options.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HealthGateOptions {
    /// Fail the run when the health score (0-100) falls below this value.
    pub min_score: Option<f64>,
    /// Fail the run when any finding at or above this severity exists.
    pub min_severity: Option<FindingSeverity>,
    /// Flags for this request.
    pub flags: HealthGateFlags,
    /// The `stale-threshold-override` gate. `None` leaves the choice to the
    /// `health.failOnStaleThresholdOverride` config key; the CLI resolves the
    /// key into this field before the gate is evaluated.
    pub stale_threshold_override: Option<fallow_config::FailOnStaleThresholdOverride>,
}

impl HealthGateOptions {
    /// The level of the `stale-threshold-override` gate: the flag value when
    /// a flag set one, else the `health.failOnStaleThresholdOverride` key.
    /// `None` when the gate is off.
    #[must_use]
    fn stale_threshold_override_level(
        &self,
        health: &fallow_config::HealthConfig,
    ) -> Option<fallow_config::StaleThresholdOverrideLevel> {
        self.stale_threshold_override
            .or(health.fail_on_stale_threshold_override)
            .and_then(fallow_config::FailOnStaleThresholdOverride::level)
    }
}

fallow_types::flag_set! {
    /// Flags for [`HealthSectionOptions`].
    pub(crate) struct HealthSectionFlags {
        /// The complexity findings section was requested.
        COMPLEXITY,
        /// The per-file score section was requested.
        FILE_SCORES,
        /// The coverage-gap section was requested.
        COVERAGE_GAPS,
        /// The churn hotspot section was requested.
        HOTSPOTS,
        /// Report shallow directories.
        SHALLOW_DIRECTORIES,
        /// The refactoring targets section was requested.
        TARGETS,
        /// CSS / styling health was requested.
        CSS,
        /// The overall health score was requested.
        SCORE,
        /// A score gate is active; implies the score section.
        SCORE_GATE,
        /// A snapshot write was requested; forces full hidden inputs.
        SNAPSHOT_REQUESTED,
        /// Trend output was requested; implies score and hotspot inputs.
        TREND,
    }
}

/// Input for deriving effective health sections from command-neutral flags.
#[derive(Debug, Clone)]
pub struct HealthSectionOptions {
    /// Requested output format; `Badge` implies the score section.
    pub output: fallow_types::output_format::OutputFormat,
    /// Flags for this request.
    pub(crate) flags: HealthSectionFlags,
}

fallow_types::flag_set! {
    /// Derived section selection for health runs.
    pub struct DerivedHealthSections {
        /// True when at least one section was explicitly requested; a request with
        /// no explicit sections defaults to the full section set.
        ANY_SECTION,
        /// Render the complexity findings section.
        COMPLEXITY,
        /// Render the per-file health scores section.
        FILE_SCORES,
        /// Render the static coverage gaps section.
        COVERAGE_GAPS,
        /// Render the shallow directories section.
        SHALLOW_DIRECTORIES,
        /// Render the churn-based hotspots section.
        HOTSPOTS,
        /// Render the refactoring targets section.
        TARGETS,
        /// Render the CSS / styling analytics section.
        CSS,
        /// Compute and render the overall health score.
        SCORE,
        /// Analyze the full project even when only a subset of sections was
        /// requested, because scores and snapshots need complete data.
        FORCE_FULL,
        /// True when the score is the only requested surface, so output can skip
        /// section rendering entirely.
        SCORE_ONLY_OUTPUT,
    }
}

impl DerivedHealthSections {
    /// No section, no score and no full run.
    pub const NONE: Self = DerivedHealthSections::empty();
}

fallow_types::flag_set! {
    /// Flags for [`HealthRunOptionsInput`].
    pub struct HealthRunOptionsInputFlags {
        /// Explicit request for the complexity findings section.
        COMPLEXITY,
        /// Explicit request for the per-file health scores section.
        FILE_SCORES,
        /// Explicit request for the static coverage gaps section.
        COVERAGE_GAPS,
        /// Explicit request for the shallow directories section.
        SHALLOW_DIRECTORIES,
        /// Explicit request for the churn-based hotspots section.
        HOTSPOTS,
        /// Attribute hotspots to owners (implies the hotspots section data).
        OWNERSHIP,
        /// Explicit request for the refactoring targets section.
        TARGETS,
        /// Explicit request for the CSS / styling analytics section.
        CSS,
        /// Explicit request for the overall health score.
        SCORE,
        /// True when the run should persist a health snapshot (forces a full run).
        SNAPSHOT_REQUESTED,
        /// Explicit request for the score trend section (implies score).
        TREND,
    }
}

/// Command-neutral inputs used to normalize a health run before it reaches a
/// concrete runner.
#[derive(Debug, Clone)]
pub struct HealthRunOptionsInput<'a> {
    /// Output format; badge output implies the score section.
    pub output: OutputFormat,
    /// Complexity threshold overrides on top of the resolved config.
    pub thresholds: HealthThresholdOverrides,
    /// Cap on rendered findings per section.
    pub top: Option<usize>,
    /// Sort criteria for complexity findings.
    pub sort: HealthSort,
    /// Flags for this request.
    pub flags: HealthRunOptionsInputFlags,
    /// How owner identities are rendered (names or emails).
    pub ownership_emails: Option<EmailMode>,
    /// Effort estimation mode; requesting it also enables the targets section.
    pub effort: Option<EffortEstimate>,
    /// Exit gate thresholds; a score gate implies the score section.
    pub gates: HealthGateOptions,
    /// Churn lookback window for hotspots (`90d`, `6m`, `1y`, or an ISO date).
    pub since: Option<&'a str>,
    /// Minimum commit count for a file to qualify as churn evidence.
    pub min_commits: Option<u32>,
    /// Istanbul coverage inputs for CRAP scoring.
    pub coverage_inputs: HealthCoverageInputs<'a>,
    /// Runtime coverage sidecar options, when runtime analysis was requested.
    pub runtime_coverage: Option<RuntimeCoverageOptions>,
}

/// Normalized health inputs shared by CLI, API, NAPI, and future runners.
#[derive(Debug, Clone)]
pub struct HealthRunOptions<'a> {
    /// Complexity threshold overrides on top of the resolved config.
    pub thresholds: HealthThresholdOverrides,
    /// Cap on rendered findings per section.
    pub top: Option<usize>,
    /// Sort criteria for complexity findings.
    pub sort: HealthSort,
    /// Effective section selection derived from the raw request flags.
    pub sections: DerivedHealthSections,
    /// Attribute hotspots to owners; already gated on the hotspots section.
    pub ownership: bool,
    /// How owner identities are rendered (names or emails).
    pub ownership_emails: Option<EmailMode>,
    /// Effort estimation mode for refactoring targets.
    pub effort: Option<EffortEstimate>,
    /// Exit gate thresholds.
    pub gates: HealthGateOptions,
    /// Churn lookback window for hotspots (`90d`, `6m`, `1y`, or an ISO date).
    pub since: Option<&'a str>,
    /// Minimum commit count for a file to qualify as churn evidence.
    pub min_commits: Option<u32>,
    /// Istanbul coverage inputs for CRAP scoring.
    pub coverage_inputs: HealthCoverageInputs<'a>,
    /// Runtime coverage sidecar options, when runtime analysis was requested.
    pub runtime_coverage: Option<RuntimeCoverageOptions>,
}

fallow_types::flag_set! {
    /// Flags for [`HealthExecutionOptions`].
    pub struct HealthExecutionFlags {
        /// Keep complexity findings for the audit comparison with the change base.
        AUDIT_NEW_ONLY,
        /// Bypass the parse cache for this run.
        NO_CACHE,
        /// Suppress progress notes on stderr.
        QUIET,
        /// Include per-decision-point complexity contributions in typed findings.
        ///
        /// This changes the produced health result shape, so it belongs to the
        /// runner input contract rather than CLI rendering options.
        COMPLEXITY_BREAKDOWN,
        /// Raw production-only request flag; folded into `production_override`
        /// when the tri-state override is unset.
        PRODUCTION,
        /// Permit `extends` config inheritance from remote URLs.
        ALLOW_REMOTE_EXTENDS,
        /// True when `diff_index` came from the process-shared diff source rather
        /// than a health-specific one.
        USE_SHARED_DIFF_INDEX,
        /// Whether the caller selected identity matching explicitly.
        BASELINE_MODE_EXPLICIT,
        /// The run is the health command itself, not a section of a combined
        /// run, an audit or another command.
        STANDALONE,
        /// The request selects one or more sections by name.
        SECTION_SELECTED,
        /// Render the complexity findings section.
        COMPLEXITY,
        /// Render the per-file health scores section.
        FILE_SCORES,
        /// Render the static coverage gaps section.
        COVERAGE_GAPS,
        /// Let config-enabled coverage settings activate the coverage gaps
        /// section even when it was not requested on this run.
        CONFIG_ACTIVATES_COVERAGE_GAPS,
        /// Render the shallow directories section.
        SHALLOW_DIRECTORIES,
        /// Render the churn-based hotspots section.
        HOTSPOTS,
        /// Attribute hotspots to owners.
        OWNERSHIP,
        /// Render the refactoring targets section.
        TARGETS,
        /// Render the CSS / styling analytics section.
        CSS,
        /// Scan all stylesheets for the CSS section instead of only changed files.
        CSS_DEEP,
        /// Analyze the full project even when only a subset of sections was
        /// requested, because scores and snapshots need complete data.
        FORCE_FULL,
        /// True when the score is the only requested surface, so output can skip
        /// section rendering entirely.
        SCORE_ONLY_OUTPUT,
        /// Fail the run on coverage gaps instead of reporting them advisorily.
        ENFORCE_COVERAGE_GAP_GATE,
        /// Compute and render the overall health score.
        SCORE,
        /// Include score-derivation explanations in the rendered output.
        EXPLAIN,
        /// Render the condensed summary view instead of full sections.
        SUMMARY,
        /// Render the score trend against previously saved snapshots.
        TREND,
        /// Print per-phase timing diagnostics.
        PERFORMANCE,
    }
}

/// Command-neutral inputs needed to execute a health analysis.
///
/// These fields are shared runner inputs rather than rendering concerns.
#[derive(Debug, Clone)]
pub struct HealthExecutionOptions<'a> {
    /// Rule codes selected before baselines and gates.
    pub selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    /// Project root to analyze.
    pub root: &'a Path,
    /// Explicit config file path; `None` triggers automatic discovery.
    pub config_path: &'a Option<PathBuf>,
    /// Output format of the run; badge output implies the score section.
    pub output: OutputFormat,
    /// Flags for this request.
    pub flags: HealthExecutionFlags,
    /// Worker thread count for parsing and analysis.
    pub threads: usize,
    /// Complexity threshold overrides on top of the resolved config.
    pub thresholds: HealthThresholdOverrides,
    /// Cap on rendered findings per section.
    pub top: Option<usize>,
    /// Sort criteria for complexity findings.
    pub sort: HealthSort,
    /// Tri-state production override: `Some` forces production-only analysis
    /// on or off regardless of config, `None` defers to the config value.
    pub production_override: Option<bool>,
    /// Git ref limiting findings to files changed since it.
    pub changed_since: Option<&'a str>,
    /// Explicit changed-file scope supplied by callers such as `audit`.
    /// When `changed_since` is `Some`, this avoids repeating the Git scan;
    /// when `changed_since` is `None`, callers still scope health to these
    /// files without recording `--changed-since` telemetry.
    pub changed_files: Option<&'a FxHashSet<PathBuf>>,
    /// Pre-built diff index scoping findings to changed lines.
    pub diff_index: Option<&'a DiffIndex>,
    /// Workspace member paths limiting the analysis scope.
    pub workspace: Option<&'a [String]>,
    /// Git ref selecting only workspaces with changes since it.
    pub changed_workspaces: Option<&'a str>,
    /// Positional `[PATH]` scope: root-joined absolute file or directory inside
    /// the root. Consumed CLI-side as one more workspace root (prefix scope),
    /// so it composes with `workspace` the way multiple workspace roots
    /// compose. `None` means whole-project scope.
    pub scope: Option<PathBuf>,
    /// Baseline file to compare finding counts against.
    pub baseline: Option<&'a Path>,
    /// Path to write the run's finding counts as a new baseline.
    pub save_baseline: Option<&'a Path>,
    /// Match health findings by function identity.
    pub baseline_mode: crate::baseline::HealthBaselineMode,
    /// How owner identities are rendered (names or emails).
    pub ownership_emails: Option<EmailMode>,
    /// Effort estimation mode for refactoring targets.
    pub effort: Option<EffortEstimate>,
    /// Exit gate thresholds.
    pub gates: HealthGateOptions,
    /// Churn lookback window for hotspots (`90d`, `6m`, `1y`, or an ISO date).
    pub since: Option<&'a str>,
    /// Minimum commit count for a file to qualify as churn evidence.
    pub min_commits: Option<u32>,
    /// Path to persist a health snapshot for later trend comparison.
    pub save_snapshot: Option<PathBuf>,
    /// Istanbul coverage inputs for CRAP scoring.
    pub coverage_inputs: HealthCoverageInputs<'a>,
    /// Runtime coverage sidecar options, when runtime analysis was requested.
    pub runtime_coverage: Option<RuntimeCoverageOptions>,
    /// Pre-recorded churn data file replacing live `git log` analysis.
    pub churn_file: Option<&'a Path>,
    /// Compatibility identity persisted with snapshots and checked by trends.
    pub analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity,
    /// Optional grouping mode for typed health output.
    pub group_by: Option<GroupByMode>,
    /// `--group` selector: keep only the groups whose key matches. Exact keys,
    /// globs and `!`-prefixed negations. Ignored without `group_by`.
    pub group_filter: Option<&'a [String]>,
    /// `--trend-from`: compare against this snapshot file instead of the
    /// newest file in `.fallow/snapshots/`. Implies `trend`.
    pub trend_from: Option<&'a Path>,
}

/// Derive effective health section flags for CLI and embedders.
#[must_use]
pub fn derive_health_sections(options: &HealthSectionOptions) -> DerivedHealthSections {
    let score = options.flags.contains(HealthSectionFlags::SCORE)
        || options.flags.contains(HealthSectionFlags::SCORE_GATE)
        || options.flags.contains(HealthSectionFlags::TREND)
        || matches!(options.output, OutputFormat::Badge);
    let any_section = score || requests_a_section(options);
    let effective_score = if any_section { score } else { true }
        || options
            .flags
            .contains(HealthSectionFlags::SNAPSHOT_REQUESTED);
    let force_full = options
        .flags
        .contains(HealthSectionFlags::SNAPSHOT_REQUESTED)
        || effective_score;

    fallow_types::flag_set!(DerivedHealthSections {
        ANY_SECTION: any_section,
        COMPLEXITY: if any_section {
            options.flags.contains(HealthSectionFlags::COMPLEXITY)
        } else {
            true
        },
        FILE_SCORES: if any_section {
            options.flags.contains(HealthSectionFlags::FILE_SCORES)
        } else {
            true
        } || force_full,
        COVERAGE_GAPS: if any_section {
            options.flags.contains(HealthSectionFlags::COVERAGE_GAPS)
        } else {
            false
        },
        SHALLOW_DIRECTORIES: options
            .flags
            .contains(HealthSectionFlags::SHALLOW_DIRECTORIES),
        HOTSPOTS: if any_section {
            options.flags.contains(HealthSectionFlags::HOTSPOTS)
        } else {
            true
        } || options
            .flags
            .contains(HealthSectionFlags::SNAPSHOT_REQUESTED)
            || options.flags.contains(HealthSectionFlags::TREND),
        TARGETS: if any_section {
            options.flags.contains(HealthSectionFlags::TARGETS)
        } else {
            true
        },
        CSS: options.flags.contains(HealthSectionFlags::CSS),
        SCORE: effective_score,
        FORCE_FULL: force_full,
        SCORE_ONLY_OUTPUT: is_health_score_only_output(options, score),
    })
}

/// Whether the request selects a section other than the score.
fn requests_a_section(options: &HealthSectionOptions) -> bool {
    options.flags.contains(HealthSectionFlags::COMPLEXITY)
        || options.flags.contains(HealthSectionFlags::FILE_SCORES)
        || options.flags.contains(HealthSectionFlags::COVERAGE_GAPS)
        || options
            .flags
            .contains(HealthSectionFlags::SHALLOW_DIRECTORIES)
        || options.flags.contains(HealthSectionFlags::HOTSPOTS)
        || options.flags.contains(HealthSectionFlags::TARGETS)
}

/// Normalize health run inputs into the engine-owned run contract.
#[must_use]
pub fn derive_health_run_options(input: HealthRunOptionsInput<'_>) -> HealthRunOptions<'_> {
    let targets =
        input.flags.contains(HealthRunOptionsInputFlags::TARGETS) || input.effort.is_some();
    let sections = derive_health_sections(&HealthSectionOptions {
        output: input.output,
        flags: fallow_types::flag_set!(HealthSectionFlags {
            COMPLEXITY: input.flags.contains(HealthRunOptionsInputFlags::COMPLEXITY),
            FILE_SCORES: input
                .flags
                .contains(HealthRunOptionsInputFlags::FILE_SCORES),
            COVERAGE_GAPS: input
                .flags
                .contains(HealthRunOptionsInputFlags::COVERAGE_GAPS),
            SHALLOW_DIRECTORIES: input
                .flags
                .contains(HealthRunOptionsInputFlags::SHALLOW_DIRECTORIES),
            HOTSPOTS: input.flags.contains(HealthRunOptionsInputFlags::HOTSPOTS),
            TARGETS: targets,
            CSS: input.flags.contains(HealthRunOptionsInputFlags::CSS),
            SCORE: input.flags.contains(HealthRunOptionsInputFlags::SCORE),
            SCORE_GATE: input.gates.min_score.is_some(),
            SNAPSHOT_REQUESTED: input
                .flags
                .contains(HealthRunOptionsInputFlags::SNAPSHOT_REQUESTED),
            TREND: input.flags.contains(HealthRunOptionsInputFlags::TREND),
        }),
    });

    HealthRunOptions {
        thresholds: input.thresholds,
        top: input.top,
        sort: input.sort,
        sections,
        ownership: input.flags.contains(HealthRunOptionsInputFlags::OWNERSHIP)
            && sections.contains(DerivedHealthSections::HOTSPOTS),
        ownership_emails: input.ownership_emails,
        effort: input.effort,
        gates: input.gates,
        since: input.since,
        min_commits: input.min_commits,
        coverage_inputs: input.coverage_inputs,
        runtime_coverage: input.runtime_coverage,
    }
}

fn is_health_score_only_output(options: &HealthSectionOptions, score: bool) -> bool {
    score
        && !options.flags.contains(HealthSectionFlags::COMPLEXITY)
        && !options.flags.contains(HealthSectionFlags::FILE_SCORES)
        && !options.flags.contains(HealthSectionFlags::COVERAGE_GAPS)
        && !options
            .flags
            .contains(HealthSectionFlags::SHALLOW_DIRECTORIES)
        && !options.flags.contains(HealthSectionFlags::HOTSPOTS)
        && !options.flags.contains(HealthSectionFlags::TARGETS)
        && !options.flags.contains(HealthSectionFlags::TREND)
}

/// Command-neutral runtime coverage input for health analysis.
#[derive(Debug, Clone)]
pub struct RuntimeCoverageOptions {
    /// Path to the runtime coverage artifact captured by the sidecar.
    pub path: PathBuf,
    /// Minimum invocation count for a function to classify as hot-path.
    pub min_invocations_hot: u64,
    /// Minimum total trace volume before high-confidence `safe_to_delete` /
    /// `review_required` verdicts may be emitted. Below this the sidecar caps
    /// confidence at `medium`. `None` lets the sidecar use its spec-default
    /// (5000).
    pub min_observation_volume: Option<u32>,
    /// Fraction of total trace count below which an invoked function is
    /// classified as `low_traffic` rather than `active`. `None` lets the
    /// sidecar use its spec-default (0.001 = 0.1%).
    pub low_traffic_threshold: Option<f64>,
}

/// Pre-parsed health input reused from another analysis in the same process.
pub struct HealthSharedParseData {
    /// Discovered files reused from the upstream analysis.
    pub files: Vec<fallow_types::discover::DiscoveredFile>,
    /// Parsed modules reused from the upstream analysis, shared with it.
    pub modules: Arc<[fallow_types::extract::ModuleInfo]>,
    /// Dead-code results reused by advisory health surfaces that do not need the graph.
    pub dead_code_results: Option<AnalysisResults>,
    /// Workspace metadata discovered during config resolution.
    pub workspaces: Vec<WorkspaceInfo>,
    /// Full analysis output (graph + results) for file scoring.
    pub analysis_output: Option<DeadCodeAnalysisArtifacts>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health_run_input() -> HealthRunOptionsInput<'static> {
        HealthRunOptionsInput {
            output: OutputFormat::Json,
            thresholds: HealthThresholdOverrides::default(),
            top: None,
            sort: HealthSort::Cyclomatic,
            flags: HealthRunOptionsInputFlags::empty(),
            ownership_emails: None,
            effort: None,
            gates: HealthGateOptions::default(),
            since: None,
            min_commits: None,
            coverage_inputs: HealthCoverageInputs::default(),
            runtime_coverage: None,
        }
    }

    #[test]
    fn health_run_options_default_sections_match_health_defaults() {
        let run = derive_health_run_options(health_run_input());

        assert!(run.sections.contains(DerivedHealthSections::COMPLEXITY));
        assert!(run.sections.contains(DerivedHealthSections::FILE_SCORES));
        assert!(run.sections.contains(DerivedHealthSections::HOTSPOTS));
        assert!(run.sections.contains(DerivedHealthSections::TARGETS));
        assert!(run.sections.contains(DerivedHealthSections::SCORE));
        assert!(!run.ownership);
    }

    #[test]
    fn health_run_options_effort_requests_targets() {
        let mut input = health_run_input();
        input.effort = Some(EffortEstimate::Low);

        let run = derive_health_run_options(input);

        assert!(run.sections.contains(DerivedHealthSections::TARGETS));
        assert_eq!(run.effort, Some(EffortEstimate::Low));
    }

    struct HealthExecutionOptionsFixture {
        config_path: Option<PathBuf>,
    }

    impl HealthExecutionOptionsFixture {
        const fn new() -> Self {
            Self { config_path: None }
        }

        fn options<'a>(&'a self, root: &'a Path) -> HealthExecutionOptions<'a> {
            HealthExecutionOptions {
                selection: fallow_types::finding_filter_set::Selection::default(),
                root,
                config_path: &self.config_path,
                output: OutputFormat::Human,
                flags: fallow_types::flag_set!(HealthExecutionFlags {
                    NO_CACHE: true,
                    QUIET: true,
                    COMPLEXITY: true,
                    ENFORCE_COVERAGE_GAP_GATE: true,
                }),
                threads: 1,
                thresholds: HealthThresholdOverrides::default(),
                top: None,
                sort: HealthSort::Cyclomatic,
                production_override: None,
                changed_since: None,
                changed_files: None,
                diff_index: None,
                workspace: None,
                changed_workspaces: None,
                scope: None,
                baseline: None,
                save_baseline: None,
                baseline_mode: crate::baseline::HealthBaselineMode::Identity,
                ownership_emails: None,
                effort: None,
                gates: HealthGateOptions::default(),
                since: None,
                min_commits: None,
                save_snapshot: None,
                coverage_inputs: HealthCoverageInputs::default(),
                runtime_coverage: None,
                churn_file: None,
                analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
                group_by: None,
                group_filter: None,
                trend_from: None,
            }
        }
    }

    /// The churn-file re-read is a time-of-check path: the up-front gate
    /// accepted the file and it changed before the analysis read it again. The
    /// CLI gate exits 2 on a file that is malformed at check time, so this is
    /// the level that can drive the branch, and without the diagnostic such a
    /// run reports the hotspot, churn and ownership sections as zero rather than
    /// as unmeasured (issue #2734).
    #[test]
    fn a_churn_file_that_fails_the_re_read_records_the_skip() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let churn_file = root.join("churn.json");
        std::fs::write(&churn_file, "{ not json").expect("churn file");
        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(root);
        options.churn_file = Some(&churn_file);
        let config = crate::project_config::default_project_config(root).config;

        assert!(
            hotspots::fetch_churn_data(&options, &config, std::iter::empty()).is_none(),
            "an unreadable churn file yields no churn"
        );

        let recorded = fallow_config::health_stage_workspace_diagnostics(&config);
        let skip = recorded
            .iter()
            .find(|entry| entry.kind.id() == "hotspots-skipped")
            .expect("the skip is recorded");
        assert_eq!(
            skip.kind,
            fallow_types::workspace::WorkspaceDiagnosticKind::HotspotsSkipped {
                cause: "churn-file-unreadable".to_owned(),
            }
        );
        assert!(
            skip.message.contains("churn.json"),
            "the remedy names the file: {}",
            skip.message
        );
    }

    #[test]
    fn standalone_health_precomputes_dead_code_when_default_crap_can_use_graph() {
        let project = tempfile::tempdir().expect("temp dir");
        let fixture = HealthExecutionOptionsFixture::new();
        let options = fixture.options(project.path());
        let config = crate::project_config::default_project_config(project.path()).config;

        assert!(should_precompute_dead_code_analysis(&options, &config));
    }

    #[test]
    fn standalone_health_skips_precompute_when_no_section_needs_analysis_artifacts() {
        let project = tempfile::tempdir().expect("temp dir");
        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(project.path());
        options.thresholds.max_crap = Some(0.0);
        let config = crate::project_config::default_project_config(project.path()).config;

        assert!(!should_precompute_dead_code_analysis(&options, &config));
    }

    #[test]
    fn standalone_health_precomputes_dead_code_for_target_sections() {
        let project = tempfile::tempdir().expect("temp dir");
        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(project.path());
        options.thresholds.max_crap = Some(0.0);
        options.flags = options.flags.with(HealthExecutionFlags::TARGETS);
        let config = crate::project_config::default_project_config(project.path()).config;

        assert!(should_precompute_dead_code_analysis(&options, &config));
    }

    #[test]
    fn standalone_health_uses_full_tokens_only_for_a_writable_token_cache() {
        let project = tempfile::tempdir().expect("temp dir");
        let mut config = crate::project_config::default_project_config(project.path()).config;
        let flags = HealthExecutionFlags::SCORE;
        assert_eq!(runner::health_token_cache_dir(flags, &config, 4_999), None);
        assert_eq!(
            runner::health_token_cache_dir(flags, &config, 5_000),
            Some(config.cache_dir.as_path())
        );
        config.duplication.min_corpus_size_for_token_cache = 2;
        assert_eq!(runner::health_token_cache_dir(flags, &config, 1), None);
        assert_eq!(
            runner::health_token_cache_dir(flags, &config, 2),
            Some(config.cache_dir.as_path())
        );
        let uncached = flags.with(HealthExecutionFlags::NO_CACHE);
        assert_eq!(runner::health_token_cache_dir(uncached, &config, 2), None);
    }

    #[test]
    fn standalone_health_defers_detection_on_a_full_parse_cache_hit() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::fs::write(root.join("a.ts"), "export const a = 1;").expect("write script");
        let session = || {
            crate::session::AnalysisSession::load_default_with_config(root, |config| {
                config.override_cache_dir(root.join(".fallow"));
            })
        };
        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(root);
        options.flags = HealthExecutionFlags::SCORE;
        let first = prepare_uncached_health(&options, &session()).expect("first run");
        assert!(first.pre_computed_duplication.is_some());

        let warm = session();
        let second = prepare_uncached_health(&options, &warm).expect("warm run");
        assert_eq!(warm.parse_counts().disk_cache_hits, 1);
        assert!(second.pre_computed_duplication.is_none());
    }

    #[test]
    fn standalone_health_shares_clone_groups_only_for_the_whole_project() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let source = "export function total(a: number, b: number) {\n  return a + b;\n}\n";
        for name in ["a.ts", "b.ts"] {
            std::fs::write(root.join(name), source).expect("write clone");
        }
        let session = crate::session::AnalysisSession::load_default_with_config(root, |config| {
            config.duplication.min_tokens = 5;
            config.duplication.min_lines = 2;
        });
        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(root);
        options.flags = options.flags.with(HealthExecutionFlags::SCORE);
        let full = prepare_uncached_health(&options, &session).expect("whole project");
        let report = full.pre_computed_duplication.expect("shared clone report");
        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(report.clone_groups[0].instances.len(), 2);

        options.scope = Some(root.join("a.ts"));
        let scoped = prepare_uncached_health(&options, &session).expect("one file");
        assert!(scoped.pre_computed_duplication.is_none());
    }

    #[test]
    fn health_run_options_ownership_requires_hotspots() {
        let mut input = health_run_input();
        input.flags = input.flags.with(HealthRunOptionsInputFlags::COMPLEXITY);
        input.flags = input.flags.with(HealthRunOptionsInputFlags::OWNERSHIP);

        let run = derive_health_run_options(input);

        assert!(!run.sections.contains(DerivedHealthSections::HOTSPOTS));
        assert!(!run.ownership);

        let mut input = health_run_input();
        input.flags = input.flags.with(HealthRunOptionsInputFlags::OWNERSHIP);
        input.flags = input.flags.with(HealthRunOptionsInputFlags::HOTSPOTS);

        let run = derive_health_run_options(input);

        assert!(run.sections.contains(DerivedHealthSections::HOTSPOTS));
        assert!(run.ownership);
    }

    #[test]
    fn health_run_options_score_gate_forces_score() {
        let mut input = health_run_input();
        input.gates.min_score = Some(90.0);

        let run = derive_health_run_options(input);

        assert!(run.sections.contains(DerivedHealthSections::SCORE));
        assert_eq!(run.gates.min_score, Some(90.0));
    }

    #[test]
    fn coverage_root_accepts_posix_absolute() {
        assert!(validate_coverage_root_absolute(Some(Path::new("/ci/workspace"))).is_ok());
        assert!(
            validate_coverage_root_absolute(Some(Path::new("/home/runner/work/myapp"))).is_ok()
        );
    }

    #[test]
    fn coverage_root_rejects_relative() {
        assert!(validate_coverage_root_absolute(Some(Path::new("src"))).is_err());
        assert!(validate_coverage_root_absolute(Some(Path::new("./coverage"))).is_err());
        assert!(validate_coverage_root_absolute(Some(Path::new("a/b/c"))).is_err());
    }

    #[test]
    fn coverage_root_accepts_none() {
        assert!(validate_coverage_root_absolute(None).is_ok());
    }

    #[test]
    fn coverage_root_accepts_windows_absolute_on_all_hosts() {
        assert!(validate_coverage_root_absolute(Some(Path::new(r"C:\ci\workspace"))).is_ok());
    }

    #[test]
    fn changed_crap_fast_path_preserves_coverage_gap_presence_and_error_flags() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","main":"src/index.ts"}"#,
        )
        .expect("package.json");
        let entry = root.join("src/index.ts");
        std::fs::write(&entry, "export function run() { return 1; }\n").expect("entry");
        let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let canonical_entry = std::fs::canonicalize(&entry).unwrap_or(entry);

        let mut project_config = crate::project_config::default_project_config(&canonical_root);
        project_config.config.rules.untested_file = fallow_config::Severity::Error;
        let session = crate::session::AnalysisSession::from_project_config(project_config, None);

        let fixture = HealthExecutionOptionsFixture::new();
        let mut options = fixture.options(&canonical_root);
        options.flags = options.flags.without(HealthExecutionFlags::COVERAGE_GAPS);
        options.flags = options
            .flags
            .without(HealthExecutionFlags::CONFIG_ACTIVATES_COVERAGE_GAPS);
        options.flags = options
            .flags
            .without(HealthExecutionFlags::ENFORCE_COVERAGE_GAP_GATE);
        options.thresholds.max_crap = Some(100.0);

        let result = run_ungrouped_health_with_session(
            &options,
            None,
            &session,
            Some(vec![canonical_entry]),
        )
        .expect("health analysis");
        assert!(
            result.coverage_gaps_has_findings,
            "changed untested entry point must preserve coverage_gaps_has_findings"
        );
        assert!(
            result.coverage_gaps_has_error_findings,
            "error rule on changed untested entry point must preserve coverage_gaps_has_error_findings"
        );
    }
}
