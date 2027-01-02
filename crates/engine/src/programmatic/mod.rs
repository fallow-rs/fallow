//! Inputs and resolution shared by programmatic analysis and mutation runs.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// The schema must cover the concrete report type that the engine supplies.
#[cfg(feature = "schema")]
const _: () = {
    const fn require_schema<T: schemars::JsonSchema>() {}
    require_schema::<
        fallow_output::output_contracts::FallowOutput<crate::duplication::EngineCloneMetadata>,
    >();
};

pub mod analysis_context;
pub mod contract_deltas;
pub mod coverage;
pub mod decision_surface;
pub mod dependency_deltas;
mod health_pipeline;
pub use health_pipeline::{execute_health_pipeline, prepare_health_pipeline};
pub use runtime::{
    CrossReferenceDuplication, DuplicationRequest, DuplicationSource, PreparedDuplication,
};
mod list_runtime;
mod next_steps;
pub mod ownership;
pub mod public_signature_coverage;
pub mod review_deltas;
pub mod routing;
pub mod runtime;
mod runtime_json;
pub use analysis_context::{ProgrammaticAnalysisContext, resolve_programmatic_analysis_context};
pub use coverage::{
    CoverageInputError, CoverageInputSource, CoverageInputs, resolve_coverage_inputs,
};
pub use list_runtime::{
    BoundaryData, ListBoundariesOptions, ListBoundariesProgrammaticOutput, LogicalGroupInfo,
    ProjectInfoFlags, ProjectInfoOptions, ProjectInfoProgrammaticOutput, RuleInfo, ZoneInfo,
    boundary_data_to_output, compute_boundary_data, run_list_boundaries, run_project_info,
    serialize_list_boundaries_programmatic_json, serialize_project_info_programmatic_json,
};
pub use runtime::fix::journal::{
    JOURNAL_LOCKED_ERROR_CODE, JournalDiscardReport, JournalEntry, JournalEntryState,
    JournalManifest, JournalRestoreReport, PENDING_JOURNAL_ERROR_CODE, discard_pending_journals,
    ensure_no_pending, restore_pending_journal, root_journal_dir, root_journal_key,
};
pub use runtime::fix::{self, FixApproval, FixMode, FixOutput, FixRequest, FixStop, WriteGate};
pub use runtime::gates::{
    self, AnalysisKind, AnalysisSelection, ArchitectureSelection, BaselinePaths, GateOptions,
    RegressionOptions, SkippedFiles, TypeAwarePolicy,
    health::{HealthReportOptions, HealthRequest},
};
pub use runtime::run_audit_brief;
pub use runtime::{
    AuditComparisonRun, AuditFiles, AuditHost, AuditPass, AuditRequest, PreparedAudit,
    compares_markdown_css, has_stylesheet,
};
pub use runtime::{CONFIG_BASELINE_MISSING, layers_turn_on_type_aware};
pub use runtime::{
    CheckDuplicationSchedule, CombinedPasses, CombinedPlan, CombinedRequest, CombinedResults,
    SessionProject,
};
pub use runtime::{
    DeadCodeEvidence, DeadCodeHost, DeadCodePipeline, DeadCodeRequest, DeadCodeRetention,
    DuplicationOnSharedParse, SessionDeadCode,
};
pub use runtime::{
    EngineHealthRunner, ProgrammaticHealthAnalysis, ProgrammaticHealthNextStepFacts,
    ProgrammaticHealthRun, ProgrammaticHealthRunner, TraceCloneBenchmarkResult,
    benchmark_trace_clone_compact_json, benchmark_trace_graph_family_compact_json,
    load_health_config, run_architecture, run_audit, run_boundary_violations,
    run_circular_dependencies, run_combined, run_complexity_with_runner, run_dead_code,
    run_dead_code_with_baseline, run_decision_surface, run_duplication, run_feature_flags,
    run_health, run_health_with_runner, run_trace_clone, run_trace_dependency, run_trace_error,
    run_trace_export, run_trace_file, run_trace_import_path, run_trace_symbol_chain,
};
pub use runtime::{
    guard::{self, GuardOptions, GuardReport, run_guard, serialize_guard_programmatic_json},
    inspect::{
        self, InspectHost, InspectOptions, InspectOutput, InspectRun, InspectSemanticEvidence,
        InspectSymbol, InspectTarget, inspect_symbol, run_inspect, semantic_error_sections,
    },
    query::{
        self, GraphQueryItem, GraphQueryOptions, GraphQueryProgrammaticOutput,
        GraphQueryResultItem, MAX_GRAPH_QUERIES, SUPPORTED_GRAPH_QUERY_OPS, run_graph_query,
        serialize_graph_query_programmatic_json,
    },
    security::{
        self, PreparedSecurity, SecurityFlags, SecurityOptions, SecurityRun, run_security,
        serialize_security_programmatic_json,
    },
    suppressions::{
        self, SuppressionInventoryOutput, SuppressionScope, SuppressionsError, SuppressionsOptions,
        run_suppressions,
    },
};
pub use runtime_json::{
    serialize_architecture_programmatic_json, serialize_audit_programmatic_json,
    serialize_boundary_violations_programmatic_json,
    serialize_circular_dependencies_programmatic_json, serialize_combined_programmatic_json,
    serialize_dead_code_programmatic_json, serialize_decision_surface_programmatic_json,
    serialize_duplication_programmatic_json, serialize_feature_flags_programmatic_json,
    serialize_health_programmatic_json, serialize_trace_clone_programmatic_json,
    serialize_trace_dependency_programmatic_json, serialize_trace_error_programmatic_json,
    serialize_trace_export_programmatic_json, serialize_trace_file_programmatic_json,
    serialize_trace_import_path_programmatic_json,
};
mod options;
pub use crate::health::{DerivedHealthSections, HealthSectionOptions, derive_health_sections};
pub use options::*;

