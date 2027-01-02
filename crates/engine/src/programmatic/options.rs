use super::{HealthSectionOptions, derive_health_sections};
use crate::health::HealthSectionFlags;
use std::path::{Path, PathBuf};

use crate::programmatic::AnalysisOptions;
use fallow_config::{DetectionMode, EmailMode};
use fallow_output::EffortEstimate;
use fallow_output::ProgrammaticError;
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{Rule, RuleSet, RuleSurface};
use fallow_types::trace_usage::DependencyUsageQuery;

/// Long names of the analysis-affecting global CLI flags that
/// [`AnalysisOptions`] mirrors for embedders.
///
/// A contract test in the CLI crate asserts this list stays in sync with the
/// clap globals, so drift between the CLI surface and the programmatic
/// options is caught at test time.
pub const COMMON_ANALYSIS_OPTION_FLAGS: &[&str] = &[
    "root",
    "config",
    "no-cache",
    "threads",
    "changed-since",
    "diff-file",
    "production",
    "workspace",
    "changed-workspaces",
    "explain",
    "allow-remote-extends",
];

/// Options for dead-code-oriented analyses.
#[derive(Debug, Clone, Default)]
pub struct DeadCodeOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Select individual rules or groups. An explicit empty inclusion list reports no findings.
    pub selection: Selection<RuleSet>,
    /// Restrict findings to these files when non-empty.
    pub files: Vec<PathBuf>,
    /// Also report unused exports declared in entry-point files.
    pub include_entry_exports: bool,
    /// Keep the export and member findings of unused files (`--show-cascade`).
    pub show_cascade: bool,
    /// Report only the findings with these `finding_id` values. The filter
    /// runs last, after the baseline, and the output then carries
    /// `finding_id_query`. Empty reports every finding. Only
    /// [`super::run_dead_code`] and [`super::run_dead_code_with_baseline`] accept it.
    pub finding_ids: Vec<String>,
}

/// Options for the analysis of `fallow architecture`: import cycles, boundary
/// violations and rule-pack policy violations.
///
/// Without a selection, report all architecture findings. With only
/// shared state enabled, return the inventory alone.
#[derive(Debug, Clone, Default)]
pub struct ArchitectureOptions {
    /// Include the optional advisory shared-state inventory.
    pub shared_state: bool,
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Restrict findings to these files when non-empty.
    pub files: Vec<PathBuf>,
    /// Include or exclude individual architecture rules.
    pub selection: Selection<RuleSet>,
}

impl ArchitectureOptions {
    /// Resolve within the architecture rules so an exclusion cannot add dead code.
    #[must_use]
    pub fn dead_code_filters(&self) -> RuleSet {
        let mut rules = if self.shared_state && self.selection == Selection::Default {
            RuleSet::empty()
        } else {
            self.selection
                .selected()
                .intersection(RuleSurface::Architecture.rules())
        };
        rules.insert_if(Rule::SharedState, self.shared_state);
        rules
    }

    /// The dead-code options that run this analysis.
    #[must_use]
    pub fn dead_code_options(&self) -> DeadCodeOptions {
        DeadCodeOptions {
            analysis: self.analysis.clone(),
            selection: Selection::Only(self.dead_code_filters()),
            files: self.files.clone(),
            include_entry_exports: false,
            show_cascade: false,
            finding_ids: Vec::new(),
        }
    }
}

/// Options for changed-code audit analysis.
#[derive(Debug, Clone, Default)]
pub struct AuditOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Git base reference for the changed-code comparison. `None` lets the
    /// audit detect a base itself.
    pub base: Option<String>,
    /// Force production mode for every audit domain.
    pub production: bool,
    /// Production override for the dead-code domain; `None` defers to config.
    pub production_dead_code: Option<bool>,
    /// Production override for the health domain; `None` defers to config.
    pub production_health: Option<bool>,
    /// Production override for the duplication domain; `None` defers to
    /// config.
    pub production_duplication: Option<bool>,
    /// Run the dead-code domain; `None` defers to `audit.deadCode` in config,
    /// which defaults to on. When off, the verdict comes from the domains that
    /// run.
    pub dead_code: Option<bool>,
    /// Run the health domain; `None` defers to `audit.health` in config,
    /// which defaults to on.
    pub health: Option<bool>,
    /// Run the duplication domain; `None` defers to `audit.duplication` in config,
    /// which defaults to on.
    pub duplication: Option<bool>,
    /// `Some(false)` skips CSS / styling analysis, as `--no-css` does. `None`
    /// and `Some(true)` defer to `audit.css` in config, which defaults to on.
    pub css: Option<bool>,
    /// Enable deep cross-file CSS analysis; `None` defers to `audit.cssDeep`
    /// in config, which defaults to on. It runs only when CSS analysis runs.
    pub css_deep: Option<bool>,
    /// Gate mode deciding which findings fail the audit; `None` defers to
    /// `audit.gate` in config, which defaults to `new-only`.
    pub gate: Option<fallow_config::AuditGate>,
    /// How a worsened complexity finding affects the verdict; `None` defers
    /// to `audit.worsened` in config, which defaults to `warn`.
    pub worsened: Option<fallow_config::AuditWorsened>,
    /// Fail the verdict on a `warn` finding that the gate counts; `None`
    /// defers to `audit.failOnFindings` in config, which defaults to off.
    pub fail_on_findings: Option<bool>,
    /// Gate complexity findings in test files like findings in other files;
    /// `None` defers to `audit.gateTestFiles` in config, which defaults to
    /// off.
    pub gate_test_files: Option<bool>,
    /// Fail the gate when a changed function exceeds this CRAP score.
    pub max_crap: Option<f64>,
    /// Test coverage report path for coverage-aware findings.
    pub coverage: Option<PathBuf>,
    /// Absolute path prefix the coverage report recorded its files under.
    pub coverage_root: Option<PathBuf>,
    /// Also report unused exports declared in entry-point files.
    pub include_entry_exports: bool,
    /// Keep the export and member findings of unused files (`--show-cascade`).
    pub show_cascade: bool,
    /// Runtime coverage capture merged into the audit.
    pub runtime_coverage: Option<PathBuf>,
    /// Minimum recorded invocations for a code path to count as hot.
    pub min_invocations_hot: u64,
    /// Trusted scoped approvals for config-locked guardrail weakenings.
    pub config_approvals: Vec<crate::diff_risk::approvals::ScopedConfigApproval>,
}

