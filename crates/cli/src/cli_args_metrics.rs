//! Options for `fallow health` and `fallow audit`.

use super::*;

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct HealthArgs {
    #[command(flatten)]
    pub selectors: crate::rule_selection_args::RuleSelectionArgs<2>,
    /// Maximum cyclomatic complexity threshold (overrides the config file).
    #[arg(long, help_heading = "Detection")]
    pub max_cyclomatic: Option<u16>,

    /// Maximum cognitive complexity threshold (overrides the config file).
    #[arg(long, help_heading = "Detection")]
    pub max_cognitive: Option<u16>,

    /// Maximum CRAP score threshold (overrides the config file; default:
    /// 30.0). Functions at or above this score are reported with complexity
    /// findings; pair with `--coverage` for measured scores.
    ///
    /// Without coverage data, fallow estimates the coverage of each
    /// function from the test reachability in the module graph.
    #[arg(long, value_parser = parse_max_crap, help_heading = "Detection")]
    pub max_crap: Option<f64>,

    /// Maximum physical lines per file (overrides `health.maxFileLines`;
    /// default: `0`, off). Longer files are reported as complexity findings
    /// with `exceeded: "file_lines"`.
    #[arg(long, value_name = "LINES", help_heading = "Detection")]
    pub max_file_lines: Option<u32>,

    /// Show only complexity findings for functions exceeding thresholds. By
    /// default all sections are shown.
    #[arg(long, help_heading = "Sections")]
    pub complexity: bool,

    /// Include per-decision-point complexity weights (`contributions[]`) on
    /// each complexity finding in `--format json` output. Lists each
    /// construct (`if`, `else if`, loop, boolean operator) and its
    /// cyclomatic and cognitive weight. Used by the VS Code inline
    /// breakdown; off by default to keep output small.
    #[arg(long, help_heading = "Output")]
    pub complexity_breakdown: bool,

    /// List only the N most complex functions, file scores, hotspots and
    /// refactoring targets. Never changes the exit code.
    #[arg(long, help_heading = "Output")]
    pub top: Option<usize>,

    /// Sort complexity findings by `cyclomatic` (default), `cognitive`,
    /// `lines`, or `severity`.
    #[arg(long, default_value = "cyclomatic", help_heading = "Output")]
    pub sort: SortBy,

    /// Show only per-file health scores (fan-in, fan-out, dead-code ratio,
    /// and maintainability index), sorted by lowest maintainability index
    /// and highest CRAP risk first. `--sort` and `--baseline` apply to
    /// complexity findings only, not file scores.
    #[arg(long, help_heading = "Sections")]
    pub file_scores: bool,

    /// Show only static test coverage gaps: runtime files and exports with
    /// no import path from any test entry point.
    #[arg(long, help_heading = "Sections")]
    pub coverage_gaps: bool,

    /// Show only shallow directories whose public interface is as large as
    /// their internals. Advisory only; does not affect the health score.
    #[arg(long, help_heading = "Sections")]
    pub shallow_directories: bool,

    /// Show only hotspots: files that are both complex and frequently
    /// changed in Git history. Requires a Git repository.
    #[arg(long, help_heading = "Sections")]
    pub hotspots: bool,

    /// Include ownership metrics on hotspot entries: bus factor,
    /// contributor count, CODEOWNERS owner, and ownership drift. Implies
    /// `--hotspots` and requires a Git repository.
    ///
    /// In JSON output, a hotspot can get the actions `low-bus-factor`,
    /// `unowned-hotspot` and `ownership-drift`.
    #[arg(long, help_heading = "Sections")]
    pub ownership: bool,

    /// Privacy mode for author emails with `--ownership` (default:
    /// `handle`, local part only). Use `raw` for full addresses or
    /// `anonymized` for non-reversible pseudonyms. Implies `--ownership`.
    /// Set the default in `health.ownership.emailMode`.
    #[arg(long, value_name = "MODE", value_enum, help_heading = "Sections")]
    pub ownership_emails: Option<EmailModeArg>,

    /// Show only ranked refactoring targets based on complexity, coupling,
    /// churn, and dead-code signals.
    ///
    /// In JSON output, the `evidence` object of a target can hold
    /// `direct_callers[]` and `clone_siblings[]`. A clone sibling has a
    /// `dup:` fingerprint for `fallow duplication --trace`.
    #[arg(long, help_heading = "Sections")]
    pub targets: bool,

    /// Show advisory public-signature type coupling between local modules.
    /// Requires type-aware analysis and does not affect the health score.
    #[arg(long, help_heading = "Sections")]
    pub type_coupling: bool,

    /// Include structural CSS metrics: specificity hotspots, `!important`
    /// density, complex selectors, deep nesting, and cleanup candidates.
    /// Standard CSS is parsed structurally; Sass and Less files are scanned
    /// conservatively.
    ///
    /// The analysis also gives `styling_health`, an A to F grade of the
    /// CSS. This grade is separate from the health score and never changes
    /// the exit code.
    #[arg(long, help_heading = "Sections")]
    pub css: bool,

    /// Filter refactoring targets by effort level (`low`, `medium`, or
    /// `high`). Implies `--targets`.
    #[arg(long, value_enum, help_heading = "Sections")]
    pub effort: Option<EffortFilter>,

    /// Show only the project health score (0 to 100) and letter grade (A to
    /// F). Included by default when no section flags are set.
    ///
    /// Plain `--score` leaves out the hotspot penalty, so it does not read
    /// the Git history. Add `--hotspots` or `--targets` to include the
    /// penalty. `--save-snapshot` and `--trend` always include it.
    #[arg(long, help_heading = "Sections")]
    pub score: bool,

    /// Fail if the health score is below this threshold (0 to 100). Implies
    /// `--score` and adds the score gate alongside the findings gate (or
    /// `--min-severity` if also set).
    ///
    /// Pass `--report-only` to report without failing, or use
    /// `fallow audit --gate new-only` to gate only newly introduced complexity.
    #[arg(
        long,
        value_name = "N",
        value_parser = parse_min_score,
        help_heading = "Gates"
    )]
    pub min_score: Option<f64>,

    /// Fail only on findings at or above this severity (for example
    /// `--min-severity critical` to ignore moderate and high findings).
    /// Combines with `--min-score` (fails if either gate trips). Rules set
    /// to `warn` never fail the run regardless of severity.
    #[arg(long, value_name = "LEVEL", value_enum, help_heading = "Gates")]
    pub min_severity: Option<HealthSeverityCli>,

    /// Fail when a `health.thresholdOverrides` entry is out of date.
    ///
    /// `no-match` (the default value) fails on an entry that matches no
    /// analyzed file or function. `stale` also fails on an entry that
    /// changes no result for one of its threshold dimensions. Write the
    /// value with `=`, for example `--fail-on-stale-threshold-override=stale`.
    /// The `stale-threshold-override` entry of `gate_outcomes` reports the
    /// result. A run that analyzes part of the project (`--changed-since`,
    /// `--workspace`, a diff, or production mode) skips the gate. Also
    /// configurable via `health.failOnStaleThresholdOverride`.
    #[arg(
        long,
        value_enum,
        value_name = "LEVEL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "no-match",
        help_heading = "Gates"
    )]
    pub fail_on_stale_threshold_override: Option<StaleThresholdOverrideLevelArg>,

    /// Turn the stale-threshold-override gate off for this run, also when
    /// the config sets `health.failOnStaleThresholdOverride`.
    #[arg(
        long,
        help_heading = "Gates",
        conflicts_with = "fail_on_stale_threshold_override"
    )]
    pub no_fail_on_stale_threshold_override: bool,

    /// Import change history from a `fallow-churn/v1` file for hotspots, ownership and targets.
    #[arg(long, value_name = "PATH", help_heading = "Detection")]
    pub churn_file: Option<PathBuf>,

    /// Git history for hotspots, change coupling and dispersion (default: `12m`). Accepts
    /// durations (`6m`, `90d`, `1y`, `2w`) or ISO dates (`2025-06-01`).
    ///
    /// Has no effect with `--churn-file`.
    #[arg(
        long,
        value_name = "DURATION",
        value_parser = parse_since,
        help_heading = "Detection"
    )]
    pub since: Option<String>,

    /// Minimum number of commits for a file to appear in hotspot rankings (default: 3).
    #[arg(long, value_name = "N", help_heading = "Detection")]
    pub min_commits: Option<u32>,

    /// Save a health snapshot for trend tracking. Defaults to
    /// `.fallow/snapshots/{timestamp}.json` (adding `-2`, `-3` on
    /// collisions), or writes to a given path inside the project root, its
    /// Git work tree, the CI workspace, or a temp directory. Forces
    /// file-score, hotspot, and health-score computation.
    #[expect(
        clippy::option_option,
        reason = "clap pattern: None=not passed, Some(None)=flag only, Some(Some(path))=with value"
    )]
    #[arg(long, value_name = "PATH", num_args = 0..=1, default_missing_value = "", help_heading = "Output")]
    pub save_snapshot: Option<Option<String>>,

    /// Compare current metrics against the most recent saved snapshot in
    /// `.fallow/snapshots/`. Implies `--score`.
    #[arg(long, help_heading = "Sections")]
    pub trend: bool,

    /// Compare current metrics against a specific snapshot file instead of
    /// the newest file in `.fallow/snapshots/`. Useful for restoring a
    /// baseline from external storage in CI. With `--group-by`, compares
    /// matching group keys if the snapshot uses the same grouping. Implies
    /// `--trend`.
    #[arg(long, value_name = "PATH", help_heading = "Sections")]
    pub trend_from: Option<PathBuf>,

    /// Path to Istanbul (`coverage-final.json` or its directory) or raw V8
    /// coverage (`NODE_V8_COVERAGE` directory or single JSON file) for
    /// measured per-function CRAP scores. Also configurable via
    /// `FALLOW_COVERAGE`.
    ///
    /// Transpiled V8 scripts map back to source files via embedded source
    /// maps; scripts that differ from disk without a source map keep
    /// estimated coverage. Use `--coverage-root` if coverage was generated
    /// in another checkout path (CI or Docker). Affects CRAP scores only,
    /// not `--coverage-gaps`. A relative path resolves against `--root`.
    /// Without this flag, fallow reads `FALLOW_COVERAGE`, then
    /// `health.coverage`, then looks for coverage files in the project.
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub coverage: Option<PathBuf>,

    /// Absolute path prefix to strip from coverage file paths before
    /// joining with the project root. Use this if coverage was generated in
    /// another environment (for example
    /// `--coverage-root /home/runner/work/myapp`).
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub coverage_root: Option<PathBuf>,

    /// Which coverage evidence can raise a CRAP finding when a coverage
    /// map is loaded (overrides `health.crapCoverage`; default:
    /// `estimate`). With `measured`, a function that the map does not
    /// match gets no CRAP finding, and the JSON report lists it in
    /// `crap_unmatched`. Without a coverage map, this flag has no effect.
    #[arg(long, value_name = "MODE", value_enum, help_heading = "Coverage")]
    pub crap_coverage: Option<CrapCoverageArg>,

    /// Fail when the coverage map does not match a function whose
    /// estimated CRAP score reaches `--max-crap`, or when no coverage map
    /// is loaded. Also configurable via `health.failOnUnmatchedCoverage`.
    #[arg(long, help_heading = "Gates")]
    pub fail_on_unmatched_coverage: bool,

    /// File or directory containing runtime coverage input (a V8 coverage
    /// directory, a single V8 JSON file, or an Istanbul
    /// `coverage-final.json`). A single local capture is free; continuous
    /// or multi-capture monitoring requires a license (see
    /// `fallow license`).
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub runtime_coverage: Option<PathBuf>,

    /// Path to a saved `fallow mutation --format json` report (such as
    /// `.fallow/mutation/last-report.json`). Displays each complexity
    /// finding's mutation score next to its CRAP score without changing
    /// CRAP or the health score. Skips files modified since the mutation
    /// run and runs no tests.
    #[arg(long, value_name = "FILE", help_heading = "Coverage")]
    pub mutation_report: Option<PathBuf>,

    /// Minimum invocation count to classify a function as a hot path.
    /// Applies only with `--runtime-coverage`.
    #[arg(long, default_value_t = 100, help_heading = "Coverage")]
    pub min_invocations_hot: u64,

    /// Minimum total trace volume required before runtime coverage reports
    /// high-confidence `safe_to_delete` or `review_required` verdicts
    /// (default 5000). Below this volume, confidence is capped at `medium`
    /// to avoid overconfident verdicts on low-traffic services.
    #[arg(long, value_name = "N", help_heading = "Coverage")]
    pub min_observation_volume: Option<u32>,

    /// Fraction of total traces below which an invoked function is
    /// classified as `low_traffic` instead of `active`, as a decimal
    /// (default 0.001, or 0.1%).
    #[arg(long, value_name = "RATIO", help_heading = "Coverage")]
    pub low_traffic_threshold: Option<f64>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

