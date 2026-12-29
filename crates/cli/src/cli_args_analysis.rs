//! Options for dead code, architecture, inspection and other analysis commands.

use super::*;

#[derive(clap::Args)]
#[group(skip)]
pub struct CheckArgs {
    #[command(flatten)]
    pub selectors: crate::rule_selection_args::RuleSelectionArgs,

    /// Also run duplication analysis and cross-reference clone groups with dead code.
    #[arg(long, help_heading = "Scope")]
    pub include_duplication: bool,

    /// Trace why an export is used or unused (format: `FILE:EXPORT_NAME`).
    #[arg(long, value_name = "FILE:EXPORT", help_heading = "Tracing")]
    pub trace: Option<String>,

    /// Trace all imports, exports, and importers for a file.
    #[arg(long, value_name = "PATH", help_heading = "Tracing")]
    pub trace_file: Option<String>,

    /// Trace where a package dependency is used.
    #[arg(long, value_name = "PACKAGE", help_heading = "Tracing")]
    pub trace_dependency: Option<String>,

    /// Compute the impact closure for a file: transitive affected files and
    /// coordination gaps along reverse dependencies and re-export chains.
    /// `fallow inspect` reports the same closure.
    #[arg(long, value_name = "PATH", help_heading = "Tracing")]
    pub impact_closure: Option<String>,

    /// Compute callers, affected files, and targeted tests for an exported symbol.
    #[arg(long, value_name = "FILE:EXPORT", help_heading = "Tracing")]
    pub symbol_impact: Option<String>,

    /// Only report findings in the specified files (repeatable). Fallow
    /// still builds the full project graph and filters only the reported
    /// findings. Useful for lint-staged pre-commit hooks.
    #[arg(long, value_name = "PATH", help_heading = "Scope")]
    pub file: Vec<std::path::PathBuf>,

    /// Only report findings matching these `finding_id` values (repeatable
    /// or comma-separated). IDs remain stable across filters. JSON output
    /// adds `finding_id_query`, where a missing ID means resolved only if
    /// `conclusive` is true.
    #[arg(
        long = "finding-id",
        value_name = "ID",
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub finding_id: Vec<String>,

    /// Show only the top N findings per category in human output. JSON,
    /// SARIF, and CodeClimate outputs always include every finding because
    /// they control exit codes and CI baselines.
    #[arg(long, help_heading = "Output")]
    pub top: Option<usize>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct ArchitectureArgs {
    /// List direct writes to imported bindings and custom global accesses.
    #[arg(long, help_heading = "Sections")]
    pub shared_state: bool,
    #[command(flatten)]
    pub selectors: crate::rule_selection_args::RuleSelectionArgs<1>,

    /// Only report findings in the specified files (repeatable). Fallow
    /// still builds the full project graph and filters only the reported
    /// findings.
    #[arg(long, value_name = "PATH", help_heading = "Scope")]
    pub file: Vec<std::path::PathBuf>,

    /// Only report findings matching these `finding_id` values (repeatable
    /// or comma-separated).
    #[arg(
        long = "finding-id",
        value_name = "ID",
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub finding_id: Vec<String>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct InspectArgs {
    /// File path to inspect.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "symbol",
        required_unless_present = "symbol"
    )]
    pub file: Option<String>,

    /// Exported symbol to inspect, formatted as `FILE:EXPORT`.
    #[arg(long, value_name = "FILE:EXPORT", conflicts_with = "file")]
    pub symbol: Option<String>,

    /// Include a best-effort syntactic call chain (`fallow trace`) in the
    /// `symbol_chain` section. Applies only to `--symbol` targets. Off by
    /// default.
    #[arg(long)]
    pub symbol_chain: bool,

    /// Include git churn metrics for the target file. Off by default to
    /// avoid git-history latency.
    #[arg(long)]
    pub churn: bool,

    /// Include Fallow Cloud runtime coverage for a `--file` target (calls,
    /// errors, CPU, and unexecuted branches per function). Uses
    /// `$FALLOW_API_KEY` or the key saved by `fallow cloud login`. A
    /// missing key, plan limit, or unreachable API is reported in the
    /// section status without failing the run.
    #[arg(long, conflicts_with = "symbol")]
    pub cloud: bool,