fallow_types::flag_set! {
    /// Flags for [`CombinedOptions`].
    pub struct CombinedFlags {
        /// Run the dead-code domain.
        DEAD_CODE,
        /// Run the duplication domain.
        DUPLICATION,
        /// Run the health domain.
        HEALTH,
        /// Also report unused exports declared in entry-point files.
        INCLUDE_ENTRY_EXPORTS,
        /// Keep the export and member findings of unused files (`--show-cascade`).
        SHOW_CASCADE,
    }
}

/// Options for bare combined analysis through the programmatic API.
#[derive(Debug, Clone)]
pub struct CombinedOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Production override of the dead-code domain. It wins over
    /// `analysis.production_override`; `None` uses that override, then the
    /// config.
    pub production_dead_code: Option<bool>,
    /// Production override of the health domain, as `production_dead_code`.
    pub production_health: Option<bool>,
    /// Production override of the duplication domain, as
    /// `production_dead_code`.
    pub production_duplication: Option<bool>,
    /// Flags for this request.
    pub flags: CombinedFlags,
    /// Options for the duplication domain.
    pub duplication_options: DuplicationOptions,
    /// Options for the health domain.
    pub health_options: ComplexityOptions,
    /// Host callback for the verified semantic companion used by health type coupling.
    pub companion: Option<super::gates::health::TypeCoupling>,
}

impl CombinedFlags {
    /// Run all three analysis domains with the default report settings.
    pub const ALL_DOMAINS: Self = Self::DEAD_CODE.with(Self::DUPLICATION).with(Self::HEALTH);
}

impl Default for CombinedOptions {
    fn default() -> Self {
        Self {
            analysis: AnalysisOptions::default(),
            production_dead_code: None,
            production_health: None,
            production_duplication: None,
            flags: CombinedFlags::ALL_DOMAINS,
            duplication_options: DuplicationOptions::default(),
            health_options: ComplexityOptions::default(),
            companion: None,
        }
    }
}

/// Options for changed-code decision-surface analysis.
#[derive(Debug, Clone, Default)]
pub struct DecisionSurfaceOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Git base reference for the changed-code comparison. `None` lets the
    /// analysis detect a base itself.
    pub base: Option<String>,
    /// Cap on the number of decisions surfaced.
    pub max_decisions: Option<usize>,
}

/// Options for feature-flag analysis.
#[derive(Debug, Clone, Default)]
pub struct FeatureFlagsOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Cap on the number of reported flags. With `retirement`, it also caps
    /// the retirement rows.
    pub top: Option<usize>,
    /// Retirement report options. `None` leaves the `retirement` block out.
    pub retirement: Option<FeatureFlagsRetirementOptions>,
}

/// Options of the flag retirement report, the `--retirement` mode of
/// `fallow flags`.
#[derive(Debug, Clone, Default)]
pub struct FeatureFlagsRetirementOptions {
    /// How to measure flag age.
    pub flag_age: fallow_types::flag_retirement::FlagAgeMode,
    /// Vendor flag export to read, like `--flag-state`.
    pub flag_state: Option<std::path::PathBuf>,
    /// Keep only rows with one of these reasons. Empty keeps all rows.
    pub reasons: Vec<fallow_types::flag_retirement::RetirementReason>,
    /// Row order.
    pub sort: crate::flag_retirement::RetirementSort,
    /// Keep only rows at least this many days old.
    pub min_age_days: Option<u64>,
    /// Report the flags older than this many days in `max_flag_age`.
    pub max_flag_age: Option<u64>,
}

/// Options for duplication analysis.
#[derive(Debug, Clone, Default)]
pub struct DuplicationOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Include or exclude duplication rules or groups. An empty inclusion selects no findings.
    pub selection: Selection<RuleSet>,
    /// Detection mode; `None` defers to the project config.
    pub mode: Option<DetectionMode>,
    /// Detect function-scoped near-miss clones in addition to exact clones.
    /// `None` defers to the project config.
    pub near: Option<bool>,
    /// Minimum number of tokens for a clone.
    pub min_tokens: Option<usize>,
    /// Minimum number of lines for a clone.
    pub min_lines: Option<usize>,
    /// Minimum number of occurrences before a clone group is reported.
    /// Values below 2 are silently treated as 2 by the engine-facing adapter.
    pub min_occurrences: Option<usize>,
    /// Maximum allowed duplication percentage (0 to 100) before the gate fails.
    /// Zero fails the gate for any positive percentage. `None` defers to the
    /// project config.
    pub threshold: Option<f64>,
    /// Report only the clone groups with instances in two or more directories. `None` defers to the project
    /// config.
    pub skip_local: Option<bool>,
    /// Omit clone instances whose path is a symlink or lies under a symlinked
    /// directory. `None` defers to the project config.
    pub ignore_symlinks: Option<bool>,
    /// Match clones across languages. `None` defers to the project config.
    pub cross_language: Option<bool>,
    /// Exclude module wiring from clone detection. `None` defers to the project
    /// config.
    pub ignore_imports: Option<bool>,
    /// Reporting and gating profile for test-only clone groups (`standard` or
    /// `report-only`). `None` defers to `duplication.tests.profile`.
    pub test_profile: Option<fallow_config::TestDuplicationProfile>,
    /// Cap on the number of reported clone groups.
    pub top: Option<usize>,
    /// Emit the verbatim source text on each clone instance. `None` keeps the
    /// text, matching `fallow duplication` without `--no-fragments`; `Some(false)`
    /// yields a location-only payload.
    pub include_fragments: Option<bool>,
}

