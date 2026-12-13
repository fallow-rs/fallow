use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fallow_config::{OutputFormat, ResolvedConfig, RulesConfig, Severity, WorkspaceInfo};
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::ModuleInfo;
use fallow_types::results::AnalysisResults;

use crate::baseline::BaselineData;
use crate::baseline_gate::LoadedBaselineStaleness;
use crate::process_clock::{self, ProcessSpan};
use crate::regression::{self, RegressionOpts, RegressionOutcome};
use crate::report;
use crate::{
    error::emit_input_error,
    exit_codes::{exit_invalid_input, gate_failed_exit_code},
};
use fallow_output::GateName;

mod baseline_notes;
#[expect(
    clippy::redundant_pub_crate,
    reason = "reused by crate::security; check is crate-private so pub(crate) is the minimal widening that exposes filtering crate-wide"
)]
pub(crate) mod filtering;
mod output;
pub mod requested_rules;
pub mod rules;

pub use filtering::resolve_workspace_scope;
pub use filtering::resolve_workspace_scope_in;
pub use filtering::try_get_changed_files;
mod baseline_save;
use baseline_save::{refuse_degraded_baseline_saves, save_baseline_file};

#[path = "baseline_compare.rs"]
mod baseline_compare;
use baseline_compare::load_and_compare_baseline;

mod benchmark;
mod configuration;
mod issue_filters;
mod public_signatures;
mod type_aware_summary;
pub use benchmark::benchmark_dead_code_json;
use configuration::prepare_check_config;
pub use configuration::{
    TYPE_AWARE_REQUIRE_DISABLED_MESSAGE, TypeAwareRequest, apply_type_aware_overrides_from,
    type_aware_values,
};
pub use public_signatures::PublicApiSignatures;
#[cfg(test)]
use type_aware_summary::format_type_aware_summary;
use type_aware_summary::print_type_aware_summary;
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IssueFilters {
    pub shared_state: bool,
    pub unused_files: bool,
    pub unused_exports: bool,
    pub unused_deps: bool,
    pub unused_types: bool,
    pub private_type_leaks: bool,
    pub deprecated_exports_in_use: bool,
    pub unused_enum_members: bool,
    pub unused_class_members: bool,
    pub unused_namespace_members: bool,
    pub unused_protected_class_members: bool,
    pub namespace_escapes: bool,
    pub test_only_exports: bool,
    pub low_signal_tests: bool,
    pub unused_store_members: bool,
    pub unprovided_injects: bool,
    pub unrendered_components: bool,
    pub unused_component_props: bool,
    pub absent_component_props: bool,
    pub constant_parameters: bool,
    pub unused_component_emits: bool,
    pub unused_component_inputs: bool,
    pub unused_component_outputs: bool,
    pub unused_svelte_events: bool,
    pub unused_effect_layers: bool,
    pub unused_tagged_errors: bool,
    pub unproduced_catch_tags: bool,
    pub unused_server_actions: bool,
    pub unused_load_data_keys: bool,
    pub unresolved_imports: bool,
    pub unlisted_deps: bool,
    pub unlisted_binaries: bool,
    pub duplicate_exports: bool,
    pub duplicate_export_aliases: bool,
    pub circular_deps: bool,
    pub re_export_cycles: bool,
    pub package_cycles: bool,
    pub boundary_violations: bool,
    pub policy_violations: bool,
    pub stale_suppressions: bool,
    pub unused_catalog_entries: bool,
    pub empty_catalog_groups: bool,
    pub unresolved_catalog_references: bool,
    pub unused_dependency_overrides: bool,
    pub misconfigured_dependency_overrides: bool,
    pub invalid_client_exports: bool,
    pub mixed_client_server_barrels: bool,
    pub misplaced_directives: bool,
    pub route_collisions: bool,
    pub dynamic_segment_name_conflicts: bool,
    /// Bare `fallow --only architecture` / `--skip architecture`. The selection
    /// applies after the baseline stage, so it narrows the report and leaves the
    /// baseline file and the health input as a run without it has them.
    pub architecture_selection: ArchitectureSelection,
}

impl IssueFilters {
    pub const fn any_active(&self) -> bool {
        self.shared_state
            || self.unused_files
            || self.unused_exports
            || self.unused_deps
            || self.unused_types
            || self.private_type_leaks
            || self.deprecated_exports_in_use
            || self.unused_enum_members
            || self.unused_class_members
            || self.unused_namespace_members
            || self.unused_protected_class_members
            || self.namespace_escapes
            || self.test_only_exports
            || self.low_signal_tests
            || self.unused_store_members
            || self.unprovided_injects
            || self.unrendered_components
            || self.unused_component_props
            || self.absent_component_props
            || self.constant_parameters
            || self.unused_component_emits
            || self.unused_component_inputs
            || self.unused_component_outputs
            || self.unused_svelte_events
            || self.unused_effect_layers
            || self.unused_tagged_errors
            || self.unproduced_catch_tags
            || self.unused_server_actions
            || self.unused_load_data_keys
            || self.unresolved_imports
            || self.unlisted_deps
            || self.unlisted_binaries
            || self.duplicate_exports
            || self.duplicate_export_aliases
            || self.circular_deps
            || self.re_export_cycles
            || self.package_cycles
            || self.boundary_violations
            || self.policy_violations
            || self.stale_suppressions
            || self.unused_catalog_entries
            || self.empty_catalog_groups
            || self.unresolved_catalog_references
            || self.unused_dependency_overrides
            || self.misconfigured_dependency_overrides
            || self.invalid_client_exports
            || self.mixed_client_server_barrels
            || self.misplaced_directives
            || self.route_collisions
            || self.dynamic_segment_name_conflicts
    }
}

/// Which dead-code findings a bare `fallow` run reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArchitectureSelection {
    /// Every dead-code finding (the default).
    #[default]
    All,
    /// Only the architecture findings (`--only architecture`).
    Only,
    /// Every finding except the architecture findings (`--skip architecture`).
    Exclude,
}

impl ArchitectureSelection {
    /// Remove the findings the selection leaves out of the report.
    pub fn apply(self, results: &mut fallow_types::results::AnalysisResults) {
        match self {
            Self::All => {}
            Self::Only => {
                let mut only = IssueFilters::default();
                for flag in fallow_types::issue_meta::ISSUE_KIND_META
                    .iter()
                    .filter(|meta| meta.architecture_flag().is_some())
                    .filter_map(|meta| meta.filter_flag)
                {
                    only.enable_cli_filter_flag(flag);
                }
                only.apply(results);
            }
            Self::Exclude => {
                results.circular_dependencies.clear();
                results.re_export_cycles.clear();
                results.package_cycles.clear();
                results.boundary_violations.clear();
                results.boundary_coverage_violations.clear();
                results.boundary_call_violations.clear();
                results.policy_violations.clear();
            }
        }
    }
}

pub struct TraceOptions {
    pub trace_export: Option<String>,
    pub trace_file: Option<String>,
    pub trace_dependency: Option<String>,
    /// Impact closure for a single file as the seed. Powers the
    /// `inspect_target` MCP tool's `impact_closure` evidence section.
    pub impact_closure: Option<String>,
    /// Exact symbol-level impact query, including targeted tests when the
    /// type-aware backend can prove the relation.
    pub symbol_impact: Option<String>,
    pub performance: bool,
}

impl TraceOptions {
    pub const fn any_active(&self) -> bool {
        self.exits_before_report() || self.performance
    }

    /// True when a trace or impact view exits before rendering the check report.
    pub const fn exits_before_report(&self) -> bool {
        self.trace_export.is_some()
            || self.trace_file.is_some()
            || self.trace_dependency.is_some()
            || self.impact_closure.is_some()
            || self.symbol_impact.is_some()
    }
}

/// The command a standalone dead-code pipeline run reports for.
///
/// Both commands run the same analysis. The surface changes the human
/// layout, the hint that points from `dead-code` to `architecture`, the JSON
/// `kind` and `schema_version`, and the command that follow-up steps name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckSurface {
    /// `fallow dead-code`.
    #[default]
    DeadCode,
    /// `fallow architecture`: cycles, boundaries and rule-pack policy rules.
    Architecture(requested_rules::ArchitectureSelectors),
}

impl CheckSurface {
    /// The subcommand that runs this surface, as `fallow <command>` spells it.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::DeadCode => "dead-code",
            Self::Architecture(_) => "architecture",
        }
    }
}

/// The stderr hint that `fallow dead-code` prints when it reports an
/// architecture finding.
pub const ARCHITECTURE_HINT: &str = "Tip: run `fallow architecture` for import cycles, boundaries and policy rules. A future major version removes them from `fallow dead-code`.";

/// A file walk that one analysis of a run hands to the next analysis.
pub type WalkedFilesSlot = std::sync::Mutex<Option<fallow_engine::resolved_run::WalkedFiles>>;

/// What another analysis of a combined run hands to the dead-code analysis.
#[derive(Clone, Copy, Default)]
pub struct RunHandover<'a> {
    /// A file walk that an earlier analysis of the run made. The session of
    /// this analysis takes it over in place of a second walk. `None`, or an
    /// empty slot, walks the files.
    pub walked_files: Option<&'a WalkedFilesSlot>,
    /// A duplication pass that runs on the parse of this analysis. Only an
    /// analysis that keeps its modules for health runs it.
    pub dupes_on_parse: Option<&'a dyn DupesOnSharedParse>,
    /// Slot that captures HEAD's reusable dead-code state for an in-memory
    /// audit base pass.
    pub delta_base: Option<&'a fallow_engine::audit_delta::AuditDeadCodeDeltaSlot>,
}