/// The audit views that run every analysis and have no weakening gate. The
/// walkthrough views imply the review brief.
const BRIEF_VIEWS: [&str; 4] = [
    "brief",
    "walkthrough",
    "walkthrough_guide",
    "walkthrough_file",
];

/// Audit arguments outside the standalone decision report.
const AUDIT_ONLY_OPTIONS: [&str; 36] = [
    "production_dead_code",
    "production_health",
    "production_duplication",
    "dead_code_baseline",
    "health_baseline",
    "duplication_baseline",
    "max_crap",
    "coverage",
    "coverage_root",
    "only",
    "skip",
    "no_css",
    "css_deep",
    "no_css_deep",
    "gate",
    "worsened",
    "no_fail_on_findings",
    "fail_on_weakening",
    "no_fail_on_weakening",
    "no_fail_on_baseline_growth",
    "gate_test_files",
    "no_gate_test_files",
    "runtime_coverage",
    "min_invocations_hot",
    "mutation_report",
    "gate_marker",
    "staged",
    "brief",
    "walkthrough_guide",
    "walkthrough_file",
    "walkthrough",
    "mark_viewed",
    "show_cleared",
    "show_deprioritized",
    "critical_entry",
    "path",
];

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct AuditArgs {
    /// Run dead-code analysis in production mode for this audit.
    #[arg(long = "production-dead-code", help_heading = "Scope")]
    pub production_dead_code: bool,

    /// Run health analysis in production mode for this audit.
    #[arg(long = "production-health", help_heading = "Scope")]
    pub production_health: bool,

    /// Run duplication analysis in production mode for this audit.
    #[arg(long = "production-duplication", help_heading = "Scope")]
    pub production_duplication: bool,

    /// Compare dead-code findings against a saved baseline (created by
    /// `fallow dead-code --save-baseline`).
    ///
    /// Dead-code findings in the baseline do not count toward the verdict.
    #[arg(long, help_heading = "Baselines")]
    pub dead_code_baseline: Option<PathBuf>,

    /// Compare health findings against a saved baseline (created by
    /// `fallow health --save-baseline`).
    ///
    /// Under `new-only`, use the saved function values and file lengths with `audit.worsenedTolerance`
    /// to check growth. Under `all`, exclude findings that the baseline covers.
    #[arg(long, help_heading = "Baselines")]
    pub health_baseline: Option<PathBuf>,

    /// Compare clone groups against a saved baseline (created by
    /// `fallow duplication --save-baseline`).
    ///
    /// Clone groups in the baseline do not count toward the verdict.
    #[arg(long, help_heading = "Baselines")]
    pub duplication_baseline: Option<PathBuf>,

    /// Maximum CRAP score threshold (overrides the config file; default:
    /// 30.0). Functions at or above this score fail the audit; pair with
    /// `--coverage` for measured scores.
    #[arg(long, value_parser = parse_max_crap, help_heading = "Coverage")]
    pub max_crap: Option<f64>,

    /// Path to Istanbul (`coverage-final.json`) or raw V8 coverage
    /// (`NODE_V8_COVERAGE` directory or single JSON file) for measured CRAP
    /// scores. Also configurable via `FALLOW_COVERAGE` or
    /// `health.coverage`.
    ///
    /// A relative path resolves against `--root`.
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub coverage: Option<PathBuf>,

    /// Absolute path prefix to strip from coverage file paths before
    /// matching. Use this if coverage was generated under a different
    /// checkout root in CI or Docker; also configurable via
    /// `FALLOW_COVERAGE_ROOT` or `health.coverageRoot`.
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub coverage_root: Option<PathBuf>,

    /// Run only these analyses (comma-separated: `dead-code`,
    /// `architecture`, `duplication`, `health`), replacing `audit.deadCode`,
    /// `audit.health`, and `audit.duplication`. `dead-code` also selects the
    /// architecture report. Review briefs (`--brief`) and walkthroughs always
    /// run every analysis, so they reject this option.
    #[arg(
        long = "only-analyses",
        value_delimiter = ',',
        conflicts_with = "skip",
        conflicts_with_all = BRIEF_VIEWS,
        help_heading = "Scope"
    )]
    pub only: Vec<AnalysisKind>,

    /// Skip these analyses (comma-separated: `dead-code`, `architecture`,
    /// `duplication`, `health`) in addition to the `audit.*` config settings.
    /// `dead-code` also skips the architecture report. Review briefs
    /// (`--brief`) and walkthroughs reject this option.
    #[arg(
        long = "skip-analyses",
        value_delimiter = ',',
        conflicts_with_all = BRIEF_VIEWS,
        help_heading = "Scope"
    )]
    pub skip: Vec<AnalysisKind>,

    /// Disable styling analytics in `audit`.
    #[arg(long = "no-css", help_heading = "Scope")]
    pub no_css: bool,

    /// Enable project-wide styling reachability narrowed to changed files
    /// (on by default). Overrides `audit.cssDeep = false` in the config
    /// file.
    #[arg(long, help_heading = "Scope")]
    pub css_deep: bool,

    /// Disable project-wide CSS reachability while keeping local styling
    /// analytics enabled.
    #[arg(long = "no-css-deep", help_heading = "Scope")]
    pub no_css_deep: bool,

    /// Which findings affect the audit verdict: `new-only` (default, fail
    /// only on findings introduced by this change) or `all` (fail on every
    /// finding in changed files and skip base-snapshot comparison).
    ///
    /// With `new-only`, fallow also reports each dead-code finding outside the
    /// changed files that the base does not report, and such a finding gates.
    /// Examples are a dependency, a type, or a class member that lost its last
    /// use.
    #[arg(long, value_enum, help_heading = "Gates")]
    pub gate: Option<AuditGateArg>,

    /// How a worsened complexity finding affects the audit verdict (`warn`,
    /// `error`, or `off`). Overrides `audit.worsened` in the config file
    /// and has no effect with `--gate all`.
    ///
    /// With a saved health anchor, growth must exceed the margin in
    /// `audit.worsenedTolerance`. Without one, any increase in complexity
    /// or CRAP counts. Line count must increase by at least 5.
    /// `warn` (default) raises the verdict to at least `warn` without
    /// failure. `error` counts the finding like an introduction. `off`
    /// warns only for growth of an exceeded metric.
    #[arg(long, value_enum, help_heading = "Gates")]
    pub worsened: Option<AuditWorsenedArg>,

    /// Keep `warn` findings advisory for this run, also when the config
    /// sets `audit.failOnFindings`.
    #[arg(long, help_heading = "Gates", conflicts_with_all = ["fail_on_findings", "ci"])]
    pub no_fail_on_findings: bool,

    /// Fail the audit with exit code 1 when the change weakens a
    /// guardrail. Overrides `audit.failOnWeakening` in the config file.
    ///
    /// Without a value or with `all`, every kind fails the run. With a
    /// list, only the listed kinds fail it, for example
    /// `--fail-on-weakening=test-weakened,threshold-lowered`. The
    /// `guardrail-weakening` entry of `gate_outcomes` reports the result.
    /// The gate is independent of the audit verdict. The review brief and
    /// the walkthrough views have no weakening gate and reject this option.
    #[arg(
        long,
        value_enum,
        value_name = "KINDS",
        num_args = 0..,
        value_delimiter = ',',
        require_equals = true,
        default_missing_value = "all",
        conflicts_with_all = BRIEF_VIEWS,
        help_heading = "Gates"
    )]
    pub fail_on_weakening: Option<Vec<WeakeningKindArg>>,

    /// Turn the guardrail-weakening gate off for this run, also when the
    /// config sets `audit.failOnWeakening`. The review brief and the
    /// walkthrough views have no weakening gate and reject this option.
    #[arg(
        long,
        conflicts_with = "fail_on_weakening",
        conflicts_with_all = BRIEF_VIEWS,
        help_heading = "Gates"
    )]
    pub no_fail_on_weakening: bool,

    /// Turn the baseline growth gate off for this run, also when the config
    /// sets `audit.failOnBaselineGrowth`. The review brief and the walkthrough
    /// views have no baseline growth gate and reject this option.
    #[arg(
        long,
        conflicts_with = "fail_on_baseline_growth",
        conflicts_with_all = BRIEF_VIEWS,
        help_heading = "Gates"
    )]
    pub no_fail_on_baseline_growth: bool,

    /// Gate complexity findings in test files like findings in other
    /// files. Overrides `audit.gateTestFiles` in the config file.
    ///
    /// A complexity finding in a test file then has no `gate_exemption`,
    /// and the gate rules for findings in other files apply to it.
    #[arg(long, help_heading = "Gates")]
    pub gate_test_files: bool,

    /// Approve one exact config-locked guardrail weakening with a reason:
    /// `<path> <key> <transition> -- <reason>`. Repeatable.
    ///
    /// Matches one exact config path, rule or key, and transition (for example
    /// `.fallowrc.jsonc css-token-drift warn->off -- noisy color tokens`).
    /// Matched changes are omitted from blocking findings and recorded in
    /// `diff_risk.approved_changes`. Rejected when `--gate-marker agent` is set.
    #[arg(
        long = "approve-config-change",
        value_name = "SPEC",
        help_heading = "Gates"
    )]
    pub approve_config_change: Vec<String>,

    /// Path to a JSON array of structured config approvals resolved by a
    /// trusted CI integration (GitHub Action). Hidden. Rejected when
    /// `--gate-marker agent` is set.
    #[arg(long = "approve-config-change-file", value_name = "PATH", hide = true)]
    pub approve_config_change_file: Option<PathBuf>,

    /// Keep complexity findings in test files out of the gate for this
    /// run, also when the config sets `audit.gateTestFiles`.
    #[arg(long, help_heading = "Gates", conflicts_with = "gate_test_files")]
    pub no_gate_test_files: bool,

    /// Path to runtime coverage input (a V8 directory, a single V8 JSON
    /// file, or an Istanbul `coverage-final.json`). Adds an informational
    /// `hot-path-touched` signal alongside audit findings without changing
    /// the exit code. A single local capture is free; continuous or
    /// multi-capture monitoring requires a license (see `fallow license`).
    #[arg(long, value_name = "PATH", help_heading = "Coverage")]
    pub runtime_coverage: Option<PathBuf>,

    /// Minimum invocation count to classify a function as a hot path when
    /// `--runtime-coverage` is set.
    #[arg(long, default_value_t = 100, help_heading = "Coverage")]
    pub min_invocations_hot: u64,

    /// Path to a saved `fallow mutation --format json` report (such as
    /// `.fallow/mutation/last-report.json`). The review brief counts
    /// surviving mutants on added lines in the `mutation` focus score. Skips
    /// files modified since the mutation run and runs no tests. Needs
    /// `--brief` or a walkthrough view.
    #[arg(long, value_name = "FILE", help_heading = "Coverage")]
    pub mutation_report: Option<PathBuf>,

    #[command(flatten)]
    pub gate_run: AuditGateRunArgs,

    /// Render the deterministic review brief instead of the gating audit
    /// report. The brief reports the verdict informationally and exits 0,
    /// unless a `--type-aware-require complete` gate fails. Compatible with any `--format`.
    #[arg(long, help_heading = "Review")]
    pub brief: bool,

    /// Report only the structural decisions in the change.
    #[arg(long, conflicts_with_all = AUDIT_ONLY_OPTIONS, help_heading = "Review")]
    pub decisions: bool,

    /// Limit the number of decisions to report (3 to 5).
    #[arg(
        long,
        value_name = "N",
        default_value_t = audit_decision_surface::DEFAULT_DECISION_CAP,
        requires = "decisions",
        help_heading = "Review",
    )]
    pub max_decisions: usize,

    /// Emit a review walkthrough guide for a coding agent: the current
    /// digest, review instructions, expected JSON schema, and a
    /// graph-snapshot hash. Built strictly from the code graph (never PR
    /// text) to resist prompt injection. Implies `--brief` and exits 0,
    /// unless a `--type-aware-require complete` gate fails; pass the
    /// resulting judgment JSON back via `--walkthrough-file`.
    #[arg(long, conflicts_with_all = ["walkthrough_file", "walkthrough"], help_heading = "Review")]
    pub walkthrough_guide: bool,

    /// Verify a coding agent's judgment JSON against the current code
    /// graph. Rejects unknown `signal_id` values, stale graph-snapshot
    /// hashes, and actions outside `block`, `address`, `consider`, or
    /// `fyi`. Implies `--brief` and exits 0, unless a
    /// `--type-aware-require complete` gate fails; agent text and action
    /// labels are advisory and never gate or auto-post.
    #[arg(long, value_name = "PATH", help_heading = "Review")]
    pub walkthrough_file: Option<PathBuf>,

    /// Render a staged review walkthrough in the terminal (Stage 1 key
    /// changes, Stage 2 mechanical changes), or as Markdown with
    /// `--format markdown`. Implies `--brief` and exits 0, unless a
    /// `--type-aware-require complete` gate fails. With
    /// `--format json`, emits the same guide JSON as `--walkthrough-guide`.
    #[arg(long, conflicts_with_all = ["walkthrough_guide", "walkthrough_file"], help_heading = "Review")]
    pub walkthrough: bool,

    /// Mark one or more changed files as viewed in
    /// `.fallow/walkthrough-state.json` before rendering the walkthrough
    /// (repeatable). Already-viewed unchanged files collapse into the
    /// Cleared panel; stale entries from earlier edits are ignored on
    /// render. Applies only with `--walkthrough`.
    #[arg(long, value_name = "PATH", help_heading = "Review")]
    pub mark_viewed: Vec<PathBuf>,

    /// Expand the Cleared panel in the walkthrough output to list every
    /// deprioritized and already-viewed file. Applies only with
    /// `--walkthrough`.
    #[arg(long, help_heading = "Review")]
    pub show_cleared: bool,

    /// Expand deprioritized files in the human focus map of the review
    /// brief (`--brief`). JSON output always includes
    /// the `deprioritized` list.
    #[arg(long, help_heading = "Review")]
    pub show_deprioritized: bool,

    /// Compare the eager startup closure of this entry module on base and
    /// head (repeatable). The review brief lists the project modules that
    /// the change made eager, each with one import chain, and the modules
    /// that left the closure. The path is relative to the project root;
    /// a path without an extension also matches `main.ts` or `main.js`.
    /// Needs `--brief`.
    #[arg(long, value_name = "PATH", help_heading = "Review")]
    pub critical_entry: Vec<String>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