/// Options for local advisory similar-code discovery.
#[derive(Debug, Clone, Default)]
pub struct SimilarCodeOptions {
    /// Shared project, config, cache, diff, and workspace options.
    pub analysis: AnalysisOptions,
    /// Model-specific cosine floor. `None` uses `similarCode.threshold`.
    pub threshold: Option<f64>,
    /// Minimum source lines per function. `None` uses
    /// `similarCode.minLines`.
    pub min_lines: Option<usize>,
    /// Cap on displayed candidates after the full bounded comparison.
    pub top: Option<usize>,
    /// Restrict work and reported pairs to those where at least one side matches
    /// one of these project-relative files. Deterministic background context is
    /// retained only within the bounded scoped comparison budget.
    pub files: Vec<PathBuf>,
    /// Exact companion binary resolved and signature-verified by an official
    /// distribution adapter such as the Node loader. `None` uses trusted
    /// sibling discovery. Project config, PATH commands, and remote providers
    /// must never populate this field.
    #[doc(hidden)]
    pub adapter_provider_path: Option<PathBuf>,
}

/// Options for one similar-code candidate inspection packet.
#[derive(Debug, Clone)]
pub struct SimilarCodeInspectOptions {
    /// Shared project and configuration options used only for source validation
    /// and deterministic enrichment. Inspect never reruns provider retrieval.
    pub analysis: AnalysisOptions,
    /// Bounded candidate handoff selected from the original discovery output.
    pub snapshot: fallow_output::SimilarCodeCandidateSnapshot,
}

/// Options for export trace analysis.
#[derive(Debug, Clone, Default)]
pub struct TraceExportOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Path of the module that declares the export.
    pub file: String,
    /// Name of the export to trace.
    pub export_name: String,
}

/// Options for file trace analysis.
#[derive(Debug, Clone, Default)]
pub struct TraceFileOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Path of the file to trace.
    pub file: String,
}

/// Options for shortest-import-path trace analysis.
#[derive(Debug, Clone, Default)]
pub struct TraceImportPathOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Path of the module the walk starts from.
    pub from: String,
    /// Path of the module the walk is looking for.
    pub to: String,
    /// Follow only static imports that carry a runtime value, so the route
    /// explains why `to` loads before `from` runs.
    pub eager_only: bool,
}

/// Options for stack-trace frame resolution.
#[derive(Debug, Clone, Default)]
pub struct TraceErrorOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// The runtime stack trace, verbatim.
    pub trace: String,
    /// Where the trace came from, reported back as the payload's `source`.
    pub source: String,
}

/// Options for dependency trace analysis.
#[derive(Debug, Clone, Default)]
pub struct TraceDependencyOptions {
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Package whose importers are traced.
    pub package_name: String,
    /// The per-specifier usage to report. `None` keeps the output equal to
    /// `fallow dead-code --trace-dependency`, with no `usage` object.
    pub usage: Option<DependencyUsageQuery>,
}

/// Duplicate-code trace target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceCloneTarget {
    /// Select the clone group covering this file and line.
    Location {
        /// Path of the file containing the clone instance.
        file: String,
        /// One-based line inside the clone instance.
        line: usize,
    },
    /// Select the clone group by its fingerprint.
    Fingerprint(String),
}

/// Options for duplicate-code trace analysis.
#[derive(Debug, Clone)]
pub struct TraceCloneOptions {
    /// Duplication options controlling detection before the trace.
    pub duplication: DuplicationOptions,
    /// Clone group to trace.
    pub target: TraceCloneTarget,
}

/// Sort criteria for complexity findings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComplexitySort {
    /// Sort by cyclomatic complexity (default).
    #[default]
    Cyclomatic,
    /// Sort by cognitive complexity.
    Cognitive,
    /// Sort by function length in lines.
    Lines,
    /// Sort by finding severity.
    Severity,
}

/// Privacy mode for ownership-aware hotspot output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OwnershipEmailMode {
    /// Show the raw email address as it appears in git history.
    Raw,
    /// Show only the local part before the `@` (default).
    #[default]
    Handle,
    /// Show a stable non-cryptographic pseudonym derived from the raw email.
    Anonymized,
}

/// Effort filter for refactoring targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetEffort {
    /// Low estimated refactoring effort.
    Low,
    /// Medium estimated refactoring effort.
    Medium,
    /// High estimated refactoring effort.
    High,
}