/// A duplication pass that uses the parse of the dead-code pass.
pub trait DupesOnSharedParse: Sync {
    /// The store that the parse gives the duplication tokens to.
    fn tokens(&self) -> &fallow_engine::duplicates::SharedParseTokens;
    /// Run the duplication pass. The dead-code pass calls this at most once,
    /// after its parse, on a helper thread beside its module graph and its
    /// detectors.
    fn run(&self);
}

pub struct CheckOptions<'a> {
    pub root: &'a std::path::Path,
    pub config_path: &'a Option<std::path::PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub quiet: bool,
    pub fail_on_issues: bool,
    pub filters: &'a IssueFilters,
    pub changed_since: Option<&'a str>,
    /// Pre-resolved changed files for `changed_since`, supplied by callers such
    /// as `audit` to avoid repeating the Git scan. Consulted only when
    /// `changed_since` is `Some`.
    pub changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    /// Who owns the change scope. `audit` owns it, so its runs never read
    /// `workspaces.changedSince`.
    pub change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner,
    /// `--no-package-baselines`: ignore `workspaces.changedSince` for this run.
    pub no_package_baselines: bool,
    pub diff_index: Option<&'a crate::report::ci::diff_filter::DiffIndex>,
    pub use_shared_diff_index: bool,
    pub baseline: Option<&'a std::path::Path>,
    /// Which argument carried `baseline`, so the note about a baseline another
    /// command saved names an argument this run accepts. `fallow audit` passes
    /// `--dead-code-baseline`; every other caller passes `--baseline`.
    pub baseline_flag: &'a str,
    /// True for the dead-code sub-pass of bare `fallow`. There `--baseline`
    /// holds the dead-code baseline only, so the note about a health or dupes
    /// baseline names `--health-baseline` or `--dupes-baseline` instead.
    pub bare_run: bool,
    pub save_baseline: Option<&'a std::path::Path>,
    /// Fail the run when a loaded `baseline` has entries that match nothing.
    pub fail_on_stale_baseline: bool,
    pub sarif_file: Option<&'a std::path::Path>,
    /// The dead-code analysis of the resolved run.
    pub run: fallow_engine::resolved_run::Runnable<'a>,
    /// What another analysis of the run hands to this analysis.
    pub handover: RunHandover<'a>,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    pub group_by: Option<crate::GroupBy>,
    pub include_dupes: bool,
    /// CLI override for the opt-in TypeScript semantic refinement:
    /// `Some(true)` for `--type-aware`, `Some(false)` for `--no-type-aware`,
    /// `None` when neither flag was passed (environment and config decide).
    pub type_aware: Option<bool>,
    /// Command-scoped config override (for example `audit.typeAware`), applied
    /// below the CLI flags and the `FALLOW_TYPE_AWARE` environment variable but
    /// above the top-level `typeAware.enabled` opt-in.
    pub type_aware_config_override: Option<bool>,
    /// Explicit TypeScript project configs used by the semantic refinement.
    pub type_aware_projects: &'a [std::path::PathBuf],
    /// CLI completeness override. Config and environment are resolved later.
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    pub trace_opts: &'a TraceOptions,
    pub explain: bool,
    pub top: Option<usize>,
    /// Only report issues in these file(s). Empty means no file filter.
    pub file: &'a [std::path::PathBuf],
    /// Positional `[PATH]` scope: root-joined absolute file or directory inside
    /// the root. Appended to the workspace-roots channel, so it composes with
    /// `--workspace` the way multiple workspace roots compose (union), and
    /// intersects with `--changed-since` / `--diff-file` like every other
    /// scope flag. `None` means whole-project scope.
    pub scope: Option<std::path::PathBuf>,
    /// `--finding-id`: report only these findings. The filter runs after
    /// every other filter and after the baseline. `None` reports every
    /// finding.
    pub finding_ids: Option<&'a fallow_engine::dead_code::FindingIdFilter>,
    /// Report unused exports in entry files instead of auto-marking them as used.
    pub include_entry_exports: bool,
    /// Keep the export and member findings of unused files (`--show-cascade`).
    pub show_cascade: bool,
    /// `--fail-on-parse-error`. Applied to the resolved config, which also
    /// carries the `failOnParseError` key, so the config holds the armed state.
    pub fail_on_parse_error: bool,
    /// When true, emit a condensed summary instead of full item-level output.
    /// Consumed by combined mode only; standalone check ignores this flag.
    pub summary: bool,
    pub regression_opts: RegressionOpts<'a>,
    /// When true, retain parsed modules and discovered files for sharing with health.
    pub retain_modules_for_health: bool,
    /// When true, the type-aware pass also asks for the signature fingerprint
    /// of each public export. Only the audit review brief reads them.
    pub public_api_signatures: bool,
    /// When true, return timings without printing them. Combined mode adds
    /// later stages before it renders the table, and `run_check` renders it
    /// after the report so that the process clock covers the output. A trace
    /// view that ends the command still prints the table.
    pub defer_performance: bool,
    /// Which revision this pass analyzes. `Base` marks the isolated
    /// `audit --base` pass so revision-specific diagnostics name the base
    /// revision instead of reading as a current-configuration defect.
    pub analysis_snapshot: fallow_config::AnalysisSnapshot,
    /// Expand the skipped-file notes: with this set, a human run also reports
    /// which built-in discovery ignore patterns removed candidate source files
    /// (issue #2638). The typed diagnostics reach JSON either way.
    pub explain_skipped: bool,
    /// The command this run reports for. Only the standalone print reads it.
    pub surface: CheckSurface,
}