    /// Fallow Cloud repository for `--cloud`. Precedence: this flag, then
    /// `$FALLOW_REPO`, then the `origin` git remote.
    #[arg(long, value_name = "OWNER/REPO", requires = "cloud")]
    pub repo: Option<String>,
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct TraceArgs {
    #[command(subcommand)]
    pub subcommand: Option<TraceCli>,

    /// Target symbol formatted as `FILE:SYMBOL` (for example
    /// `src/utils.ts:formatDate`). Omit if using `--path` or `--dependency`.
    #[arg(
        value_name = "FILE:SYMBOL",
        required_unless_present_any = ["path", "dependency"]
    )]
    pub symbol: Option<String>,

    /// Report how the codebase uses each imported name from a package: file
    /// and call counts, one hop through local wrappers, and unresolved uses.
    ///
    /// Use `--sites`, `--specifier`, `--limit`, and `--cursor` to page
    /// usage sites. Pass `--callers --depth N` to include files that import
    /// the callers.
    #[arg(
        long,
        value_name = "PACKAGE",
        conflicts_with_all = ["symbol", "path", "callees"],
        help_heading = "Tracing",
    )]
    pub dependency: Option<String>,

    /// With `--dependency`, filter to these imported names (repeatable or
    /// comma-separated). Enables paged usage sites.
    #[arg(
        long,
        value_name = "NAME",
        value_delimiter = ',',
        requires = "dependency",
        help_heading = "Scope"
    )]
    pub specifier: Vec<String>,

    /// With `--dependency`, list usage sites with file, line, and column.
    #[arg(long, requires = "dependency", help_heading = "Output")]
    pub sites: bool,

    /// With `--dependency`, maximum usage sites per page (1 to 500,
    /// default: 50). Enables paged usage sites.
    #[arg(
        long,
        value_name = "N",
        requires = "dependency",
        value_parser = clap::value_parser!(u16).range(1..=500),
        help_heading = "Output",
    )]
    pub limit: Option<u16>,

    /// With `--dependency`, pagination token from `next_cursor` of the
    /// previous page. Enables paged usage sites.
    #[arg(
        long,
        value_name = "TOKEN",
        requires = "dependency",
        help_heading = "Output"
    )]
    pub cursor: Option<String>,

    /// Find the shortest import path between two files (for example
    /// `--path src/app.ts src/db.ts`). Conflicts with the symbol target and
    /// call-chain flags.
    #[arg(
        long,
        num_args = 2,
        value_names = ["FROM", "TO"],
        conflicts_with_all = ["symbol", "callers", "callees", "depth"],
        help_heading = "Tracing",
    )]
    pub path: Vec<String>,

    /// With `--path`, follow only static value imports so the path shows
    /// why `TO` loads before `FROM` runs. Excludes `import()`, lazy globs,
    /// worker loads, and `import type`.
    #[arg(long, requires = "path", help_heading = "Tracing")]
    pub eager_only: bool,

    /// Walk callers (modules that import the symbol). If neither
    /// `--callers` nor `--callees` is set, walks both directions.
    #[arg(long, help_heading = "Tracing")]
    pub callers: bool,

    /// Walk callees (imported symbols and unresolved call sites). If
    /// neither `--callers` nor `--callees` is set, walks both directions.
    #[arg(long, help_heading = "Tracing")]
    pub callees: bool,

    /// Maximum traversal depth in either direction (default: 2).
    #[arg(long, value_name = "N", help_heading = "Tracing")]
    pub depth: Option<u32>,
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct ListArgs {
    /// Show discovered entry points.
    #[arg(long, help_heading = "Sections")]
    pub entry_points: bool,

    /// Show all discovered files.
    #[arg(long, help_heading = "Sections")]
    pub files: bool,

    /// Show active plugins.
    #[arg(long, help_heading = "Sections")]
    pub plugins: bool,

    /// Show the startup import weight of each runtime entry point in source
    /// bytes (not bundle size).
    ///
    /// Reports modules and source bytes loaded eagerly before the entry
    /// point runs, modules behind `import()` or workers, packages on the
    /// startup path, and single imports that keep the most bytes eager.
    /// Source bytes include types and comments; imports without the `type`
    /// keyword count as eager even if TypeScript erases them at build time.
    ///
    /// With `--base <REF>`, the listing also compares the eager closure of
    /// each runtime entry with the merge base of REF and HEAD, by module
    /// path. Fallow then also analyzes that commit in a temporary git
    /// worktree, which adds the time of a second analysis and of the
    /// checkout.
    #[arg(long, help_heading = "Sections")]
    pub entry_weight: bool,

    /// List the test files that reach a file changed since `--changed-since <REF>`
    /// (alias `--base <REF>`) through imports.
    ///
    /// A fast advisory subset for a local run or a pre-push check, not a
    /// replacement for the full suite in CI. Stdout gets one test path per
    /// line, for `vitest run`, `node --test`, or `bun test`. When the diff
    /// touches a lockfile, a `package.json`, a runner config, a setup file
    /// or a module that one of them imports, a `.env` file, a deleted
    /// source file, or a source file with an unresolved or computed import,
    /// stdout gets every test file and stderr names the reason. End-to-end specs (Playwright, Cypress, WebdriverIO) are never
    /// listed. Requires `--changed-since` (alias `--base`); the other listing flags are refused.
    ///
    /// With `--workspace <NAME>`, stdout gets only the test files of that
    /// package, relative to the package root, for a runner that starts in
    /// the package directory.
    #[arg(long, help_heading = "Sections", conflicts_with_all = ["entry_points", "files", "plugins", "entry_weight"])]
    pub affected_tests: bool,

    /// With `--affected-tests`, read only the commits from the merge base
    /// of `--base` to `HEAD`.
    ///
    /// Changes in the working tree and untracked files do not count. Use
    /// this flag in a pre-push hook that pushes `HEAD`: an edit that the
    /// push does not carry then does not change the selection. Fallow
    /// still reads the imports from the files on disk.
    #[arg(long, help_heading = "Sections", requires = "affected_tests")]
    pub committed_only: bool,

    /// List the files that a GitHub Actions `paths` filter misses although
    /// the code that it selects imports them at runtime.
    ///
    /// For the events of the filter, a change of only such a file does not
    /// start the workflow. The check is advisory and never changes the exit
    /// code. Fallow reads the `paths` and
    /// `paths-ignore` filters of `push`, `pull_request` and
    /// `pull_request_target` in `.github/workflows`. It reports a filter that
    /// selects most of the files that its code imports from outside the
    /// matching pattern, and misses some. A filter that misses at least as
    /// many as it selects is narrow on purpose, and only the JSON output
    /// names it. Type-only imports do not count. Imports from tests, stories,
    /// tool configs and files in a `scripts` directory do not count. The
    /// project root must be the root of the git repository.
    /// To accept a filter, put `# fallow-ignore-next-line workflow-path-gap`
    /// on the line before its `paths` key.
    #[arg(long, help_heading = "Sections", conflicts_with_all = ["affected_tests", "path"])]
    pub workflow_paths: bool,

    /// Limit listed files, entry points, and entry weights to this file or
    /// directory (default: whole project). Fallow still builds the full
    /// project graph.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct DuplicationArgs {
    #[command(flatten)]
    pub rules: crate::rule_selection_args::RuleSelectionArgs<4>,
    /// Match exact tokens (default), local renames (structural) or all names
    /// and literals (loose).
    #[arg(long, help_heading = "Detection")]
    pub mode: Option<DuplicationMode>,

    /// Enable function-scoped near-miss clone detection.
    #[arg(long, help_heading = "Detection")]
    pub near: bool,

    /// Minimum token count for a clone group, 1 or more. Defaults to the
    /// config file value, or `50` if unset.
    #[arg(long, help_heading = "Detection", value_parser = parse_min_tokens)]
    pub min_tokens: Option<usize>,

    /// Minimum line count for a clone group. Defaults to the config file
    /// value, or `5` if unset.
    #[arg(long, help_heading = "Detection")]
    pub min_lines: Option<usize>,

    /// Minimum number of instances before reporting a clone group. Raise
    /// this to skip pair-only clones and focus on wider duplication.
    /// Defaults to the config file value, or `2` if unset.
    #[arg(long, help_heading = "Detection", value_parser = parse_min_occurrences)]
    pub min_occurrences: Option<usize>,

    /// Report only the clone groups with instances in two or more directories.
    #[arg(long, help_heading = "Detection")]
    pub skip_local: bool,

    /// Enable cross-language detection by stripping TypeScript type
    /// annotations to match TS and JS files.
    #[arg(long, help_heading = "Detection")]
    pub cross_language: bool,

    /// Exclude imports, re-exports, and top-level static `require` bindings
    /// from clone detection (default). Pass `--no-ignore-imports` to
    /// include them.
    #[arg(long, help_heading = "Detection")]
    pub ignore_imports: bool,

    /// Include imports, re-exports and top-level static `require` bindings
    /// in clone detection, overriding the default exclusion.
    #[arg(long, help_heading = "Detection", conflicts_with = "ignore_imports")]
    pub no_ignore_imports: bool,

    /// Exclude files and directories reached through symlinks (default).
    /// Use --no-ignore-symlinks to include them with is_symlink set to true.
    #[arg(long, help_heading = "Detection")]
    pub ignore_symlinks: bool,

    /// Include symlinked clone instances, overriding
    /// `duplication.ignoreSymlinks: true` in the config file.
    #[arg(long, help_heading = "Detection", conflicts_with = "ignore_symlinks")]
    pub no_ignore_symlinks: bool,

    /// Reporting and gating profile for test-only clone groups (`standard` or
    /// `report-only`). Use `report-only` to report test-harness clones in a
    /// non-gating `test_harness_profile` section without affecting production
    /// thresholds or failure gates.
    #[arg(long, value_enum, help_heading = "Detection")]
    pub test_profile: Option<crate::duplication::CliTestDuplicationProfile>,

    /// Show only the N highest-ranked clone groups, ranked by size,
    /// instance count, and spread. `clone_families[]` narrows to the
    /// remaining groups while `stats` still covers the full project
    /// (`clone_groups_shown` and `clone_groups_omitted` report the split).
    /// Rejected with exit code 2 alongside `--group-by`, which computes
    /// per-bucket stats over all clone groups.
    #[arg(long, help_heading = "Output")]
    pub top: Option<usize>,

    /// Omit verbatim source code from clone instances in `--format json`
    /// output. File paths and line and column ranges remain included,
    /// cutting payload size on large reports.
    #[arg(long, help_heading = "Output")]
    pub no_fragments: bool,

    /// Trace clone groups at a file location (`FILE:LINE`, such as
    /// `src/utils.ts:42`) or by handle (`dup:<fingerprint>`, such as
    /// `dup:ebed5872f42424e8`).
    ///
    /// The trace of each group adds an extract-function suggestion and the
    /// estimated savings. A proposed function name is added when fallow can
    /// derive one.
    #[arg(long, help_heading = "Output")]
    #[arg(value_name = "FILE:LINE|dup:<fingerprint>")]
    pub trace: Option<String>,

    /// Fail if duplication exceeds this percentage. Zero permits no duplication.
    /// The gate is off when neither the command nor the config sets a limit.
    #[arg(
        long,
        allow_negative_numbers = true,
        value_parser = parse_duplication_threshold,
        help_heading = "Gates"
    )]
    pub threshold: Option<f64>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct FlagsArgs {
    /// Include a retirement report listing each flag and the reasons it can
    /// be retired. Advisory only; modifies nothing.
    #[arg(long, help_heading = "Sections")]
    pub retirement: bool,

    /// Keep only retirement rows matching this reason code (repeatable).
    #[arg(
        long = "reason",
        value_name = "CODE",
        requires = "retirement",
        help_heading = "Sections"
    )]
    pub reasons: Vec<flags::RetirementReasonArg>,

    /// Sort order for retirement rows.
    #[arg(
        long,
        value_name = "KEY",
        requires = "retirement",
        default_value = "age",
        help_heading = "Sections"
    )]
    pub sort: flags::RetirementSortArg,

    /// How to measure flag age: `blame` (fast lower bound), `pickaxe`
    /// (first commit adding the name, slower), or `off`.
    #[arg(
        long,
        value_name = "MODE",
        requires = "retirement",
        default_value = "blame",
        help_heading = "Detection"
    )]
    pub flag_age: flags::FlagAgeArg,

    /// Keep only retirement rows for flags at least this many days old.
    #[arg(
        long,
        value_name = "DAYS",
        requires = "retirement",
        help_heading = "Sections"
    )]
    pub min_age: Option<u64>,

    /// Path to an offline vendor flag export JSON file, enabling
    /// `fully-rolled-out`, `archived-in-vendor`, `missing-in-vendor`, and
    /// `vendor-only` reasons.
    #[arg(
        long,
        value_name = "FILE",
        requires = "retirement",
        help_heading = "Detection"
    )]
    pub flag_state: Option<std::path::PathBuf>,

    /// Show only the top N flags.
    #[arg(long, help_heading = "Output")]
    pub top: Option<usize>,

    /// Exit with code 1 if any flag in scope is older than this many days.
    /// Requires `--retirement`, and a `--flag-age` other than `off`.
    #[arg(
        long,
        value_name = "DAYS",
        requires = "retirement",
        help_heading = "Gates"
    )]
    pub max_flag_age: Option<u64>,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct SecurityArgs {
    #[command(flatten)]
    pub selectors: crate::rule_selection_args::RuleSelectionArgs<3>,
    #[command(subcommand)]
    pub subcommand: Option<SecuritySubcommand>,
    /// Path to runtime coverage input (a V8 directory, a single V8 JSON
    /// file, or an Istanbul `coverage-final.json`). Adds runtime execution
    /// state to `tainted-sink` candidates as a ranking signal. A single
    /// local capture is free; continuous or multi-capture monitoring
    /// requires a license (see `fallow license`).
    #[arg(long, help_heading = "Detection", value_name = "PATH")]
    pub runtime_coverage: Option<PathBuf>,
    /// Minimum invocation count to classify a function as a hot path when
    /// `--runtime-coverage` is set.
    #[arg(long, help_heading = "Detection", default_value_t = 100)]
    pub min_invocations_hot: u64,
    /// Only report security candidates in or reachable from the specified
    /// files (repeatable). Fallow still builds the full project graph and
    /// scopes output to matching anchors or trace hops.
    #[arg(long, help_heading = "Detection", value_name = "PATH")]
    pub file: Vec<std::path::PathBuf>,
    /// Opt-in regression gate: exit with code 8 when the change adds a
    /// security-sink candidate (`new`) or makes one reachable from an entry
    /// point (`newly-reachable`).
    ///
    /// `new` needs a diff source (`--changed-since`, `--diff-file`, or
    /// `--diff-stdin`) and checks changed lines only. `newly-reachable`
    /// compares with the merge base of `HEAD` and `--changed-since <ref>`; a
    /// diff-only input exits with code 2.
    ///
    /// On a failed verdict, human output says `REVIEW REQUIRED`. JSON
    /// output adds a `gate` block (`mode`, `verdict`, `new_count`), and
    /// SARIF output holds the verdict in `run.properties.fallowGate`.
    #[arg(long, help_heading = "Gates", value_name = "MODE")]
    pub gate: Option<security::SecurityGateArg>,
    /// Include unverified matches from all enabled categories for review.
    #[arg(long, help_heading = "Detection")]
    pub candidates: bool,
    /// Include the attack-surface inventory in JSON output.
    #[arg(long, help_heading = "Detection")]
    pub surface: bool,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

/// Parse `--threshold` and reject non-finite values or values outside `0..=100`.
fn parse_duplication_threshold(s: &str) -> Result<f64, String> {
    let value: f64 = s.parse().map_err(|_| format!("`{s}` is not a number"))?;
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        return Err(format!(
            "must be a finite number between 0 and 100 (got `{s}`)"
        ));
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}