/// Optional host callback for the verified semantic companion.
pub type SemanticRefinement =
    fn(
        &TypeAwareOptions,
        &fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
        &crate::session::AnalysisSession,
        &mut fallow_types::results::AnalysisResults,
    ) -> Result<Option<fallow_types::envelope::TypeAwareMeta>, ProgrammaticError>;

/// Optional host callback for local runtime coverage analysis.
pub type RuntimeCoverageAnalyze = fn(
    &fallow_output::runtime_coverage_wire::RuntimeCoverageRequest,
    Option<&std::sync::atomic::AtomicBool>,
) -> Result<
    fallow_output::RuntimeCoverageReport,
    fallow_output::runtime_coverage_wire::RuntimeCoverageFailure,
>;

pub use crate::project_analysis::{
    ProjectAnalysisArtifactOptions, ProjectAnalysisOutput, SourceHashes,
};
pub use crate::public_api::{
    PublicApiEntryPoints, public_api_entry_paths_for_graph, public_api_entry_points_for_graph,
};
pub use crate::session::{AnalysisSession, SessionParseCounts};
pub mod audit_base;
pub mod brief;
pub mod context;
pub mod extensions;
pub mod mutation;
pub mod mutation_report;
pub mod run;
pub mod similar_code;

pub use fallow_output::ProgrammaticError;

/// Parse the project into the session cache before the first analysis.
///
/// # Errors
///
/// Returns a cancellation error if the session stops during the parse.
pub fn prewarm_session(
    session: &AnalysisSession,
    need_complexity: bool,
) -> crate::EngineResult<()> {
    session.prewarm_parsed_modules(need_complexity)
}