/// Result of executing check analysis without printing.
pub struct CheckResult {
    pub package_baselines: Vec<fallow_api::PackageBaselineStatus>,
    pub results: AnalysisResults,
    pub config: ResolvedConfig,
    pub config_fixable: bool,
    pub elapsed: Duration,
    pub fail_on_issues: bool,
    pub regression: Option<RegressionOutcome>,
    pub baseline_deltas: Option<crate::baseline::BaselineDeltas>,
    /// When a baseline was loaded: (total entries in baseline, entries that matched current issues).
    pub baseline_matched: Option<(usize, usize)>,
    /// When a baseline was loaded: this run's full view of it, for the opt-in
    /// stale-baseline gate. `baseline_matched` is derived from the same values.
    pub baseline_staleness: Option<LoadedBaselineStaleness>,
    /// Whether `--fail-on-stale-baseline` was requested.
    pub fail_on_stale_baseline: bool,
    /// The answer to `--finding-id`, when the run received one.
    pub finding_id_query: Option<fallow_output::FindingIdQuery>,
    pub timings: Option<fallow_types::trace::PipelineTimings>,
    /// Retained parse data for sharing with health (only populated when retain_modules_for_health=true).
    pub shared_parse: Option<fallow_engine::health::HealthSharedParseData>,
    /// Provenance for the opt-in TypeScript semantic analysis pass.
    pub type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Health-scoped type-coupling metadata produced in the same semantic
    /// batch when a combined run also requested health analysis.
    pub type_coupling_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Bounded non-fatal diagnostics from the semantic backend.
    pub type_aware_warnings: Vec<String>,
    /// Workspace, source-discovery, and analysis-stage diagnostics as this
    /// analysis saw them. Captured from the session rather than read back from
    /// the process registry at output time, because a later analysis in the
    /// same combined run re-walks the project and clears the source-discovery
    /// entries this walk recorded (issue #2366).
    pub workspace_diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    /// Source files this run's walk discovered. Zero plus a non-empty
    /// `excluded-by-default-ignore` tally is the one shape that earns a
    /// default stderr line: the run analyzed nothing and a built-in ignore
    /// pattern is the reason (issue #2638).
    pub discovered_file_count: usize,
    /// Pre-refinement dead-code audit keys captured immediately before the
    /// type-aware pass mutated `results`. `None` when type-aware analysis was
    /// not enabled. The audit gate uses this identity-independent set to fall
    /// back to syntactic attribution when base and head semantic identities
    /// cannot be compared.
    pub syntactic_dead_code_keys: Option<rustc_hash::FxHashSet<String>>,
    /// Boundary-edge and cycle keys captured before an audit base pass scopes
    /// `results` to the focus set.
    pub unscoped_base_keys: Option<fallow_api::audit_run::UnscopedKeys>,
    /// The match and eager closure of each `--critical-entry` selector of an
    /// audit on the brief path. `None` elsewhere.
    pub critical_entries: Option<fallow_engine::critical_entries::CriticalEntrySide>,
    /// Impact closure for the review brief: the transitive
    /// affected-but-not-in-diff set plus coordination gaps. Populated by the
    /// audit brief path from the retained graph against the changed-file set;
    /// `None` outside the brief path. Holds root-relative paths so it survives
    /// the graph drop and serializes directly.
    pub impact_closure: Option<fallow_engine::module_graph::ImpactClosurePaths>,
    /// Co-change gaps for the review brief: changed files whose hidden
    /// change-coupling partner is not in the diff. Computed on the brief path
    /// from the retained graph and the cached churn pass; empty elsewhere.
    pub co_change_gaps: Vec<fallow_output::CoChangeGapFact>,
    /// Churn pass of the review brief, read once for the co-change gaps and
    /// the reviewer routing. `None` outside the brief path and without a
    /// commit history.
    pub brief_churn: Option<fallow_engine::churn::ChurnResult>,
    /// `--mutation-report` survivors on added lines; `None`: not measured.
    pub brief_mutation_survivors: Option<Vec<crate::audit_focus::FocusFileCount>>,
    /// Exports-aware public-export key set for the review brief: the
    /// `<rel_path>::<name>` keys reachable through `package.json` `exports` +
    /// re-export reachability. Computed from the retained graph on the brief
    /// path before the graph is dropped; `None` outside the brief path. Diffed
    /// against the base snapshot's `public_api` set to produce the public-API
    /// surface delta.
    pub public_api_keys: Option<rustc_hash::FxHashSet<String>>,
    /// Workspace consumers of each public export, keyed like
    /// `public_api_keys`. Computed only for an audit base on the brief path,
    /// where it names the files that a removed export affects.
    pub public_api_consumers: Option<rustc_hash::FxHashMap<String, Vec<String>>>,
    /// Signature fingerprint of each public export, keyed
    /// `<declaration path>::<exported name>`. Complete only when
    /// `CheckOptions::public_api_signatures` was set and the type-aware pass
    /// returned the complete set.
    pub public_api_signatures: PublicApiSignatures,
    /// Partition + order for the review brief's stage 2: the by-module
    /// units the changed files cluster into, plus a dependency-sensible review
    /// order. Computed from the retained graph on the brief path against the
    /// changed-file set, before the graph is dropped; `None` outside the brief
    /// path. Holds root-relative paths so it survives the graph drop and
    /// serializes directly.
    pub partition_order: Option<fallow_engine::module_graph::PartitionOrderPaths>,
    /// Per-changed-file graph facts for the review brief's stage 4 weighted
    /// focus map: fan-in/out (blast radius) plus the dynamic-dispatch and
    /// re-export-indirection confidence-flag signals. Computed from the retained
    /// graph on the brief path against the changed-file set, before the graph is
    /// dropped; `None` outside the brief path. Holds root-relative paths so it
    /// survives the graph drop.
    pub focus_facts: Option<Vec<fallow_engine::module_graph::FocusFileFactsPaths>>,
    /// Per-changed-file `rel_path -> [(exported-symbol, 1-based declaration line)]`
    /// map for the decision surface, so a coordination / public-API decision can
    /// anchor an inline comment to the exact export line. Computed from the
    /// retained graph on the brief path BEFORE the graph is dropped; `None`
    /// otherwise. Internal (CheckResult is not serialized).
    pub export_lines: Option<rustc_hash::FxHashMap<String, Vec<(String, u32)>>>,
    /// Literal-search gaps of the exports of the changed files: consumers that
    /// a text search for the export name does not find or finds only under
    /// another name. Computed from the retained graph on the brief path BEFORE
    /// the graph is dropped; `None` otherwise. Internal (not serialized).
    pub search_gaps: Option<Vec<fallow_engine::module_graph::ExportSearchGapPaths>>,
    /// Test reach of the value exports of the changed files. Computed from
    /// the retained graph on the brief path BEFORE the graph is dropped;
    /// `None` otherwise. Internal (not serialized).
    pub test_reach: Option<fallow_engine::module_graph::TestReachPaths>,
    /// The export names of each test reach file at the base side of the
    /// diff, keyed by head path. A file that did not exist at the base maps
    /// to an empty set. A file that git could not read is absent. Computed
    /// on the brief path; `None` otherwise. Internal (not serialized).
    pub test_reach_base_exports:
        Option<rustc_hash::FxHashMap<String, rustc_hash::FxHashSet<String>>>,
    /// Which configs name which files, dependencies and configuration
    /// exports. The brief reads the framework configuration exports from it.
    pub trace_provenance: fallow_engine::trace::TraceProvenance,
    /// Per-anchor `rel_path -> count of in-repo modules OUTSIDE the diff that
    /// directly import it`, for the decision surface's honest per-decision consumer
    /// number. Computed from the retained graph's reverse-deps on the brief path
    /// BEFORE the graph is dropped; `None` otherwise. Internal (not serialized).
    pub internal_consumers: Option<rustc_hash::FxHashMap<String, u64>>,
    /// Per-changed-source-file direct test adjacency for the review direction.
    /// Computed from the retained graph's reverse-deps on the brief path BEFORE
    /// the graph is dropped; `None` otherwise. Internal (not serialized).
    pub test_adjacency: Option<rustc_hash::FxHashMap<String, fallow_output::TestAdjacency>>,
    /// Per-package in-repo importer counts for the dependency decision arm.
    /// Computed from the retained graph's package usage on the brief path BEFORE
    /// the graph is dropped; `None` otherwise. Internal (not serialized).
    pub package_importers:
        Option<rustc_hash::FxHashMap<String, fallow_engine::module_graph::PackageImporters>>,
    pub workspaces: Vec<WorkspaceInfo>,
    /// Whether this run asked for the expanded skipped-file notes
    /// (`--explain-skipped`), carried on the result the way `DupesResult`
    /// carries it so every human-output site reads one owned value instead of
    /// re-plumbing the flag (issue #2638).
    pub explain_skipped: bool,
    retained_files: Option<Vec<DiscoveredFile>>,
}

struct CheckAnalysisData {
    results: AnalysisResults,
    trace_graph: Option<fallow_engine::module_graph::RetainedModuleGraph>,
    trace_timings: Option<fallow_types::trace::PipelineTimings>,
    retained_modules: Option<Arc<[ModuleInfo]>>,
    retained_files: Option<Vec<DiscoveredFile>>,
    workspaces: Vec<WorkspaceInfo>,
    workspace_diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    discovered_file_count: usize,
    script_used_packages: rustc_hash::FxHashSet<String>,
    trace_provenance: fallow_engine::trace::TraceProvenance,
}

fn check_data_from_artifacts(
    output: fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
    session: &fallow_engine::session::AnalysisSession,
) -> CheckAnalysisData {
    let fallow_engine::dead_code::DeadCodeAnalysisArtifacts {
        results,
        timings,
        graph,
        modules,
        files,
        script_used_packages,
        trace_provenance,
        file_hashes,
    } = output;
    check_data_from_shared_artifacts(
        fallow_engine::dead_code::SharedDeadCodeAnalysisArtifacts {
            results,
            timings,
            graph,
            modules: modules.map(Arc::from),
            files,
            script_used_packages,
            trace_provenance,
            file_hashes,
        },
        session,
    )
}

fn check_data_from_shared_artifacts(
    output: fallow_engine::dead_code::SharedDeadCodeAnalysisArtifacts,
    session: &fallow_engine::session::AnalysisSession,
) -> CheckAnalysisData {
    crate::requests::measure_changed_since_scope(session.files());
    CheckAnalysisData {
        results: output.results,
        trace_graph: output.graph,
        trace_timings: output.timings,
        retained_modules: output.modules,
        retained_files: output.files,
        workspaces: session.workspaces().to_vec(),
        workspace_diagnostics: session.current_workspace_diagnostics(),
        discovered_file_count: session.files().len(),
        script_used_packages: output.script_used_packages,
        trace_provenance: output.trace_provenance,
    }
}

fn check_data_from_plain_artifacts(
    output: fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
    session: &fallow_engine::session::AnalysisSession,
) -> CheckAnalysisData {
    crate::requests::measure_changed_since_scope(session.files());
    CheckAnalysisData {
        results: output.results,
        trace_graph: None,
        trace_timings: None,
        retained_modules: None,
        retained_files: None,
        workspaces: session.workspaces().to_vec(),
        workspace_diagnostics: session.current_workspace_diagnostics(),
        discovered_file_count: session.files().len(),
        script_used_packages: output.script_used_packages,
        trace_provenance: output.trace_provenance,
    }
}