fallow_types::flag_set! {
    /// Flags for [`ComplexityOptions`].
    pub struct ComplexityFlags {
        /// Keep complexity findings for the audit comparison with the change base.
        AUDIT_NEW_ONLY,
        /// Include the per-metric complexity breakdown with each finding.
        COMPLEXITY_BREAKDOWN,
        /// Request the complexity findings section.
        COMPLEXITY,
        /// Request the per-file score section.
        FILE_SCORES,
        /// Request the coverage-gap section.
        COVERAGE_GAPS,
        /// Let an enabled coverage rule of the config report coverage
        /// gaps, also when the options request other sections. Without a
        /// requested section the rule always does so. The combined run sets it,
        /// as bare `fallow` does.
        CONFIG_ACTIVATES_COVERAGE_GAPS,
        /// Request the churn hotspot section.
        HOTSPOTS,
        /// Include ownership data with hotspots; implies the hotspot section.
        OWNERSHIP,
        /// Request the refactoring targets section.
        TARGETS,
        /// Include CSS / styling health.
        CSS,
        /// Enable deep cross-file CSS analysis.
        CSS_DEEP,
        /// Request the overall health score.
        SCORE,
        /// The coverage map was recorded against a different checkout of this
        /// project, so function line numbers may have drifted arbitrarily.
        /// Set internally by the audit base-worktree pass; leave `false` for
        /// same-checkout coverage.
        COVERAGE_RELOCATED,
    }
}

/// Options for complexity / health analysis.
#[derive(Debug, Clone, Default)]
pub struct ComplexityOptions {
    /// Rule codes selected before baselines and gates.
    pub selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    /// Runtime observations and thresholds for the signed coverage provider.
    pub runtime_coverage: Option<crate::health::RuntimeCoverageOptions>,
    /// Shared analysis options.
    pub analysis: AnalysisOptions,
    /// Override for the cyclomatic complexity threshold.
    pub max_cyclomatic: Option<u16>,
    /// Override for the cognitive complexity threshold.
    pub max_cognitive: Option<u16>,
    /// Override for the CRAP score threshold.
    pub max_crap: Option<f64>,
    /// Override for the file-length threshold in physical lines. `0` turns
    /// the check off.
    pub max_file_lines: Option<u32>,
    /// Cap on the number of reported findings.
    pub top: Option<usize>,
    /// Sort order for complexity findings.
    pub sort: ComplexitySort,
    /// Flags for this request.
    pub flags: ComplexityFlags,
    /// Email privacy mode for ownership output; implies ownership when set.
    pub ownership_emails: Option<OwnershipEmailMode>,
    /// Filter refactoring targets by estimated effort; implies the targets
    /// section when set.
    pub effort: Option<TargetEffort>,
    /// Git time window (for example `30d`) for churn-based sections.
    pub since: Option<String>,
    /// Minimum commit count for a file to count as a hotspot.
    pub min_commits: Option<u32>,
    /// Test coverage report path for coverage-aware sections.
    pub coverage: Option<PathBuf>,
    /// Absolute path prefix the coverage report recorded its files under.
    pub coverage_root: Option<PathBuf>,
}

/// Health threshold overrides accepted by the programmatic API.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ComplexityThresholdOverrides {
    /// Override for the cyclomatic complexity threshold.
    pub max_cyclomatic: Option<u16>,
    /// Override for the cognitive complexity threshold.
    pub max_cognitive: Option<u16>,
    /// Override for the CRAP score threshold.
    pub max_crap: Option<f64>,
    /// Override for the file-length threshold in physical lines.
    pub max_file_lines: Option<u32>,
}

/// Coverage inputs accepted by the programmatic API.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComplexityCoverageInputs<'a> {
    /// Test coverage report path.
    pub coverage: Option<&'a Path>,
    /// Absolute path prefix the coverage report recorded its files under.
    pub coverage_root: Option<&'a Path>,
    /// The coverage map was recorded against a different checkout of this
    /// project; tolerate arbitrary line drift for unambiguous name matches.
    pub coverage_relocated: bool,
}

fallow_types::flag_set! {
    /// Input for deriving effective programmatic complexity sections.
    pub struct ComplexitySectionOptions {
        /// Select the semantic coupling section.
        TYPE_COUPLING,
        /// Include shallow directories.
        SHALLOW_DIRECTORIES,
        /// Compute the score for a minimum score gate.
        SCORE_GATE,
        /// Collect the inputs for a health snapshot.
        SNAPSHOT_REQUESTED,
        /// Compute the trend against a snapshot.
        TREND,
        /// The complexity findings section was requested.
        COMPLEXITY,
        /// The per-file score section was requested.
        FILE_SCORES,
        /// The coverage-gap section was requested.
        COVERAGE_GAPS,
        /// The churn hotspot section was requested.
        HOTSPOTS,
        /// Ownership data was requested; implies the hotspot section.
        OWNERSHIP,
        /// The refactoring targets section was requested.
        TARGETS,
        /// CSS / styling health was requested.
        CSS,
        /// The overall health score was requested.
        SCORE,
    }
}

fallow_types::flag_set! {
    /// Derived section selection for programmatic health / complexity runs.
    pub struct DerivedComplexityOptions {
        /// Include shallow directories.
        SHALLOW_DIRECTORIES,
        /// At least one section was explicitly requested.
        ANY_SECTION,
        /// Emit the complexity findings section.
        COMPLEXITY,
        /// Compute the per-file score section.
        FILE_SCORES,
        /// Emit the coverage-gap section.
        COVERAGE_GAPS,
        /// Compute the churn hotspot section.
        HOTSPOTS,
        /// Include ownership data with hotspots.
        OWNERSHIP,
        /// Emit the refactoring targets section.
        TARGETS,
        /// Compute full inputs even for sections that are not emitted.
        FORCE_FULL,
        /// Only the score should be printed.
        SCORE_ONLY_OUTPUT,
        /// Compute the overall health score.
        SCORE,
    }
}