/// Shared options for all one-shot analyses.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The protocol defines separate fields for these values"
)]
pub struct AnalysisOptions {
    /// Per-call gate settings for report generation.
    #[serde(skip_serializing_if = "gates::GateOptions::is_empty")]
    pub gates: gates::GateOptions,
    /// Project root to analyze. `None` resolves to the current working
    /// directory.
    pub root: Option<PathBuf>,
    /// Explicit config file path. `None` uses config discovery from the root.
    pub config_path: Option<PathBuf>,
    /// Permit `https://` config inheritance for this analysis call.
    pub allow_remote_extends: bool,
    /// Execution trust for `fallow.config.{ts,mts,js,mjs}` (`"allow"` or `"deny"`).
    /// `None` uses the surface default (`deny` on API, Node, MCP, and LSP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_config: Option<fallow_config::CodeConfigTrust>,
    /// Bypass the on-disk analysis cache for this call.
    pub no_cache: bool,
    /// Worker thread count. `None` picks the default; `Some(0)` is rejected.
    pub threads: Option<usize>,
    /// Explicit unified diff file that scopes changed-code analysis.
    ///
    /// Relative file paths resolve against the analysis root. Patch headers
    /// are placed relative to that root or its Git repository toplevel.
    /// A readable patch with foreign or ambiguous paths leaves the analysis
    /// at full scope and records a `not-applied` diff-filter request outcome.
    /// Empty and deletion-only patches apply an empty scope.
    ///
    /// A file that cannot be read fails the call with
    /// `FALLOW_INVALID_DIFF_FILE`: the caller named it and can fix it.
    /// An explicit file never falls back to `ambient_diff_file`.
    pub diff_file: Option<PathBuf>,
    /// Unified diff file inherited from the environment (`FALLOW_DIFF_FILE`)
    /// rather than named by the caller. Read only when `diff_file` is unset.
    ///
    /// A file that cannot be read or placed does not fail the call. The
    /// analysis runs at full scope and `request_outcomes["diff-filter"]` states
    /// the reason, exactly as the CLI does for the same variable: a caller
    /// cannot fix a CI environment it inherited (issue #2799).
    pub ambient_diff_file: Option<PathBuf>,
    /// Legacy convenience override. `true` forces production mode; `false`
    /// defers to config unless `production_override` is set.
    pub production: bool,
    /// Explicit production override from an embedder option. `None` means
    /// use the project config for the current analysis.
    pub production_override: Option<bool>,
    /// Git base reference that scopes analysis to files changed since it.
    ///
    /// A ref that does not resolve fails the call with
    /// `FALLOW_CHANGED_FILES_FAILED`: the caller named it and can fix it.
    pub changed_since: Option<String>,
    /// Git base reference inherited from the environment
    /// (`FALLOW_CHANGED_SINCE`) rather than named by the caller. Read only when
    /// `changed_since` is unset.
    ///
    /// A ref that does not resolve does not fail the call. The analysis runs at
    /// full scope and `request_outcomes["changed-since"]` states the reason,
    /// exactly as the CLI does for `--changed-since`.
    pub ambient_changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call,
    /// as `--no-package-baselines` does on the CLI. Every workspace package is
    /// then analyzed in full scope.
    pub no_package_baselines: bool,
    /// Ignore the `baselines` config section for this call, as
    /// `--no-baseline` does on the CLI. The analyses then report every
    /// finding that a configured baseline file would hide. A baseline that
    /// the caller passes to `run_dead_code_with_baseline` still applies.
    pub no_baseline: bool,
    /// Restrict analysis to the named workspace packages.
    pub workspace: Option<Vec<String>>,
    /// Restrict analysis to workspaces changed since the given git reference.
    pub changed_workspaces: Option<String>,
    /// Include rule and metric explanations (`_meta`) in machine output.
    pub explain: bool,
    /// Optional project-wide TypeScript semantic analysis. Disabled by default
    /// and never changes compiler or typed-lint ownership.
    pub type_aware: TypeAwareOptions,
    /// The caller supplied a policy, including an explicit `best-effort`.
    #[serde(skip)]
    pub type_aware_require_explicit: bool,
    /// Host implementation for explicitly requested semantic analysis.
    #[serde(skip)]
    pub semantic_refinement: Option<SemanticRefinement>,
    /// Host implementation for local runtime coverage analysis. When `None`,
    /// the engine uses the signed `fallow-coverage` sibling extension.
    #[serde(skip)]
    pub runtime_coverage_provider: Option<RuntimeCoverageAnalyze>,
    /// Caller-owned cooperative cancellation for this analysis.
    ///
    /// Setting the flag asks the analysis to stop at its next stage boundary
    /// and return a `FALLOW_CANCELLED` error. `None`, the default, is an
    /// analysis that always runs to completion.
    ///
    /// The field is on the shared options struct, but the entry points do not
    /// all honor it, so read the one being called before relying on it:
    ///
    /// - Cancelled at the entry, on both sides of the per-file parse loop, and
    ///   at each pipeline stage boundary: `run_dead_code`,
    ///   `run_circular_dependencies`, `run_boundary_violations`,
    ///   `run_architecture`,
    ///   `run_combined`, `run_duplication`, `run_feature_flags`, and the
    ///   four trace routes.
    /// - Cancelled only at the boundaries around config load and file
    ///   discovery, because they are the whole run: `run_project_info` and
    ///   `run_list_boundaries`.
    /// - Cancelled only at the entry, then run to completion:
    ///   `run_health`, which hands off to a runner that builds its own
    ///   session below these options.
    /// - Not cancellable at all: `run_decision_surface` and
    ///   `run_similar_code`.
    ///
    /// The stop is cooperative everywhere it exists, so it has no upper bound:
    /// it is only as prompt as the longest stage holding no check, and
    /// duplication detection and the dead-code detectors are each seconds of
    /// uninterruptible work on a large repository. A caller that needs a
    /// bounded stop has to run Fallow as a child process and kill it.
    #[serde(skip)]
    pub cancellation: Option<Arc<AtomicBool>>,
    /// The surface and the environment snapshot of the call. `None` means
    /// the Rust API with a snapshot of the process environment at the start
    /// of the call. The Node bindings set the Node surface. The surface
    /// decides which environment variables the call reads, see
    /// `docs/environment-variables.md`.
    #[serde(skip)]
    pub host: Option<run::HostInputs>,
}

/// Typed options for Fallow's optional TypeScript semantic companion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TypeAwareOptions {
    /// `Some(true)` turns on TypeScript semantic refinement for this call, as
    /// `--type-aware` does. `Some(false)` keeps the call syntactic, as
    /// `--no-type-aware` does, also when `FALLOW_TYPE_AWARE` or the config
    /// turns it on. `None` follows `FALLOW_TYPE_AWARE` and the config. Hosts must
    /// supply a semantic companion when one of those layers turns it on.
    pub enabled: Option<bool>,
    /// Explicit TypeScript project paths handed to the semantic sidecar.
    /// Empty defers to project discovery.
    pub projects: Vec<PathBuf>,
    /// How strictly semantic completion is required before results are kept.
    pub require: fallow_config::TypeAwareRequire,
}

impl TypeAwareOptions {
    /// The caller requested type-aware analysis for this call.
    #[must_use]
    pub const fn requested(&self) -> bool {
        matches!(self.enabled, Some(true))
    }
}