fn run_check_analysis(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
) -> Result<CheckAnalysisData, ExitCode> {
    // The command settings of a resolved run must leave its decided fields as
    // the resolver set them.
    let walked = opts
        .handover
        .walked_files
        .and_then(|slot| slot.lock().ok().and_then(|mut walked| walked.take()));
    let session = match walked {
        Some(walked) => opts
            .run
            .open_session_adjusted_with_walk(|decided| *decided = config.clone(), walked),
        None => crate::cli_production::open_session(opts.run, config),
    }
    .map_err(|e| emit_input_error(&format!("Analysis error: {e}"), opts.output))?;
    // Resolve the package map before the analysis, so a map that names no
    // workspace fails fast. The run-wide memo keeps the result for the scope.
    fallow_engine::change_scope::ChangeScope::resolve(
        fallow_engine::change_scope::ChangeScopeRequest {
            owner: opts.change_scope_owner,
            global_ref: opts.changed_since.is_some(),
            files: None,
            cache: Some(crate::requests::package_baseline_cache()),
            no_package_baselines: opts.no_package_baselines,
        },
        config,
        session.workspaces(),
    )
    .map_err(|err| emit_input_error(&format!("Workspace baseline error: {err}"), opts.output))?;

    let result = if opts.retain_modules_for_health {
        // Health reads the modules only, so it shares the parsed modules of
        // the session. An owned copy holds every module twice until the
        // session drops.
        match (opts.handover.dupes_on_parse, opts.handover.delta_base) {
            (Some(dupes), Some(delta_slot)) => session
                .analyze_dead_code_sharing_parse_capturing_delta(
                    true,
                    true,
                    dupes.tokens(),
                    delta_slot,
                    &|| {
                        dupes.run();
                    },
                ),
            (Some(dupes), None) => {
                session.analyze_dead_code_sharing_parse(true, true, dupes.tokens(), &|| {
                    dupes.run();
                })
            }
            (None, Some(delta_slot)) => session
                .analyze_dead_code_with_shared_artifacts_capturing_delta(true, true, delta_slot),
            (None, None) => session.analyze_dead_code_with_shared_artifacts(true, true),
        }
        .map(|output| check_data_from_shared_artifacts(output, &session))
        .map_err(|e| emit_input_error(&format!("Analysis error: {e}"), opts.output))
    } else if opts.include_dupes {
        session
            .analyze_dead_code_retaining_files(false, opts.trace_opts.any_active())
            .map(|mut output| {
                output.modules = None;
                check_data_from_artifacts(output, &session)
            })
            .map_err(|e| emit_input_error(&format!("Analysis error: {e}"), opts.output))
    } else if opts.trace_opts.any_active() || config.type_aware.enabled {
        session
            .analyze_dead_code_with_artifacts(false, true)
            .map(|mut output| {
                output.modules = None;
                output.files = None;
                check_data_from_artifacts(output, &session)
            })
            .map_err(|e| emit_input_error(&format!("Analysis error: {e}"), opts.output))
    } else {
        session
            .analyze_dead_code_with_artifacts(false, false)
            .map(|output| check_data_from_plain_artifacts(output, &session))
            .map_err(|e| emit_input_error(&format!("Analysis error: {e}"), opts.output))
    };
    if opts.handover.delta_base.is_some() {
        session.clear_parsed_cache();
    }
    drop_in_background(session);
    result
}

/// Free a large value, such as a session or the parsed modules, on a helper
/// thread.
///
/// Freeing every parsed module took about five percent of a CLI run, on the
/// thread that renders the report next. A short CLI run exits before the
/// helper finishes, and the exit frees the memory. When no thread can start,
/// the value drops here.
pub fn drop_in_background<T: Send + 'static>(value: T) {
    // On a spawn error the closure, and the value in it, drops here.
    let spawned = std::thread::Builder::new()
        .name("fallow-drop".to_owned())
        .spawn(move || drop(value));
    drop(spawned);
}

fn handle_trace_side_effects(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
    data: &CheckAnalysisData,
) -> Result<(), ExitCode> {
    let trace_timings = data.trace_timings.as_ref();
    let trace_exit = data.trace_graph.as_ref().and_then(|graph| {
        crate::telemetry::note_graph_structure(graph);
        output::handle_type_aware_trace_output(graph, opts, config, &data.trace_provenance).or_else(
            || {
                output::handle_trace_output(
                    graph,
                    opts.trace_opts,
                    &config.root,
                    config.output,
                    opts.json_style,
                    &output::TraceFacts {
                        script_used_packages: &data.script_used_packages,
                        provenance: &data.trace_provenance,
                        workspaces: &data.workspaces,
                        results: &data.results,
                        ignore_patterns: &config.ignore_patterns,
                    },
                )
            },
        )
    });
    // A trace view ends the command here, so a deferred report prints now.
    if let Some(timings) = trace_timings
        && opts.trace_opts.performance
        && (!opts.defer_performance || trace_exit.is_some())
    {
        // The trace output is not clocked, so no process spans.
        report::print_performance(timings, None, false, config.output, opts.json_style);
    }
    trace_exit.map_or(Ok(()), Err)
}

fn apply_scope_filters(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
    data: &mut CheckAnalysisData,
    ws_roots: Option<&fallow_engine::workspace_scope::WorkspaceScope>,
    change_scope: &fallow_engine::change_scope::ChangeScope,
) {
    let diff_index = match opts.diff_index {
        Some(index) => Some(index),
        None if opts.use_shared_diff_index => crate::report::ci::diff_filter::shared_diff_index(),
        None => None,
    };
    let files = file_scope(opts);
    let scope = fallow_engine::dead_code::DeadCodeScope {
        workspace_roots: ws_roots,
        changes: Some(change_scope),
        diff: diff_index.map(|index| (index, opts.root)),
        files: files.as_ref(),
    };
    fallow_engine::dead_code::apply_scope(&mut data.results, &scope, config);
    fallow_engine::dead_code::scope_workspace_diagnostics(&mut data.workspace_diagnostics, &scope);
}

fn apply_rules_and_filters(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
    results: &mut AnalysisResults,
) {
    // The issue-type filter runs first, as in the programmatic runtime, so the
    // rule pass counts `cascade_hidden` over the same selected kinds there.
    opts.filters.apply(results);
    rules::apply_rules(results, config);
    if opts.fail_on_issues {
        rules::promote_finding_warns(results, config);
    }
}

/// The `--file` set of the run, resolved against the root, or `None` when the
/// flag is absent. Warns for each path that does not exist.
fn file_scope(opts: &CheckOptions<'_>) -> Option<rustc_hash::FxHashSet<std::path::PathBuf>> {
    if opts.file.is_empty() {
        return None;
    }
    Some(
        crate::path_util::resolve_file_inputs(opts.root, opts.file, opts.quiet)
            .into_iter()
            .collect(),
    )
}

fn warn_scoped_regression_save(opts: &CheckOptions<'_>) {
    if matches!(
        opts.regression_opts.save_target,
        regression::SaveRegressionTarget::None
    ) || !opts.regression_opts.scoped
    {
        return;
    }
    eprintln!(
        "Warning: saving regression baseline from a scoped run (--changed-since, \
         --workspace, --changed-workspaces, a path, or --only/--skip architecture). \
         The baseline will reflect only scoped results, not the full project."
    );
}

fn save_check_regression_baseline(
    opts: &CheckOptions<'_>,
    results: &AnalysisResults,
    analysis_identity: &fallow_types::semantic::SemanticAnalysisIdentity,
) -> Result<Option<regression::CheckCounts>, ExitCode> {
    let counts = match opts.regression_opts.save_target {
        regression::SaveRegressionTarget::None => return Ok(None),
        regression::SaveRegressionTarget::File(save_path) => {
            let counts = regression::CheckCounts::from_results(results);
            regression::save_regression_baseline_with_identity(
                save_path,
                opts.root,
                Some(&counts),
                None,
                opts.output,
                analysis_identity,
            )?;
            counts
        }
        regression::SaveRegressionTarget::Config => {
            let counts = regression::CheckCounts::from_results(results);
            let config_path = regression_config_path(opts);
            regression::save_baseline_to_config_with_identity(
                &config_path,
                &counts,
                opts.output,
                analysis_identity,
            )?;
            counts
        }
    };
    Ok(Some(counts))
}

fn regression_config_path(opts: &CheckOptions<'_>) -> std::path::PathBuf {
    regression::regression_config_target(opts.config_path.as_deref(), opts.root)
}

fn build_shared_parse_data(
    results: &AnalysisResults,
    trace_graph: Option<fallow_engine::module_graph::RetainedModuleGraph>,
    retained_modules: Option<Arc<[ModuleInfo]>>,
    retained_files: Option<Vec<DiscoveredFile>>,
    workspaces: Vec<WorkspaceInfo>,
    script_used_packages: &rustc_hash::FxHashSet<String>,
) -> Option<fallow_engine::health::HealthSharedParseData> {
    fallow_engine::health::shared_parse_data_from_artifacts(
        results,
        trace_graph,
        retained_modules,
        retained_files,
        workspaces,
        script_used_packages.iter().cloned(),
    )
}

/// Warn on a scoped regression save, persist any configured regression
/// baseline, then compare the current counts against the effective baseline
/// (a just-saved baseline wins over the config baseline).
fn resolve_check_regression(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
    results: &AnalysisResults,
    analysis_identity: &fallow_types::semantic::SemanticAnalysisIdentity,
    syntactic_fallback: bool,
) -> Result<Option<RegressionOutcome>, ExitCode> {
    warn_scoped_regression_save(opts);

    let just_saved_baseline = save_check_regression_baseline(opts, results, analysis_identity)?;

    if !opts.regression_opts.fail_on_regression {
        return Ok(None);
    }
    let config_baseline_ref = just_saved_baseline.as_ref().map(|counts| {
        let mut baseline = counts.to_config_baseline();
        baseline.analysis_identity = analysis_identity.clone();
        baseline
    });
    let config_baseline = config_baseline_ref
        .as_ref()
        .or_else(|| config.regression.as_ref().and_then(|r| r.baseline.as_ref()));
    let selectors = opts.surface.replay_selectors(opts.filters);
    let mut regression_opts = opts.regression_opts;
    regression_opts.args.selectors = &selectors;
    if config.production {
        regression_opts.args.production = Some(true);
    }
    regression_opts.args.syntactic_fallback = syntactic_fallback;
    regression::compare_check_regression_with_identity(
        results,
        &regression_opts,
        config_baseline,
        analysis_identity,
        opts.surface.command(),
    )
}