/// Normalized programmatic complexity / health inputs owned by `fallow-engine`.
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexityRunOptions<'a> {
    /// Complexity threshold overrides.
    pub thresholds: ComplexityThresholdOverrides,
    /// Cap on the number of reported findings.
    pub top: Option<usize>,
    /// Sort order for complexity findings.
    pub sort: ComplexitySort,
    /// Include the per-metric complexity breakdown with each finding.
    pub complexity_breakdown: bool,
    /// Derived effective section selection.
    pub sections: DerivedComplexityOptions,
    /// Email privacy mode for ownership output.
    pub ownership_emails: Option<OwnershipEmailMode>,
    /// Filter refactoring targets by estimated effort.
    pub effort: Option<TargetEffort>,
    /// Include CSS / styling health.
    pub css: bool,
    /// Enable deep cross-file CSS analysis.
    pub css_deep: bool,
    /// Git time window (for example `30d`) for churn-based sections.
    pub since: Option<&'a str>,
    /// Minimum commit count for a file to count as a hotspot.
    pub min_commits: Option<u32>,
    /// Test coverage inputs.
    pub coverage_inputs: ComplexityCoverageInputs<'a>,
}

/// Build the process-global Rayon pool with the [`crate::thread_pool::WORKER_STACK_SIZE`] stack
/// and `threads` workers, bounded by [`crate::thread_pool::MAX_THREADS`]. Zero threads selects
/// the bounded host parallelism (`1..=MAX_THREADS`).
///
/// A process that runs analysis outside
/// [`super::ProgrammaticAnalysisContext::install`] calls this once at startup, before
/// any parallel work. Returns `false` when `threads` exceeds
/// [`crate::thread_pool::MAX_THREADS`], when the global pool already exists, or
/// when a worker thread cannot start. Rayon then keeps its default pool.
pub fn configure_global_analysis_pool(threads: usize) -> bool {
    crate::thread_pool::try_init_rayon_pool(threads).is_ok()
}

/// Derive effective programmatic health / complexity section flags.
#[must_use]
pub fn derive_complexity_sections(options: &ComplexitySectionOptions) -> DerivedComplexityOptions {
    let requested_hotspots = options.contains(ComplexitySectionOptions::HOTSPOTS)
        || options.contains(ComplexitySectionOptions::OWNERSHIP);
    let sections = derive_health_sections(&HealthSectionOptions {
        flags: fallow_types::flag_set!(HealthSectionFlags {
            SHALLOW_DIRECTORIES: options.contains(ComplexitySectionOptions::SHALLOW_DIRECTORIES),
            SCORE_GATE: options.contains(ComplexitySectionOptions::SCORE_GATE),
            SNAPSHOT_REQUESTED: options.contains(ComplexitySectionOptions::SNAPSHOT_REQUESTED),
            TREND: options.contains(ComplexitySectionOptions::TREND),
            COMPLEXITY: options.contains(ComplexitySectionOptions::COMPLEXITY),
            FILE_SCORES: options.contains(ComplexitySectionOptions::FILE_SCORES),
            COVERAGE_GAPS: options.contains(ComplexitySectionOptions::COVERAGE_GAPS),
            HOTSPOTS: requested_hotspots,
            TARGETS: options.contains(ComplexitySectionOptions::TARGETS),
            CSS: options.contains(ComplexitySectionOptions::CSS),
            SCORE: options.contains(ComplexitySectionOptions::SCORE),
        }),
        output: fallow_types::output_format::OutputFormat::Human,
    });

    let sections = super::gates::health::with_type_coupling(
        sections,
        options.contains(ComplexitySectionOptions::TYPE_COUPLING),
    );
    fallow_types::flag_set!(DerivedComplexityOptions {
        SHALLOW_DIRECTORIES: sections
            .contains(crate::health::DerivedHealthSections::SHALLOW_DIRECTORIES),
        ANY_SECTION: sections.contains(crate::health::DerivedHealthSections::ANY_SECTION),
        COMPLEXITY: sections.contains(crate::health::DerivedHealthSections::COMPLEXITY),
        FILE_SCORES: sections.contains(crate::health::DerivedHealthSections::FILE_SCORES),
        COVERAGE_GAPS: sections.contains(crate::health::DerivedHealthSections::COVERAGE_GAPS),
        HOTSPOTS: sections.contains(crate::health::DerivedHealthSections::HOTSPOTS),
        OWNERSHIP: options.contains(ComplexitySectionOptions::OWNERSHIP)
            && sections.contains(crate::health::DerivedHealthSections::HOTSPOTS),
        TARGETS: sections.contains(crate::health::DerivedHealthSections::TARGETS),
        FORCE_FULL: sections.contains(crate::health::DerivedHealthSections::FORCE_FULL),
        SCORE_ONLY_OUTPUT: sections
            .contains(crate::health::DerivedHealthSections::SCORE_ONLY_OUTPUT),
        SCORE: sections.contains(crate::health::DerivedHealthSections::SCORE),
    })
}

/// Derive effective programmatic health / complexity section flags.
#[must_use]
pub fn derive_complexity_options(options: &ComplexityOptions) -> DerivedComplexityOptions {
    derive_complexity_sections(&complexity_section_options(options))
}