impl AuditArgs {
    /// The error for an option that only the review brief and the walkthrough
    /// views read, on an audit without one of them.
    ///
    /// The check runs before the CLI opens `--output-file`, so a rejected run
    /// does not empty an existing report.
    pub fn brief_option_error(&self) -> Option<&'static str> {
        if self.brief
            || self.walkthrough
            || self.walkthrough_guide
            || self.walkthrough_file.is_some()
        {
            return None;
        }
        if self.mutation_report.is_some() {
            return Some(
                "--mutation-report has no effect on `fallow audit` without --brief. Add --brief or remove --mutation-report",
            );
        }
        (!self.critical_entry.is_empty())
            .then_some("--critical-entry needs the review brief: add --brief")
    }
}

/// Parse `--min-score` and reject non-finite values or values outside `0..=100`.
fn parse_min_score(s: &str) -> Result<f64, String> {
    let value: f64 = s.parse().map_err(|_| format!("`{s}` is not a number"))?;
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        return Err(format!(
            "must be a finite number between 0 and 100 (got `{s}`)"
        ));
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

/// Parse `--max-crap` and reject a value that is negative or not finite.
fn parse_max_crap(s: &str) -> Result<f64, String> {
    let value: f64 = s.parse().map_err(|_| format!("`{s}` is not a number"))?;
    fallow_engine::resolved_run::validate_max_crap(value)
}

/// Check `--since` and keep the text, which the health run parses again.
fn parse_since(s: &str) -> Result<String, String> {
    fallow_engine::churn::parse_since(s).map(|_| s.to_owned())
}