struct CheckCompletionInput<'a> {
    package_baselines: Vec<fallow_api::PackageBaselineStatus>,
    opts: &'a CheckOptions<'a>,
    config: ResolvedConfig,
    data: CheckAnalysisData,
    elapsed: Duration,
    regression_outcome: Option<RegressionOutcome>,
    baseline_staleness: Option<LoadedBaselineStaleness>,
    type_aware: Option<fallow_api::TypeAwareOutcome>,
    type_coupling: Option<fallow_types::semantic::TypeCouplingReport>,
    public_api_signatures: PublicApiSignatures,
    syntactic_dead_code_keys: Option<rustc_hash::FxHashSet<String>>,
    finding_id_query: Option<fallow_output::FindingIdQuery>,
    /// The results before the architecture selection, when it narrowed them.
    health_results: Option<AnalysisResults>,
}

#[expect(
    clippy::too_many_lines,
    reason = "one line per `CheckResult` field; the length tracks the field count"
)]
fn complete_check_execution(input: CheckCompletionInput<'_>) -> CheckResult {
    let CheckCompletionInput {
        package_baselines,
        opts,
        config,
        data,
        elapsed,
        regression_outcome,
        baseline_staleness,
        type_aware,
        type_coupling,
        public_api_signatures,
        syntactic_dead_code_keys,
        finding_id_query,
        health_results,
    } = input;
    let CheckAnalysisData {
        results,
        trace_graph,
        trace_timings,
        retained_modules,
        mut retained_files,
        workspaces,
        workspace_diagnostics,
        discovered_file_count,
        script_used_packages,
        trace_provenance,
    } = data;
    let workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
        workspace_diagnostics,
        baseline_notes::run_notes(&config, opts, baseline_staleness.as_ref()),
    );

    output::write_requested_sarif_file(
        opts,
        &config,
        &results,
        type_aware.as_ref().map(|outcome| &outcome.meta),
        &workspace_diagnostics,
    );

    let retained_files_for_cross_reference = if opts.include_dupes && retained_modules.is_some() {
        retained_files.clone()
    } else if opts.include_dupes {
        retained_files.take()
    } else {
        None
    };

    let shared_parse = build_shared_parse_data(
        health_results.as_ref().unwrap_or(&results),
        trace_graph,
        retained_modules,
        retained_files,
        workspaces.clone(),
        &script_used_packages,
    );
    let ta = split_type_aware_outcome(type_aware, type_coupling, &config);
    // Report result volume to telemetry from the real result, independent of
    // the exit-code gate. Exact counts are bucketed before serialization.
    crate::telemetry::note_result_count(results.total_issues());

    CheckResult {
        package_baselines,
        results,
        config,
        config_fixable: crate::fix::is_config_fixable(opts.root, opts.config_path.as_ref()),
        elapsed,
        fail_on_issues: opts.fail_on_issues,
        regression: regression_outcome,
        baseline_deltas: None,
        baseline_matched: baseline_staleness
            .as_ref()
            .map(|loaded| (loaded.staleness.entries, loaded.staleness.matched)),
        baseline_staleness,
        fail_on_stale_baseline: opts.fail_on_stale_baseline,
        finding_id_query,
        timings: trace_timings,
        shared_parse,
        type_aware_meta: ta.0,
        type_coupling_meta: ta.1,
        type_aware_warnings: ta.2,
        workspace_diagnostics,
        discovered_file_count,
        explain_skipped: opts.explain_skipped,
        syntactic_dead_code_keys,
        unscoped_base_keys: None,
        critical_entries: None,
        impact_closure: None,
        co_change_gaps: Vec::new(),
        brief_churn: None,
        brief_mutation_survivors: None,
        public_api_keys: None,
        public_api_consumers: None,
        public_api_signatures,
        partition_order: None,
        focus_facts: None,
        export_lines: None,
        search_gaps: None,
        test_reach: None,
        test_reach_base_exports: None,
        trace_provenance,
        internal_consumers: None,
        test_adjacency: None,
        package_importers: None,
        workspaces,
        retained_files: retained_files_for_cross_reference,
    }
}

/// Warn about filters for test-side rules, which find nothing in production
/// mode.
fn warn_test_side_filters_in_production(filters: &IssueFilters) {
    if filters.test_only_exports {
        eprintln!(
            "Warning: --test-only-exports finds nothing in production mode. A production run reports these exports as unused exports."
        );
    }
    if filters.low_signal_tests {
        eprintln!(
            "Warning: --low-signal-tests finds nothing in production mode because production mode skips test files."
        );
    }
}

/// Run analysis, filtering, and baseline handling. Returns results without printing.
#[expect(
    clippy::too_many_lines,
    reason = "check execution keeps pipeline ordering and stored identity handling explicit"
)]
pub fn execute_check(opts: &CheckOptions<'_>) -> Result<CheckResult, ExitCode> {
    let start = Instant::now();

    let mut config = process_clock::time(ProcessSpan::Config, || prepare_check_config(opts))?;
    validate_effective_type_aware_options(opts, config.type_aware.enabled)?;
    validate_effective_type_aware_output(opts.output, config.type_aware.enabled)?;
    if config.production && !opts.quiet {
        warn_test_side_filters_in_production(opts.filters);
    }

    let ws_roots = filtering::resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        &config.workspace_patterns,
        opts.output,
    )?;
    let ws_roots =
        fallow_engine::workspace_scope::WorkspaceScope::with_root(ws_roots, opts.scope.as_ref());

    let resolved_changed_files: Option<rustc_hash::FxHashSet<std::path::PathBuf>>;
    let changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>> =
        if let Some(git_ref) = opts.changed_since {
            if let Some(files) = opts.changed_files {
                crate::requests::record_changed_since_applied(git_ref, files);
                Some(files)
            } else {
                resolved_changed_files = process_clock::time(ProcessSpan::Git, || {
                    crate::requests::resolve_changed_since(opts.root, git_ref)
                });
                resolved_changed_files.as_ref()
            }
        } else {
            None
        };

    let mut data =
        process_clock::time(ProcessSpan::Analysis, || run_check_analysis(opts, &config))?;
    let _post_analysis = process_clock::start(ProcessSpan::PostAnalysis);

    if let Err(code) = handle_trace_side_effects(opts, &config, &data) {
        // A focused trace / closure view exits here without building the full
        // CheckResult (where the normal path records find-state below). The full
        // analysis still ran, so record its find-state for telemetry on the
        // focused-success exit, keeping the DeadCode workflow's findings_present
        // populated regardless of the output view (issue #1650). A trace error
        // (exit 2) is a failed run and is left unset.
        if code == ExitCode::SUCCESS {
            crate::telemetry::note_result_count(data.results.total_issues());
        }
        return Err(code);
    }
    let unfiltered_unused_files = data.results.unused_files.clone();
    let mut finding_id_trace = opts.finding_ids.map(|filter| {
        fallow_engine::dead_code::FindingIdTrace::start(filter.clone(), &mut data.results)
    });

    let change_scope = process_clock::time(ProcessSpan::Git, || {
        fallow_engine::change_scope::ChangeScope::resolve(
            fallow_engine::change_scope::ChangeScopeRequest {
                owner: opts.change_scope_owner,
                global_ref: opts.changed_since.is_some(),
                files: changed_files,
                cache: Some(crate::requests::package_baseline_cache()),
                no_package_baselines: opts.no_package_baselines,
            },
            &config,
            &data.workspaces,
        )
    })
    .map_err(|err| emit_input_error(&format!("Workspace baseline error: {err}"), opts.output))?;
    crate::requests::warn_if_package_baselines_stood_down(&change_scope);

    apply_scope_filters(opts, &config, &mut data, ws_roots.as_ref(), &change_scope);

    apply_rules_and_filters(opts, &config, &mut data.results);
    if let Some(trace) = finding_id_trace.as_mut() {
        trace.end_stage(&mut data.results);
    }

    // Capture the pre-refinement dead-code keys so the audit gate can fall
    // back to identity-independent syntactic attribution when base and head
    // semantic identities differ. Must run after scope/rule filters and before
    // the refinement below mutates `data.results`.
    let syntactic_dead_code_keys = config
        .type_aware
        .enabled
        .then(|| fallow_api::audit_keys::dead_code_keys(&data.results, &config.root));
    let (type_aware, type_coupling, public_api_signatures) = if config.type_aware.enabled {
        let include_symbol_use = if opts.filters.any_active() {
            opts.filters.unused_exports
                || opts.filters.unused_types
                || opts.filters.unused_class_members
                || opts.filters.test_only_exports
                || opts.filters.stale_suppressions
        } else {
            fallow_config::any_symbol_use_rule_active(&config.rules)
        };
        let type_aware_projects = config
            .type_aware
            .projects
            .iter()
            .map(std::path::PathBuf::from)
            .collect::<Vec<_>>();
        let entry_points = data
            .trace_graph
            .as_ref()
            .map_or_else(Default::default, |graph| {
                fallow_engine::project_analysis::public_api_entry_points_for_graph(
                    graph,
                    &config,
                    &data.workspaces,
                )
            });
        let signature_paths =
            public_signatures::query_paths(opts.public_api_signatures, &entry_points);
        let reported_unused_files =
            std::mem::replace(&mut data.results.unused_files, unfiltered_unused_files);
        let outcome = fallow_api::refine_type_aware_results_with_signatures(
            &config,
            &mut data.results,
            &type_aware_projects,
            &entry_points.paths,
            include_symbol_use,
            config.rules.private_type_leaks != Severity::Off,
            opts.retain_modules_for_health,
            signature_paths.as_deref(),
        );
        let signature_root = config.root.clone();
        let signatures = |outcome: Option<&mut fallow_api::SemanticDeadCodeOutcome>| {
            let paths = signature_paths.as_deref();
            PublicApiSignatures::from_outcome(outcome, paths, &entry_points, &signature_root)
        };
        data.results.unused_files = reported_unused_files;
        match outcome {
            Ok(outcome) => outcome.map_or_else(
                || (None, None, signatures(None)),
                |mut outcome| {
                    let signatures = signatures(Some(&mut outcome));
                    (Some(outcome.type_aware), outcome.type_coupling, signatures)
                },
            ),
            Err(error) => {
                let meta = crate::type_aware_degrade::degrade_dead_code(
                    &error,
                    &mut config,
                    opts.quiet,
                    opts.output,
                )?;
                // `degrade_or_fail` already put this on stderr, honoring
                // `--quiet`. Copying it into the outcome would print the same
                // sentence a second time from `print_type_aware_warnings`,
                // which has no quiet or format guard. The warning still travels
                // in `meta` for `_meta.type_aware.warnings`.
                (
                    Some(fallow_api::TypeAwareOutcome {
                        meta,
                        warnings: Vec::new(),
                    }),
                    None,
                    PublicApiSignatures::from_degraded(
                        signature_paths.as_deref(),
                        &entry_points,
                        &signature_root,
                    ),
                )
            }
        }
    } else {
        (None, None, PublicApiSignatures::Absent)
    };
    if config.type_aware.enabled {
        // Reconciliation can add findings anywhere in the project, such as
        // private-type leaks. Every scope filter (workspace, change scope,
        // diff, file list) narrows the final result, so they run again over
        // the refined set. They only remove findings, so this pass keeps what
        // the first pass kept. The first pass only saves sidecar work.
        apply_scope_filters(opts, &config, &mut data, ws_roots.as_ref(), &change_scope);
        // Reconciliation can add findings a syntactic pass never produced, so
        // effective severities are resolved once more over the refined set.
        // The pass removes findings and writes each gate severity again, so a
        // run that reconciled nothing is unchanged. It also resets the
        // --fail-on-issues promotion, which is applied again below. Mirrors
        // EditorAnalysisSession, which keeps the CLI and the editor reporting
        // the same set for an overridden path.
        rules::apply_rules(&mut data.results, &config);
        if opts.fail_on_issues {
            rules::promote_finding_warns(&mut data.results, &config);
        }
    }
    // Type-aware refinement is analysis, not a filter: a finding it removes
    // is gone. Only the baseline stage below counts as filtering again.
    if let Some(trace) = finding_id_trace.as_mut() {
        trace.start_stage(&mut data.results);
    }
    let elapsed = start.elapsed();
    let analysis_identity = type_aware
        .as_ref()
        .and_then(|outcome| outcome.meta.identity.clone())
        .unwrap_or_default();
    refuse_degraded_baseline_saves(opts, type_aware.as_ref())?;

    let baseline_staleness = handle_baseline(
        &mut data.results,
        &BaselineIo {
            save_path: opts.save_baseline,
            load_path: opts.baseline,
            load_flag: opts.baseline_flag,
            bare_run: opts.bare_run,
            command: opts.surface.command(),
            config: &config,
            quiet: opts.quiet,
            output: opts.output,
            analysis_identity: &analysis_identity,
            scope_reasons: baseline_scope_reasons(opts, &config, &change_scope),
            filters: opts.filters,
            selectors: &opts.surface.replay_selectors(opts.filters),
            production: opts.run.production(),
        },
    )?;

    // The bare `--only architecture` / `--skip architecture` selection narrows
    // the report only. Health keeps the findings a run without it would see.
    let health_results = select_architecture_findings(opts.filters, &mut data.results);

    let syntactic_fallback = type_aware
        .as_ref()
        .is_some_and(|outcome| outcome.meta.identity.is_none());
    let regression_outcome = resolve_check_regression(
        opts,
        &config,
        &data.results,
        &analysis_identity,
        syntactic_fallback,
    )?;

    let finding_id_query = finding_id_trace.map(|mut trace| {
        trace.end_stage(&mut data.results);
        trace.finish(
            &mut data.results,
            &config,
            finding_id_run_reasons(opts, &config, &change_scope),
        )
    });

    Ok(complete_check_execution(CheckCompletionInput {
        package_baselines: change_scope.package_baselines(),
        opts,
        config,
        data,
        elapsed,
        regression_outcome,
        baseline_staleness,
        type_aware,
        type_coupling,
        public_api_signatures,
        syntactic_dead_code_keys,
        finding_id_query,
        health_results,
    }))
}