/// Normalize public API complexity options into engine-owned run contracts.
#[must_use]
pub fn derive_complexity_run_options(options: &ComplexityOptions) -> ComplexityRunOptions<'_> {
    ComplexityRunOptions {
        thresholds: ComplexityThresholdOverrides {
            max_cyclomatic: options.max_cyclomatic,
            max_cognitive: options.max_cognitive,
            max_crap: options.max_crap,
            max_file_lines: options.max_file_lines,
        },
        top: options.top,
        sort: options.sort,
        complexity_breakdown: options
            .flags
            .contains(ComplexityFlags::COMPLEXITY_BREAKDOWN),
        sections: derive_complexity_options(options),
        ownership_emails: options.ownership_emails,
        effort: options.effort,
        css: options.flags.contains(ComplexityFlags::CSS),
        css_deep: options.flags.contains(ComplexityFlags::CSS_DEEP),
        since: options.since.as_deref(),
        min_commits: options.min_commits,
        coverage_inputs: ComplexityCoverageInputs {
            coverage: options.coverage.as_deref(),
            coverage_root: options.coverage_root.as_deref(),
            coverage_relocated: options.flags.contains(ComplexityFlags::COVERAGE_RELOCATED),
        },
    }
}

/// Validate a duplication `threshold` percentage at the programmatic boundary.
///
/// Rejects non-finite values and values outside `0.0..=100.0`, and normalizes
/// `-0.0` to `0.0`.
///
/// # Errors
///
/// Returns a structured programmatic error with exit code 2 when `threshold` is
/// non-finite or outside `0.0..=100.0`.
pub fn validate_duplication_threshold(
    threshold: Option<f64>,
) -> Result<Option<f64>, ProgrammaticError> {
    match threshold {
        Some(value) if !value.is_finite() || !(0.0..=100.0).contains(&value) => {
            Err(ProgrammaticError::new(
                format!(
                    "Invalid duplication threshold: must be a finite number between 0 and 100 (got {value})"
                ),
                2,
            )
            .with_code("FALLOW_INVALID_THRESHOLD")
            .with_context("duplication.threshold"))
        }
        Some(0.0) => Ok(Some(0.0)),
        other => Ok(other),
    }
}

/// Validate programmatic complexity / health inputs before invoking a concrete
/// runner.
///
/// These option contracts belong to the API boundary because NAPI and future
/// Rust embedders construct the same [`ComplexityOptions`] type.
///
/// A relative coverage path resolves against `analysis.root` (the cwd when
/// unset), exactly as the engine resolves it at read time, so a
/// project-relative `health.coverage` validates against the project and not
/// against the embedder's working directory.
///
/// The options carry no record of which layer supplied `coverage`, so the
/// path error's `context` is always `health.coverage`, whichever of the tool
/// parameter, `FALLOW_COVERAGE`, or the config field won
/// ([`crate::programmatic::coverage::resolve_coverage_inputs`] resolves that order). The
/// sibling root error names its layer because
/// [`crate::programmatic::coverage::CoverageInputError`] carries it.
///
/// # Errors
///
/// Returns a structured programmatic error when a coverage path does not exist
/// or when `coverage_root` is not an absolute prefix from the coverage data.
pub fn validate_complexity_options(options: &ComplexityOptions) -> Result<(), ProgrammaticError> {
    if let Some(path) = &options.coverage {
        let resolved = crate::health::scoring::resolve_relative_to_root(
            path,
            options.analysis.root.as_deref(),
        );
        if !resolved.exists() {
            return Err(ProgrammaticError::new(
                format!("coverage path does not exist: {}", resolved.display()),
                2,
            )
            .with_code("FALLOW_INVALID_COVERAGE_PATH")
            .with_context("health.coverage"));
        }
    }
    if let Err(message) =
        crate::health::validate_coverage_root_absolute(options.coverage_root.as_deref())
    {
        return Err(ProgrammaticError::new(message, 2)
            .with_code("FALLOW_INVALID_COVERAGE_ROOT")
            .with_context("health.coverage_root"));
    }

    Ok(())
}

pub(super) fn complexity_section_options(options: &ComplexityOptions) -> ComplexitySectionOptions {
    let ownership =
        options.flags.contains(ComplexityFlags::OWNERSHIP) || options.ownership_emails.is_some();
    let requested_targets =
        options.flags.contains(ComplexityFlags::TARGETS) || options.effort.is_some();
    fallow_types::flag_set!(ComplexitySectionOptions {
        COMPLEXITY: options.flags.contains(ComplexityFlags::COMPLEXITY),
        FILE_SCORES: options.flags.contains(ComplexityFlags::FILE_SCORES),
        COVERAGE_GAPS: options.flags.contains(ComplexityFlags::COVERAGE_GAPS),
        HOTSPOTS: options.flags.contains(ComplexityFlags::HOTSPOTS),
        OWNERSHIP: ownership,
        TARGETS: requested_targets,
        CSS: options.flags.contains(ComplexityFlags::CSS),
        SCORE: options.flags.contains(ComplexityFlags::SCORE),
    })
}

pub(super) const fn thresholds_to_engine(
    thresholds: ComplexityThresholdOverrides,
) -> crate::health::HealthThresholdOverrides {
    crate::health::HealthThresholdOverrides {
        max_cyclomatic: thresholds.max_cyclomatic,
        max_cognitive: thresholds.max_cognitive,
        max_crap: thresholds.max_crap,
        max_file_lines: thresholds.max_file_lines,
    }
}

pub(super) const fn complexity_sort_to_engine(sort: ComplexitySort) -> crate::health::HealthSort {
    match sort {
        ComplexitySort::Severity => crate::health::HealthSort::Severity,
        ComplexitySort::Cyclomatic => crate::health::HealthSort::Cyclomatic,
        ComplexitySort::Cognitive => crate::health::HealthSort::Cognitive,
        ComplexitySort::Lines => crate::health::HealthSort::Lines,
    }
}

pub(super) const fn coverage_inputs_to_engine(
    coverage_inputs: ComplexityCoverageInputs<'_>,
) -> crate::health::HealthCoverageInputs<'_> {
    crate::health::HealthCoverageInputs {
        coverage: coverage_inputs.coverage,
        coverage_root: coverage_inputs.coverage_root,
        coverage_relocated: coverage_inputs.coverage_relocated,
        crap_coverage: crate::health::CrapCoverageChoice::Config,
    }
}