/// Split the type-aware outcome into the dead-code metadata, the health
/// type-coupling metadata (when piggybacked on the same batch), and warnings.
///
/// When dead code requested no semantic capabilities of its own (all
/// symbol-use rules and `private-type-leaks` are off), `meta.identity` is
/// `None` and the dead-code metadata stays `None`, matching a standalone
/// dead-code run so `--type-aware-require complete` evaluates only health.
fn split_type_aware_outcome(
    type_aware: Option<fallow_api::TypeAwareOutcome>,
    type_coupling: Option<fallow_types::semantic::TypeCouplingReport>,
    config: &ResolvedConfig,
) -> (
    Option<fallow_types::envelope::TypeAwareMeta>,
    Option<fallow_types::envelope::TypeAwareMeta>,
    Vec<String>,
) {
    let Some(outcome) = type_aware else {
        return (None, None, Vec::new());
    };
    let required = Some(config.type_aware.require.into());
    let mut meta = outcome.meta;
    meta.required_completeness = required;
    let coupling_meta =
        type_coupling.map(|report| extract_health_type_coupling_meta(&meta, report));
    let coupling_only = coupling_meta.is_some() && meta.identity.is_none();
    let dead_code_meta = (!coupling_only).then_some(meta);
    (dead_code_meta, coupling_meta, outcome.warnings)
}

fn extract_health_type_coupling_meta(
    base: &fallow_types::envelope::TypeAwareMeta,
    report: fallow_types::semantic::TypeCouplingReport,
) -> fallow_types::envelope::TypeAwareMeta {
    let mut meta = base.clone();
    meta.identity = Some(report.identity.clone());
    meta.queries.retain(|query| {
        query.capability == fallow_types::semantic::SemanticCapability::TypeCoupling
    });
    meta.candidate_decisions.clear();
    meta.symbol_traces.clear();
    meta.api_surface = None;
    meta.symbol_impacts.clear();
    meta.type_coupling = Some(report);
    meta.candidate_count = 0;
    meta.confirmed_used_count = 0;
    meta.contract_preserved_count = 0;
    meta.no_static_references_count = 0;
    meta.fix_eligible_count = 0;
    meta.unresolved_count = 0;
    meta.abstained_count = 0;
    meta.abstention_reasons = fallow_types::envelope::TypeAwareAbstentionCounts::default();
    for project in &mut meta.projects {
        project.candidate_count = 0;
        project.confirmed_used_count = 0;
        project.contract_preserved_count = 0;
        project.no_static_references_count = 0;
        project.fix_eligible_count = 0;
        project.unresolved_count = 0;
        project.abstained_count = 0;
        project.abstain_reason = None;
    }
    meta.warning_count = 0;
    meta.warnings.clear();
    meta
}

/// Apply the architecture selection of the run. Returns the results before the
/// selection when it removed a finding type, for the health input.
fn select_architecture_findings(
    filters: &IssueFilters,
    results: &mut AnalysisResults,
) -> Option<AnalysisResults> {
    if filters.architecture_selection == ArchitectureSelection::All {
        return None;
    }
    let unselected = results.clone();
    filters.architecture_selection.apply(results);
    Some(unselected)
}

/// The options of this run that can hide a finding without a fix: every
/// scope channel of the baseline note, plus the baseline itself.
fn finding_id_run_reasons(
    opts: &CheckOptions<'_>,
    config: &ResolvedConfig,
    change_scope: &fallow_engine::change_scope::ChangeScope,
) -> Vec<fallow_output::FindingIdQueryReason> {
    let mut reasons: Vec<fallow_output::FindingIdQueryReason> =
        baseline_scope_reasons(opts, config, change_scope)
            .iter()
            .map(Into::into)
            .collect();
    if opts.baseline.is_some() {
        reasons.push(fallow_output::FindingIdQueryReason::Baseline);
    }
    reasons
}

fn validate_effective_type_aware_options(
    opts: &CheckOptions<'_>,
    enabled: bool,
) -> Result<(), ExitCode> {
    if enabled {
        return Ok(());
    }
    if opts.type_aware_require.is_some() {
        return Err(emit_input_error(
            TYPE_AWARE_REQUIRE_DISABLED_MESSAGE,
            opts.output,
        ));
    }
    if opts.trace_opts.symbol_impact.is_some() {
        return Err(emit_input_error(
            "--symbol-impact requires --type-aware, FALLOW_TYPE_AWARE=1, or typeAware.enabled in config",
            opts.output,
        ));
    }
    Ok(())
}