pub(super) const fn ownership_email_mode_to_config(mode: OwnershipEmailMode) -> EmailMode {
    match mode {
        OwnershipEmailMode::Raw => EmailMode::Raw,
        OwnershipEmailMode::Handle => EmailMode::Handle,
        OwnershipEmailMode::Anonymized => EmailMode::Anonymized,
    }
}

pub(super) const fn target_effort_to_output(effort: TargetEffort) -> EffortEstimate {
    match effort {
        TargetEffort::Low => EffortEstimate::Low,
        TargetEffort::Medium => EffortEstimate::Medium,
        TargetEffort::High => EffortEstimate::High,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::HealthSectionFlags;

    #[test]
    fn default_complexity_options_match_programmatic_health_defaults() {
        let derived = derive_complexity_options(&ComplexityOptions::default());

        assert!(!derived.contains(DerivedComplexityOptions::ANY_SECTION));
        assert!(derived.contains(DerivedComplexityOptions::COMPLEXITY));
        assert!(derived.contains(DerivedComplexityOptions::FILE_SCORES));
        assert!(!derived.contains(DerivedComplexityOptions::COVERAGE_GAPS));
        assert!(derived.contains(DerivedComplexityOptions::HOTSPOTS));
        assert!(!derived.contains(DerivedComplexityOptions::OWNERSHIP));
        assert!(derived.contains(DerivedComplexityOptions::TARGETS));
        assert!(derived.contains(DerivedComplexityOptions::FORCE_FULL));
        assert!(!derived.contains(DerivedComplexityOptions::SCORE_ONLY_OUTPUT));
        assert!(derived.contains(DerivedComplexityOptions::SCORE));
    }

    #[test]
    fn score_only_complexity_options_request_score_only_output() {
        let derived = derive_complexity_options(&ComplexityOptions {
            flags: ComplexityFlags::SCORE,
            ..ComplexityOptions::default()
        });

        assert!(derived.contains(DerivedComplexityOptions::ANY_SECTION));
        assert!(!derived.contains(DerivedComplexityOptions::COMPLEXITY));
        assert!(derived.contains(DerivedComplexityOptions::FILE_SCORES));
        assert!(!derived.contains(DerivedComplexityOptions::HOTSPOTS));
        assert!(!derived.contains(DerivedComplexityOptions::TARGETS));
        assert!(derived.contains(DerivedComplexityOptions::FORCE_FULL));
        assert!(derived.contains(DerivedComplexityOptions::SCORE_ONLY_OUTPUT));
        assert!(derived.contains(DerivedComplexityOptions::SCORE));
    }

    #[test]
    fn ownership_implies_hotspots_when_requested() {
        let derived = derive_complexity_options(&ComplexityOptions {
            flags: ComplexityFlags::OWNERSHIP,
            ..ComplexityOptions::default()
        });

        assert!(derived.contains(DerivedComplexityOptions::ANY_SECTION));
        assert!(derived.contains(DerivedComplexityOptions::HOTSPOTS));
        assert!(derived.contains(DerivedComplexityOptions::OWNERSHIP));
        assert!(!derived.contains(DerivedComplexityOptions::TARGETS));
    }

    #[test]
    fn complexity_run_options_normalize_public_api_options() {
        let options = ComplexityOptions {
            max_cyclomatic: Some(42),
            max_cognitive: Some(21),
            max_crap: Some(18.5),
            top: Some(7),
            sort: ComplexitySort::Severity,
            flags: ComplexityFlags::COMPLEXITY_BREAKDOWN,
            ownership_emails: Some(OwnershipEmailMode::Anonymized),
            effort: Some(TargetEffort::High),
            coverage: Some(PathBuf::from("coverage/coverage-final.json")),
            coverage_root: Some(PathBuf::from("/ci/workspace")),
            since: Some("30d".to_string()),
            min_commits: Some(4),
            ..ComplexityOptions::default()
        };

        let run = derive_complexity_run_options(&options);

        assert_eq!(run.thresholds.max_cyclomatic, Some(42));
        assert_eq!(run.thresholds.max_cognitive, Some(21));
        assert_eq!(run.thresholds.max_crap, Some(18.5));
        assert_eq!(run.top, Some(7));
        assert!(matches!(run.sort, ComplexitySort::Severity));
        assert!(run.complexity_breakdown);
        assert!(run.sections.contains(DerivedComplexityOptions::HOTSPOTS));
        assert!(run.sections.contains(DerivedComplexityOptions::OWNERSHIP));
        assert!(run.sections.contains(DerivedComplexityOptions::TARGETS));
        assert!(matches!(
            run.ownership_emails,
            Some(OwnershipEmailMode::Anonymized)
        ));
        assert!(matches!(run.effort, Some(TargetEffort::High)));
        assert_eq!(run.since, Some("30d"));
        assert_eq!(run.min_commits, Some(4));
        assert_eq!(run.coverage_inputs.coverage, options.coverage.as_deref());
        assert_eq!(
            run.coverage_inputs.coverage_root,
            options.coverage_root.as_deref()
        );
    }

    #[test]
    fn complexity_options_validation_accepts_existing_coverage_path_and_absolute_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let coverage = dir.path().join("coverage-final.json");
        std::fs::write(&coverage, "{}").expect("coverage fixture");

        let result = validate_complexity_options(&ComplexityOptions {
            coverage: Some(coverage),
            coverage_root: Some(PathBuf::from("/ci/workspace")),
            ..ComplexityOptions::default()
        });

        assert!(result.is_ok());
    }

    #[test]
    fn complexity_options_validation_keeps_missing_coverage_error_contract() {
        let err = validate_complexity_options(&ComplexityOptions {
            coverage: Some(PathBuf::from("/missing/coverage-final.json")),
            ..ComplexityOptions::default()
        })
        .expect_err("missing coverage path should fail");

        assert_eq!(err.exit_code, 2);
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_COVERAGE_PATH"));
        assert_eq!(err.context.as_deref(), Some("health.coverage"));
    }

    #[test]
    fn complexity_options_validation_keeps_relative_coverage_root_error_contract() {
        let err = validate_complexity_options(&ComplexityOptions {
            coverage_root: Some(PathBuf::from("coverage")),
            ..ComplexityOptions::default()
        })
        .expect_err("relative coverage root should fail");

        assert_eq!(err.exit_code, 2);
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_COVERAGE_ROOT"));
        assert_eq!(err.context.as_deref(), Some("health.coverage_root"));
    }

    /// #2368: a project-relative coverage path (the documented form of
    /// `health.coverage`) must be checked under the analysis root, not under
    /// the embedder's working directory.
    #[test]
    fn complexity_options_validation_resolves_relative_coverage_against_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("artifacts")).expect("artifacts dir");
        std::fs::write(dir.path().join("artifacts/coverage-final.json"), "{}")
            .expect("coverage fixture");
        let relative = PathBuf::from("artifacts/coverage-final.json");
        assert!(
            !relative.exists(),
            "the fixture must not also exist under the test cwd"
        );

        let result = validate_complexity_options(&ComplexityOptions {
            analysis: AnalysisOptions {
                root: Some(dir.path().to_path_buf()),
                ..AnalysisOptions::default()
            },
            coverage: Some(relative.clone()),
            ..ComplexityOptions::default()
        });
        assert!(result.is_ok(), "{result:?}");

        let err = validate_complexity_options(&ComplexityOptions {
            analysis: AnalysisOptions {
                root: Some(dir.path().join("elsewhere")),
                ..AnalysisOptions::default()
            },
            coverage: Some(relative),
            ..ComplexityOptions::default()
        })
        .expect_err("the path does not exist under the other root");
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_COVERAGE_PATH"));
        assert!(
            err.message.contains("elsewhere"),
            "the message names the resolved path: {}",
            err.message
        );
    }

    #[test]
    fn default_health_sections_match_full_health_output() {
        let derived = derive_health_sections(&HealthSectionOptions {
            flags: HealthSectionFlags::empty(),
            output: fallow_types::output_format::OutputFormat::Human,
        });

        assert!(!derived.contains(crate::health::DerivedHealthSections::ANY_SECTION));
        assert!(derived.contains(crate::health::DerivedHealthSections::COMPLEXITY));
        assert!(derived.contains(crate::health::DerivedHealthSections::FILE_SCORES));
        assert!(!derived.contains(crate::health::DerivedHealthSections::COVERAGE_GAPS));
        assert!(derived.contains(crate::health::DerivedHealthSections::HOTSPOTS));
        assert!(derived.contains(crate::health::DerivedHealthSections::TARGETS));
        assert!(derived.contains(crate::health::DerivedHealthSections::SCORE));
        assert!(derived.contains(crate::health::DerivedHealthSections::FORCE_FULL));
        assert!(!derived.contains(crate::health::DerivedHealthSections::SCORE_ONLY_OUTPUT));
    }

    #[test]
    fn health_score_gate_requests_score_only_output() {
        let derived = derive_health_sections(&HealthSectionOptions {
            flags: HealthSectionFlags::SCORE_GATE,
            output: fallow_types::output_format::OutputFormat::Human,
        });

        assert!(derived.contains(crate::health::DerivedHealthSections::ANY_SECTION));
        assert!(!derived.contains(crate::health::DerivedHealthSections::COMPLEXITY));
        assert!(derived.contains(crate::health::DerivedHealthSections::FILE_SCORES));
        assert!(!derived.contains(crate::health::DerivedHealthSections::HOTSPOTS));
        assert!(!derived.contains(crate::health::DerivedHealthSections::TARGETS));
        assert!(derived.contains(crate::health::DerivedHealthSections::SCORE));
        assert!(derived.contains(crate::health::DerivedHealthSections::FORCE_FULL));
        assert!(derived.contains(crate::health::DerivedHealthSections::SCORE_ONLY_OUTPUT));
    }

    #[test]
    fn health_snapshot_keeps_full_hidden_inputs_without_section_request() {
        let derived = derive_health_sections(&HealthSectionOptions {
            flags: HealthSectionFlags::CSS.with(HealthSectionFlags::SNAPSHOT_REQUESTED),
            output: fallow_types::output_format::OutputFormat::Human,
        });

        assert!(!derived.contains(crate::health::DerivedHealthSections::ANY_SECTION));
        assert!(derived.contains(crate::health::DerivedHealthSections::CSS));
        assert!(derived.contains(crate::health::DerivedHealthSections::FILE_SCORES));
        assert!(derived.contains(crate::health::DerivedHealthSections::HOTSPOTS));
        assert!(derived.contains(crate::health::DerivedHealthSections::SCORE));
        assert!(derived.contains(crate::health::DerivedHealthSections::FORCE_FULL));
    }

    #[test]
    fn configure_global_analysis_pool_rejects_threads_above_ceiling() {
        assert!(!configure_global_analysis_pool(
            crate::thread_pool::MAX_THREADS + 1
        ));
    }
}