fn validate_effective_type_aware_output(
    output: fallow_config::OutputFormat,
    enabled: bool,
) -> Result<(), ExitCode> {
    if enabled
        && !matches!(
            output,
            fallow_config::OutputFormat::Human
                | fallow_config::OutputFormat::Json
                | fallow_config::OutputFormat::Sarif
                | fallow_config::OutputFormat::Compact
                | fallow_config::OutputFormat::Markdown
                | fallow_config::OutputFormat::CodeClimate
                | fallow_config::OutputFormat::PrCommentGithub
                | fallow_config::OutputFormat::PrCommentGitlab
                | fallow_config::OutputFormat::ReviewGithub
                | fallow_config::OutputFormat::ReviewGitlab
        )
    {
        return Err(emit_input_error(
            "type-aware analysis supports human, JSON, SARIF, compact, markdown, CodeClimate, PR-comment, and review output; pair presentation formats with the JSON artifact to preserve semantic provenance",
            output,
        ));
    }
    Ok(())
}

pub struct PrintCheckOptions {
    pub quiet: bool,
    pub explain: bool,
    pub regression_json: bool,
    pub group_by: Option<report::OwnershipResolver>,
    pub top: Option<usize>,
    pub summary: bool,
    pub summary_heading: bool,
    pub show_explain_tip: bool,
    pub type_aware_scope: Option<&'static str>,
    pub json_style: crate::json_style::JsonStyle,
    /// Evaluate the `parse-error` gate in this print. True only on the
    /// standalone `dead-code` run when the gate is armed; `audit` and the bare
    /// run evaluate the gate over all their sections themselves.
    pub fail_on_parse_error: bool,
    /// Print the stderr line that names the gates behind a non-zero exit. False
    /// when the caller owns the exit code, as `audit` does, or prints one line
    /// for all its sections, as the bare run does.
    pub exit_reason: bool,
    /// Where the human report renders the architecture findings.
    pub architecture_layout: report::ArchitectureLayout,
}

struct PreparedPrintCheck<'a> {
    /// The severity rule's verdict, evaluated once. Both the published
    /// `error-severity-findings` entry and the exit code read this, so the
    /// single-source claim is structural rather than two calls that happen to
    /// agree, and the findings arrays are walked once instead of twice.
    has_error_severity: bool,
    /// The `parse-error` gate, when this print evaluates it. The envelope
    /// entry and the exit code both read it.
    parse_error: Option<fallow_output::GateOutcome>,
    report_ctx: report::ReportContext<'a>,
    regression_json: bool,
    quiet: bool,
    exit_reason: bool,
}

fn prepare_print_check(result: &CheckResult, opts: PrintCheckOptions) -> PreparedPrintCheck<'_> {
    let effective_rules = effective_check_rules(result);
    let error_findings = rules::count_error_severity_issues(
        &result.results,
        &effective_rules,
        Some(&result.config),
        result.fail_on_issues,
    );
    let has_error_severity = error_findings > 0;
    let baseline_staleness = envelope_baseline_staleness(result);
    let degraded_files =
        crate::gates::parse_degraded_files(&result.config.root, &result.workspace_diagnostics);
    // The config holds the armed state on every route, also on `audit` and the
    // bare run, which own the gate themselves. The status line reads it there
    // too, so no route prints a clean line above a failed gate.
    let failed_parse_files = if result.config.fail_on_parse_error {
        degraded_files.len()
    } else {
        0
    };
    let parse_error =
        crate::gates::parse_error_outcome(opts.fail_on_parse_error, true, &degraded_files);
    let gate_outcomes = crate::gates::check_gate_outcomes(&crate::gates::CheckGateInputs {
        error_findings,
        regression: result.regression.as_ref(),
        baseline_staleness: baseline_staleness.as_ref(),
        fail_on_stale_baseline: result.fail_on_stale_baseline,
        type_aware_require: result.config.type_aware.require,
        type_aware_meta: result.type_aware_meta.as_ref(),
        type_aware_sidecar_missing: result.config.semantic_refinable_capped,
        parse_error: parse_error.clone(),
    });
    PreparedPrintCheck {
        has_error_severity,
        parse_error,
        report_ctx: report::ReportContext {
            package_baselines: &result.package_baselines,
            root: &result.config.root,
            rules: &result.config.rules,
            workspace_diagnostics: &result.workspace_diagnostics,
            elapsed: result.elapsed,
            quiet: opts.quiet,
            explain: opts.explain,
            type_aware: result.type_aware_meta.as_ref(),
            type_aware_scope: opts.type_aware_scope,
            group_by: opts.group_by,
            top: opts.top,
            summary: opts.summary,
            summary_heading: opts.summary_heading,
            show_explain_tip: opts.show_explain_tip,
            baseline_matched: result.baseline_matched,
            baseline_staleness,
            finding_id_query: result.finding_id_query.clone(),
            gate_outcomes,
            failed_parse_files,
            config_fixable: result.config_fixable,
            skip_score_and_trend: false,
            css_requested: false,
            json_style: opts.json_style,
            include_fragments: true,
            architecture_layout: opts.architecture_layout,
        },
        regression_json: opts.regression_json,
        quiet: opts.quiet,
        exit_reason: opts.exit_reason,
    }
}

pub fn effective_check_rules(result: &CheckResult) -> RulesConfig {
    if result.fail_on_issues {
        rules::strict_rules(&result.config)
    } else {
        result.config.rules.clone()
    }
}

/// Print check results and return appropriate exit code.
pub fn print_check_result(result: &CheckResult, opts: PrintCheckOptions) -> ExitCode {
    let mut prepared = prepare_print_check(result, opts);
    let regression = if prepared.regression_json {
        result.regression.as_ref()
    } else {
        None
    };
    report::write_json_file(&mut prepared.report_ctx, |ctx| {
        report::print_results(&result.results, ctx, OutputFormat::Json, regression)
    });
    let report_code = report::print_results(
        &result.results,
        &prepared.report_ctx,
        result.config.output,
        regression,
    );
    if report_code != ExitCode::SUCCESS {
        return report_code;
    }

    print_type_aware_summary(result);
    print_type_aware_warnings(result, prepared.quiet);

    // Every gate is evaluated before any of them returns, so none can swallow
    // another's stderr line. The baseline gate is why: its condition appears in
    // no output format, so a run that exits 1 for a type-aware or regression
    // failure would otherwise leave an opted-in stale baseline unmentioned.
    // Evaluation order, and with it the order the lines print, is unchanged,
    // and so is exit precedence.
    let type_aware_failed = type_aware_completeness_failed(result, prepared.quiet);
    let regression_failed = check_regression_failed(result.regression.as_ref(), prepared.quiet);

    print_load_data_key_abstain_note(result, prepared.quiet);
    print_unused_component_props_exempted_note(result, prepared.quiet);
    print_unmatched_config_pattern_notes(result, prepared.quiet);
    print_finding_id_query_note(result, prepared.quiet);

    let stale_baseline_failed = crate::baseline_gate::gate_failed(
        result.baseline_staleness.as_ref(),
        result.fail_on_stale_baseline,
        fallow_engine::baseline::BaselineKind::DeadCode,
        &result.config.root,
    );
    let parse_error_failed = prepared
        .parse_error
        .as_ref()
        .is_some_and(fallow_output::GateOutcome::fails_run);
    if let Some(outcome) = prepared.parse_error.as_ref().filter(|_| parse_error_failed) {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }

    let code = [
        gate_failed_exit_code(GateName::TypeAwareRequire, type_aware_failed),
        gate_failed_exit_code(GateName::Regression, regression_failed),
        gate_failed_exit_code(GateName::StaleBaseline, stale_baseline_failed),
        gate_failed_exit_code(GateName::ParseError, parse_error_failed),
        gate_failed_exit_code(GateName::ErrorSeverityFindings, prepared.has_error_severity),
    ]
    .into_iter()
    .max()
    .unwrap_or(0);
    if prepared.exit_reason {
        crate::gates::print_exit_reason(&crate::gates::ExitReason {
            gates: prepared.report_ctx.gate_outcomes.as_ref(),
            code,
            fail_on_issues: result.fail_on_issues,
            quiet: prepared.quiet,
            output: result.config.output,
            own_lines: if prepared.quiet {
                &[]
            } else {
                &crate::gates::LOUD_CHECK_GATES
            },
        });
    }
    crate::exit_codes::run_exit_code([code])
}

/// This run's view of the loaded baseline, in the shape the JSON envelope
/// publishes as `baseline_staleness`.
///
/// `None` when no baseline was loaded, which is what keeps the key off the wire
/// for every run that does not use one.
fn envelope_baseline_staleness(result: &CheckResult) -> Option<fallow_output::BaselineStaleness> {
    result
        .baseline_staleness
        .as_ref()
        .map(|loaded| loaded.to_envelope(0))
}

fn type_aware_completeness_failed(result: &CheckResult, quiet: bool) -> bool {
    if !type_aware_completeness_incomplete(result) {
        return false;
    }
    if !quiet {
        eprintln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                "Type-aware completeness gate failed because semantic analysis was unavailable or partial."
            )
        );
    }
    true
}

/// Whether the type-aware completeness gate of this dead-code result fails.
/// When the run is not quiet, the print states the failure on its own line.
pub fn type_aware_completeness_incomplete(result: &CheckResult) -> bool {
    result.config.type_aware.require == fallow_config::TypeAwareRequire::Complete
        && result
            .type_aware_meta
            .as_ref()
            .is_some_and(|meta| crate::report::ci::required_type_aware_incomplete(Some(meta)))
}

fn print_type_aware_warnings(result: &CheckResult, quiet: bool) {
    if quiet {
        return;
    }
    for warning in &result.type_aware_warnings {
        eprintln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                format_args!("Type-aware: {warning}")
            )
        );
    }
}

fn check_regression_failed(outcome: Option<&RegressionOutcome>, quiet: bool) -> bool {
    let Some(outcome) = outcome else {
        return false;
    };
    if !quiet {
        regression::print_regression_outcome(outcome);
    }
    outcome.is_failure()
}

fn print_load_data_key_abstain_note(result: &CheckResult, quiet: bool) {
    if !result.results.unused_load_data_keys_global_abstain
        || quiet
        || !matches!(result.config.output, OutputFormat::Human)
    {
        return;
    }
    eprintln!(
        "Note: unused-load-data-key abstained project-wide (a whole-object use of \
         page.data / $page.data was seen; any returned key could be read reflectively)."
    );
}

/// Human-output note when `unusedComponentProps.ignorePattern` exempted at least
/// one prop this run. Closes the silent-no-op loop (a typo'd pattern matching
/// nothing prints nothing) and teaches that the match is on the LOCAL destructure
/// binding name (`_stage`), not the public prop name the finding would report.
fn print_unused_component_props_exempted_note(result: &CheckResult, quiet: bool) {
    if result.config.unused_component_props_ignore.is_none()
        || result.results.unused_component_props_exempted == 0
        || quiet
        || !matches!(result.config.output, OutputFormat::Human)
    {
        return;
    }
    let count = result.results.unused_component_props_exempted;
    let noun = if count == 1 { "prop" } else { "props" };
    eprintln!(
        "Note: {count} component {noun} exempted by unusedComponentProps.ignorePattern \
         (matched on the local binding name, e.g. _stage, not the public prop name)."
    );
}

/// Stderr notes for config patterns that matched nothing this run
/// (`ignoreFindings`, `ignoreDependencies`). A typo in a pattern is otherwise
/// a silent no-op.
///
/// The notes read `workspace_diagnostics[]`, the same entries the JSON output
/// carries, so the two outputs always name the same patterns. A format that
/// carries the entries in its document gets no stderr note.
fn print_unmatched_config_pattern_notes(result: &CheckResult, quiet: bool) {
    crate::report::config_pattern_text::print_stderr_notes(
        &result.workspace_diagnostics,
        result.config.output,
        quiet,
    );
}

/// Human output states the `--finding-id` answer, because an empty report
/// alone does not say whether a missing id is resolved or only hidden.
fn print_finding_id_query_note(result: &CheckResult, quiet: bool) {
    if quiet || !matches!(result.config.output, OutputFormat::Human) {
        return;
    }
    let Some(query) = result.finding_id_query.as_ref() else {
        return;
    };
    let verdict = if query.missing.is_empty() {
        String::new()
    } else if query.conclusive {
        "; missing ids are no longer reported".to_owned()
    } else {
        let reasons: Vec<&str> = query
            .inconclusive_reasons
            .iter()
            .map(|reason| reason.as_str())
            .collect();
        format!(
            "; not conclusive ({}), so a missing id can still exist",
            reasons.join(", ")
        )
    };
    eprintln!(
        "Finding ids: {} requested, {} found, {} missing{verdict}.",
        query.requested.len(),
        query.found.len(),
        query.missing.len()
    );
}

/// Point a human `fallow dead-code` run that reports an architecture finding at
/// `fallow architecture`. The line goes to stderr, so stdout stays the same.
fn print_architecture_hint(opts: &CheckOptions<'_>, results: &AnalysisResults) {
    use crate::report::colorize::Colorize;

    if opts.surface != CheckSurface::DeadCode
        || opts.quiet
        || !matches!(opts.output, OutputFormat::Human)
        || !report::has_architecture_findings(results)
    {
        return;
    }
    eprintln!("{}", ARCHITECTURE_HINT.dimmed());
}

pub fn run_check(opts: &CheckOptions<'_>) -> ExitCode {
    if let Some(code) = crate::baseline_gate::refuse_save_before_analysis(
        opts.save_baseline,
        fallow_engine::baseline::BaselineKind::DeadCode,
        opts.output,
    ) {
        return code;
    }
    let _probes =
        crate::combined::report_probes::begin(&crate::combined::report_probes::ProbeRequest {
            root: opts.root,
            // A trace view ends the run before the report; --performance still prints it.
            next_steps: if matches!(opts.output, OutputFormat::Json)
                && crate::report::suggestions::suggestions_enabled()
                && !opts.trace_opts.exits_before_report()
            {
                crate::combined::report_probes::NextStepsProbes::Full
            } else {
                crate::combined::report_probes::NextStepsProbes::None
            },
            head: false,
            snapshot_impact: true,
        });
    let result = match execute_check(opts) {
        Ok(r) => r,
        Err(code) => return code,
    };

    if !opts.quiet && matches!(opts.output, OutputFormat::Human) {
        crate::combined::print_entry_point_summary(&result.results);
    }
    crate::discovery_note::print_all_source_excluded_warning(
        &result.workspace_diagnostics,
        result.discovered_file_count,
        result.explain_skipped,
        opts.quiet,
        opts.output,
    );
    crate::discovery_note::print_default_ignore_exclusion_note(
        opts.root,
        &result.workspace_diagnostics,
        result.explain_skipped,
        opts.quiet,
        opts.output,
    );

    let resolver = match crate::build_ownership_resolver(
        opts.group_by,
        opts.root,
        result.config.codeowners.as_deref(),
        &result.config.workspace_patterns,
        opts.output,
    ) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let output_timer = process_clock::start(ProcessSpan::Output);
    let exit = print_check_result(
        &result,
        PrintCheckOptions {
            quiet: opts.quiet,
            explain: opts.explain,
            regression_json: true,
            group_by: resolver,
            top: opts.top,
            summary: opts.summary,
            summary_heading: true,
            show_explain_tip: true,
            type_aware_scope: None,
            json_style: opts.json_style,
            fail_on_parse_error: result.config.fail_on_parse_error,
            exit_reason: true,
            architecture_layout: match opts.surface {
                CheckSurface::DeadCode => report::ArchitectureLayout::Embedded,
                CheckSurface::Architecture(_) => report::ArchitectureLayout::Only,
            },
        },
    );
    print_architecture_hint(opts, &result.results);

    if opts.include_dupes {
        let Some(files) = result.retained_files.as_deref() else {
            return emit_input_error(
                "internal error: --include-dupes analysis did not retain discovered files",
                opts.output,
            );
        };
        output::run_cross_reference(&result.config, &result.results, files, opts.quiet);
    }
    drop(output_timer);

    // Printed last, so the process clock covers the report output as well.
    if opts.defer_performance
        && opts.trace_opts.performance
        && let Some(timings) = result.timings.as_ref()
    {
        report::print_performance(
            timings,
            process_clock::snapshot(),
            false,
            opts.output,
            opts.json_style,
        );
    }

    exit
}

/// Scope, output, and semantic compatibility inputs for baseline I/O.
struct BaselineIo<'a> {
    save_path: Option<&'a std::path::Path>,
    load_path: Option<&'a std::path::Path>,
    /// The argument that carried `load_path`, for the note about a baseline
    /// another command saved. `fallow audit` reads this command's baseline through
    /// `--dead-code-baseline`, so a fixed `--baseline` would name an argument that
    /// run does not accept.
    load_flag: &'a str,
    /// True for the dead-code sub-pass of bare `fallow`, see
    /// [`CheckOptions::bare_run`].
    bare_run: bool,
    /// The subcommand that runs, for the `recheck-baseline` next step and the
    /// regenerate hint. The baseline file format stays `dead-code`.
    command: &'static str,
    config: &'a ResolvedConfig,
    quiet: bool,
    output: OutputFormat,
    analysis_identity: &'a fallow_types::semantic::SemanticAnalysisIdentity,
    /// Which channels narrowed this run, so a whole-project baseline matches
    /// less of it for reasons that are not rot. Empty means whole-project. A
    /// save records this set.
    scope_reasons: fallow_output::BaselineScopeReasons,
    /// The issue-type filters of this run, to compare with a loaded file.
    filters: &'a IssueFilters,
    /// The selector flags of this run, for the regenerate hint.
    selectors: &'a [&'static str],
    /// The production mode of this run and its input, for the regenerate
    /// hint.
    production: &'a fallow_types::sourced::Sourced<bool>,
}

/// Save baseline and/or compare against an existing baseline.
///
/// Returns `Ok(None)` when no baseline was loaded, `Ok(Some(_))` with this
/// run's view of the loaded baseline, or `Err(ExitCode)` on fatal errors
/// (serialization or IO failure).
fn handle_baseline(
    results: &mut fallow_types::results::AnalysisResults,
    io: &BaselineIo<'_>,
) -> Result<Option<LoadedBaselineStaleness>, ExitCode> {
    if let Some(baseline_path) = io.save_path {
        save_baseline_file(results, baseline_path, io)?;
    }

    if let Some(baseline_path) = io.load_path {
        return load_and_compare_baseline(results, baseline_path, io).map(Some);
    }

    Ok(None)
}

mod baseline_scope;
use baseline_scope::baseline_scope_reasons;

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
