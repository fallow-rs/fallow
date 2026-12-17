//! The `fallow` root command: its help text and the global options.

use super::*;

const TOP_LEVEL_HELP_TEMPLATE: &str =
    "{about-with-newline}\n{usage-heading} {usage}{after-help}\n\nOptions:\n{options}";

// Macros instead of consts so `concat!` can assemble the short (`-h`) and
// long (`--help`) after-help surfaces from the same source fragments. The
// cheat sheet file ends with a newline, so one `\n` follows it below.
macro_rules! top_level_task_cheat_sheet {
    () => {
        include_str!("cli_task_cheat_sheet.txt")
    };
}

macro_rules! top_level_core_command_groups {
    () => {
        "\
Analysis:
  dead-code      Analyze unused code and dependency hygiene
  guard          Show which architecture rules apply to files before editing
  architecture   Check import cycles, boundaries, and policy rules after editing
  dupes          Find exact and structural code duplication
  health         Analyze complexity, maintainability, hotspots, and coverage gaps
  flags          Detect feature flag usage patterns
  security       Find local security candidates for verification (opt-in)
  similar-code   Find semantically similar functions for verification (opt-in, local)
  mutation       Measure how well tests detect code changes (opt-in, runs tests)
  audit          Review changed files for dead code, complexity, duplication, and styling

Workflow:
  watch          Re-run analysis as files change
  fix            Auto-fix safe unused-code findings"
    };
}

macro_rules! top_level_extended_command_groups {
    () => {
        "\
Project inspection:
  list              List discovered files, entry points, plugins, boundaries, workspaces, and startup import weight
  inspect           Inspect a file or exported symbol with bundled evidence
  trace             Trace a symbol's call chain or shortest import path (best-effort, syntactic)
  trace-error       Resolve runtime stack-trace frames to project definitions
  decision-surface  List structural decisions introduced by a change (advisory)
  workspaces        Show monorepo workspaces and discovery diagnostics
  explain           Explain an issue type without running analysis
  suppressions      List active fallow-ignore suppression markers
  impact            Show what fallow has done for you (opt-in, local-only)
  viz               Generate an interactive HTML map of the codebase

Setup and configuration:
  doctor            Diagnose project setup without running analysis or modifying files
  init              Create a fallow config file, optionally with a Git hook
  agent             Set up fallow for Claude Code, Codex, or Grok Build (formerly Cursor) in one pass
  audit-cache       Maintain reusable audit base-snapshot caches
  baselines         Prune committed baselines to remove resolved findings
  recommend         Recommend a project-tailored config file
  migrate           Upgrade a Fallow config or import a knip, jscpd, or stylelint config
  config            Show the resolved config and loaded config file
  config-schema     Print the JSON Schema for fallow config files
  plugin-schema     Print the JSON Schema for external plugin files
  plugin-check      Dry-run external plugins and report what they activate
  rule-pack         Manage declarative rule packs (policy-as-code)
  rule-pack-schema  Print the JSON Schema for rule pack files
  type-aware        Manage optional TypeScript type-aware analysis

Automation and CI:
  ci             Post and reconcile PR or MR comments, reviews, and check runs
  ci-template    Print or vendor CI integration templates
  report         Re-render saved JSON results as GitHub, GitLab, SARIF, or CodeClimate output
  hooks          Install or remove fallow-managed Git and coding-agent hooks
  setup-hooks    Deprecated: use `agent install` or `hooks install --target agent`

Runtime coverage:
  coverage       Set up or analyze runtime coverage
  cloud          Log in to Fallow Cloud and store a read-only API key
  license        Manage the runtime coverage license
  telemetry      Manage opt-in product telemetry

Reference:
  schema         Dump the CLI interface as machine-readable JSON
  feedback       Report a Fallow problem as a GitHub issue
  help           Print this message or the help of a command"
    };
}

const TOP_LEVEL_AFTER_HELP: &str = concat!(
    top_level_task_cheat_sheet!(),
    "\n",
    top_level_core_command_groups!(),
    "\n\nRun fallow --help for the complete command list."
);

pub const TOP_LEVEL_AFTER_LONG_HELP: &str = concat!(
    top_level_task_cheat_sheet!(),
    "\n",
    top_level_core_command_groups!(),
    "\n\n",
    top_level_extended_command_groups!(),
    "\n\n",
    "When no command is given, fallow runs dead-code, dupes, and health together.\n",
    "Use --only or --skip to select specific analyses."
);

#[derive(Parser)]
#[command(
    name = "fallow",
    about = "Keep TypeScript and JavaScript codebases clean: dead code, duplication, architecture rules, import cycles, complexity hotspots, styling drift, and PR gates",
    version,
    disable_version_flag = true,
    help_template = TOP_LEVEL_HELP_TEMPLATE,
    after_help = TOP_LEVEL_AFTER_HELP,
    after_long_help = TOP_LEVEL_AFTER_LONG_HELP
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Limit reported findings to this file or directory (default: whole project).
    /// Fallow still builds the full project graph and narrows only the reported findings.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// Print version. Accepts `-v`, `-V`, and `--version`.
    #[arg(
        short = 'v',
        visible_short_alias = 'V',
        long = "version",
        action = clap::ArgAction::Version
    )]
    pub version: Option<bool>,

    /// Project root directory.
    #[arg(short, long, global = true, help_heading = "Project")]
    pub root: Option<PathBuf>,

    /// Path to a config file (`.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, or `.fallow.toml`).
    #[arg(short, long, global = true, help_heading = "Project")]
    pub config: Option<PathBuf>,

    /// Allow trusted config files to extend HTTPS URLs.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Project")]
    pub allow_remote_extends: bool,

    /// Output format (alias: `--output`).
    #[arg(
        short,
        long,
        visible_alias = "output",
        global = true,
        default_value = "human",
        help_heading = "Output"
    )]
    pub format: Format,

    #[command(flatten)]
    pub json: crate::json_style::JsonPresentationArgs,

    /// Suppress progress output. On `audit`, print only actionable findings.
    #[arg(short, long, global = true, help_heading = "Output")]
    pub quiet: bool,

    /// Scope the findings to the files changed since this git ref (for example `main` or `HEAD~5`).
    ///
    /// Project-level dependency findings and clone groups with one changed
    /// instance stay in the report. With the default `new-only` gate,
    /// `fallow audit` also keeps an unused file or export that the change made
    /// unused.
    ///
    /// Replaces any per-package refs configured under `workspaces.changedSince`
    /// for this run. On `fallow list --entry-weight`, compares the eager
    /// closure of each runtime entry with this ref instead. On
    /// `fallow list --affected-tests`, selects the tests for the files changed
    /// since this ref.
    #[arg(long, visible_alias = "base", global = true, help_heading = "Scope")]
    pub changed_since: Option<String>,

    /// Ignore per-package refs in `workspaces.changedSince` for this run.
    ///
    /// Analyzes every workspace in full scope, such as when saving or gating a
    /// whole-project baseline. Global `--changed-since`, `--workspace`, and
    /// `--diff-file` scopes still apply.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Scope")]
    pub no_package_baselines: bool,

    /// Unified diff file for line-level scoping. Pass `-` to read from stdin.
    /// Project-level findings still appear. If both `--diff-file` and
    /// `--changed-since` are set, the diff controls finding scope while
    /// `--changed-since` controls file discovery.
    #[arg(
        hide_short_help = true,
        long = "diff-file",
        value_name = "PATH",
        global = true,
        help_heading = "Scope"
    )]
    pub diff_file: Option<PathBuf>,

    /// Read a unified diff from stdin. Equivalent to `--diff-file -`.
    #[arg(
        hide_short_help = true,
        long = "diff-stdin",
        global = true,
        help_heading = "Scope"
    )]
    pub diff_stdin: bool,

    /// Import change history from a `fallow-churn/v1` JSON file instead of `git log`.
    /// Enables hotspots, ownership, and refactoring targets in projects without
    /// Git (such as Arc, Mercurial, or Perforce), resolved relative to `--root`.
    /// Affects `health --hotspots`, `--ownership`, and `--targets` only; `audit`,
    /// `impact`, and `--changed-since` still require Git.
    #[arg(
        hide_short_help = true,
        long = "churn-file",
        value_name = "PATH",
        global = true,
        help_heading = "Project"
    )]
    pub churn_file: Option<PathBuf>,

    /// Skip source files larger than this size in megabytes (default: 5). Pass
    /// `0` for no limit.
    ///
    /// Prevents out-of-memory errors from multi-megabyte generated or vendored
    /// files. Declaration files (`.d.ts`) are always analyzed. Skipped files
    /// are reported and excluded from analysis. Also settable via
    /// `FALLOW_MAX_FILE_SIZE`.
    #[arg(
        hide_short_help = true,
        long = "max-file-size",
        value_name = "MB",
        global = true,
        help_heading = "Scope"
    )]
    pub max_file_size: Option<u32>,

    /// Compare findings against a saved baseline file. Supported by bare
    /// `fallow`, `dead-code`, `architecture`, `dupes`, and `health`; other
    /// subcommands reject it. In bare combined mode, this applies to dead-code
    /// findings only; use `--health-baseline` and `--dupes-baseline` for the
    /// other analyses.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Baselines"
    )]
    pub baseline: Option<PathBuf>,

    /// How `--baseline` matches health findings: `count` (per file and
    /// category, default) or `identity` (per function identity).
    ///
    /// `identity` mode requires a baseline saved with
    /// `--baseline-mode identity` (such a baseline can still be read in `count`
    /// mode). A function's identity is its file path and function name, so
    /// renaming or moving a baselined function reports it as new; re-save the
    /// baseline after that refactor. Functions with the same name in one file,
    /// or unnamed functions, share an identity and can mask each other.
    ///
    /// Defaults to `count` if omitted. Saving without this flag refuses to
    /// overwrite an identity baseline; pass `--baseline-mode count` explicitly
    /// to downgrade it.
    #[arg(
        hide_short_help = true,
        long = "baseline-mode",
        value_enum,
        global = true,
        help_heading = "Baselines"
    )]
    pub baseline_mode: Option<BaselineModeArg>,

    /// Correlate this run with a previous opt-in telemetry run.
    ///
    /// Used only for opt-in telemetry follow-up measurement. Not treated as a
    /// path, repository, package, or user identifier.
    #[arg(
        long,
        global = true,
        value_name = "RUN_ID",
        hide = true,
        help_heading = "Project"
    )]
    pub parent_run: Option<String>,

    /// Save the current findings as a baseline file. Supported by bare
    /// `fallow`, `dead-code`, `architecture`, `dupes`, and `health`; other
    /// subcommands reject it. In bare combined mode, this saves the dead-code
    /// baseline only; save the others with
    /// `fallow health --save-baseline health-baseline.json` and
    /// `fallow dupes --save-baseline dupes-baseline.json`. The path must resolve inside the project
    /// root, its Git work tree, the CI workspace, or a temp directory.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Baselines"
    )]
    pub save_baseline: Option<PathBuf>,

    /// Ignore baseline files configured under `baselines` (and `audit.*Baseline`
    /// on `fallow audit`) for this run, reporting all findings. Cannot be
    /// combined with a baseline file flag. Unlike `--no-package-baselines`,
    /// this does not affect `workspaces.changedSince` refs.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Baselines"
    )]
    pub no_baseline: bool,

    /// Enable production mode: exclude test, story, and dev files, keep only
    /// start and build scripts, and report type-only dependencies.
    #[arg(long, global = true, help_heading = "Scope")]
    pub production: bool,

    /// Disable production mode for every analysis, overriding
    /// `production: true` in the config file and `FALLOW_PRODUCTION`. Conflicts
    /// with `--production`.
    #[arg(
        hide_short_help = true,
        long = "no-production",
        global = true,
        conflicts_with = "production",
        help_heading = "Scope"
    )]
    pub no_production: bool,

    /// Run dead-code analysis in production mode during a bare combined run.
    ///
    /// `FALLOW_PRODUCTION_DEAD_CODE` sets the same mode and takes precedence
    /// over `FALLOW_PRODUCTION`.
    #[arg(
        hide_short_help = true,
        long = "production-dead-code",
        help_heading = "Scope"
    )]
    pub production_dead_code: bool,

    /// Run health analysis in production mode during a bare combined run.
    ///
    /// `FALLOW_PRODUCTION_HEALTH` sets the same mode and takes precedence over
    /// `FALLOW_PRODUCTION`.
    #[arg(
        hide_short_help = true,
        long = "production-health",
        help_heading = "Scope"
    )]
    pub production_health: bool,

    /// Run duplication analysis in production mode during a bare combined run.
    ///
    /// `FALLOW_PRODUCTION_DUPES` sets the same mode and takes precedence over
    /// `FALLOW_PRODUCTION`.
    #[arg(
        hide_short_help = true,
        long = "production-dupes",
        help_heading = "Scope"
    )]
    pub production_dupes: bool,

    /// Scope output to selected workspaces. Accepts exact names, glob patterns,
    /// and `!`-prefixed negations, comma-separated or repeated.
    #[arg(
        short,
        long,
        global = true,
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub workspace: Option<Vec<String>>,

    /// Scope output to workspaces changed since the given git ref. Requires Git
    /// and conflicts with `--workspace`.
    ///
    /// A ref that Git cannot resolve is an error (exit code 2).
    #[arg(long, global = true, value_name = "REF", help_heading = "Scope")]
    pub changed_workspaces: Option<String>,

    /// Group output by CODEOWNERS owner (`owner`), first path component
    /// (`directory`), workspace package (`package`), or GitLab CODEOWNERS
    /// section (`section`).
    ///
    /// Aliases: `team` and `codeowner` for `owner`, `workspace` and `pkg` for
    /// `package`, `gl-section` for `section`.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub group_by: Option<GroupBy>,

    /// Keep only matching groups from a `--group-by` health run. Accepts exact
    /// group keys, glob patterns, and `!`-prefixed negations, comma-separated
    /// or repeated. Project-level sections are not filtered. Supported by
    /// `fallow health` only.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_delimiter = ',',
        value_name = "KEY",
        requires = "group_by",
        help_heading = "Output"
    )]
    pub group: Option<Vec<String>>,

    /// Include metric definitions and rule descriptions in the output.
    ///
    /// JSON output adds the definitions under `_meta`. Human output prints a
    /// `Description:` line under each section header.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub explain: bool,

    /// Show per-pattern counts of skipped files: default duplicate ignores on
    /// `dupes` and `audit`, and built-in discovery ignores on `dead-code`,
    /// `audit`, and bare `fallow`.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub explain_skipped: bool,

    /// Show only category counts without individual findings.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub summary: bool,

    /// CI mode: equivalent to `--format sarif --fail-on-issues --quiet`.
    #[arg(long, global = true, help_heading = "Gates")]
    pub ci: bool,

    /// Exit with code 1 if findings are reported, including commands that
    /// normally exit 0 (`dupes`, and bare `fallow` in JSON, SARIF, CodeClimate,
    /// GitHub, comment, and review formats).
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_issues: bool,

    /// Fail audit on counted warnings. On other analyses, use --fail-on-issues.
    #[arg(
        long,
        global = true,
        hide_short_help = true,
        help_heading = "Gates",
        conflicts_with = "no_findings_gate"
    )]
    pub fail_on_findings: bool,

    /// Disable default findings gates. Explicit thresholds and other gates still apply.
    #[arg(long, global = true, hide_short_help = true, help_heading = "Gates")]
    pub no_findings_gate: bool,

    /// Write SARIF output to a file in addition to the primary `--format`
    /// output. Supported by bare `fallow`, `dead-code`, `architecture`, and
    /// `security`. The path must resolve inside the project root, its Git work
    /// tree, the CI workspace, or a temp directory.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Output"
    )]
    pub sarif_file: Option<PathBuf>,

    /// Write the JSON report to a file in addition to the primary `--format`
    /// output, for example to keep the full report as a CI artifact while the
    /// log shows `human` output. The file holds what `--format json` prints;
    /// `--pretty` indents it, `--lean` changes stdout only. Supported by bare
    /// `fallow`, `dead-code`, `architecture`, `dupes`, `health`, `audit`, and
    /// `security`. The path must resolve inside the project root, its Git
    /// work tree, the CI workspace, or a temp directory.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Output"
    )]
    pub json_file: Option<PathBuf>,

    /// Write the report to a file instead of stdout, without ANSI colors, for
    /// any `--format`. Progress and confirmation messages stay on stderr. The
    /// path must resolve inside the project root, its Git work tree, the CI
    /// workspace, or a temp directory.
    #[arg(
        short = 'o',
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Output"
    )]
    pub output_file: Option<PathBuf>,

    /// Prefix prepended to file paths in CI formats (`github-annotations`,
    /// `github-summary`, `codeclimate`, `pr-comment-github`,
    /// `pr-comment-gitlab`, `review-github`, and `review-gitlab`).
    ///
    /// CI platforms expect repository-root-relative paths, so projects in a
    /// subdirectory (such as `packages/app/`) need that prefix. Fallow detects
    /// the offset from the Git repository root automatically; pass this flag to
    /// override it, or pass an empty string to emit paths relative to `--root`.
    #[arg(
        hide_short_help = true,
        long = "report-path-prefix",
        visible_alias = "annotations-path-prefix",
        global = true,
        value_name = "PREFIX",
        help_heading = "Output"
    )]
    pub report_path_prefix: Option<String>,

    /// Exit with code 1 if finding counts increase beyond `--tolerance`
    /// compared to a regression baseline.
    ///
    /// With `list --entry-weight`, fails if any entry point's eager source
    /// bytes grow beyond the tolerance instead of only reporting the change.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_regression: bool,

    /// Exit with code 1 if a loaded `--baseline` has any entry that matches no
    /// finding in this run, or any health entry that can tighten to a lower
    /// severity bucket.
    ///
    /// Stricter than the default warning: fails on any stale or tightenable
    /// entry instead of waiting for a quarter of the baseline to go stale.
    /// Applies in every output format. JSON output always includes
    /// `gate_outcomes["stale-baseline"]`; this flag marks it `enforced`, sets
    /// the exit code to 1, and prints a line to stderr. Inactive if no baseline
    /// is loaded, on partial-project runs, on `health` or `dupes` in production
    /// mode, under `health --report-only`, or on `fallow audit` (which always
    /// analyzes changed files only); in those cases Fallow notes why the gate
    /// was skipped.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_stale_baseline: bool,

    /// Exit with code 1 if a loaded baseline adds any key that was absent from
    /// the same baseline file at the base ref.
    ///
    /// Keeps committed baselines shrink-only: adding a finding and re-saving
    /// the baseline in the same commit fails this gate and lists each new key
    /// on stderr. Renamed files and moved lines produce new keys and count as
    /// growth. Compares against `--baseline-base`, or the `fallow audit` base
    /// (`--changed-since` or `--base`, then `FALLOW_AUDIT_BASE`, then the
    /// merge-base with the upstream or remote default branch). A baseline file
    /// that does not exist at the base ref passes with a note; an unresolvable
    /// base ref (such as in a shallow clone) exits with code 2. Applies to
    /// `dead-code`, `architecture`, `dupes`, `health`, `audit`, and bare
    /// `fallow`, and sets `gate_outcomes["baseline-growth"]` in JSON output.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_baseline_growth: bool,

    /// Git ref that `--fail-on-baseline-growth` compares the baseline against.
    /// Defaults to the `fallow audit` base resolution. Requires
    /// `--fail-on-baseline-growth`.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "REF",
        help_heading = "Gates"
    )]
    pub baseline_base: Option<String>,

    /// Exit with code 1 if Fallow cannot parse a source file cleanly.
    ///
    /// Enables the `parse-error` gate: any file with a `source-parse-degraded`
    /// or `source-nesting-too-deep` entry in `workspace_diagnostics[]` fails
    /// the run and is listed in `gate_outcomes["parse-error"]`. Off by default
    /// because valid syntax newer than the parser can trigger parse errors.
    /// Applies to `dead-code`, `architecture`, `health`, `audit`, and bare
    /// `fallow`, in every output format. Also configurable via
    /// `failOnParseError` in the config file. `health --report-only` never
    /// fails a run.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_parse_error: bool,

    /// Allowed finding count increase before flagging a regression (default: 0).
    ///
    /// With `list --entry-weight`, sets the allowed growth in eager source
    /// bytes per entry point as a byte count (for example `1024`) or percentage
    /// (for example `5%`).
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "TOLERANCE",
        default_value = "0",
        help_heading = "Gates"
    )]
    pub tolerance: String,

    /// Path to the regression baseline file.
    ///
    /// Without this flag, fallow uses `regression.baseline` from the config
    /// file.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Baselines"
    )]
    pub regression_baseline: Option<PathBuf>,

    /// Save the current finding counts as a regression baseline. Omit PATH to
    /// update regression.baseline in the discovered fallow config (or create
    /// .fallowrc.json when none exists), or pass PATH to write a standalone
    /// file. PATH must resolve inside the project root, its Git work tree,
    /// the CI workspace, or a temp directory.
    #[expect(
        clippy::option_option,
        reason = "clap pattern: None=not passed, Some(None)=flag only (write to config), Some(Some(path))=write to file"
    )]
    #[arg(hide_short_help = true, long, global = true, value_name = "PATH", num_args = 0..=1, default_missing_value = "", help_heading = "Baselines")]
    pub save_regression_baseline: Option<Option<String>>,

    /// Run only the specified analyses in bare combined mode (comma-separated).
    ///
    /// Values: `dead-code` (alias `check`), `dupes` (alias `duplication`),
    /// `health`, `architecture`. `--only architecture` runs the dead-code
    /// analysis and reports only import cycles, boundary violations and policy
    /// violations. `--only-analyses` is the version 4 name of this option.
    #[arg(
        long,
        visible_alias = "only-analyses",
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub only: Vec<AnalysisKind>,

    /// Skip the specified analyses in bare combined mode (comma-separated).
    ///
    /// Values: `dead-code` (alias `check`), `dupes` (alias `duplication`),
    /// `health`, `architecture`. `--skip architecture` removes import cycles,
    /// boundary violations and policy violations from the dead-code section.
    /// `--skip-analyses` is the version 4 name of this option.
    #[arg(
        long,
        visible_alias = "skip-analyses",
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub skip: Vec<AnalysisKind>,

    /// Override duplication detection mode in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-mode",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_mode: Option<DupesMode>,

    /// Enable function-scoped near-miss clone detection in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-near",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_near: bool,

    /// Override duplication threshold percentage in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-threshold",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_threshold: Option<f64>,

    /// Override the minimum token count for a clone group in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-min-tokens",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_min_tokens: Option<usize>,

    /// Override the minimum line count for a clone group in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-min-lines",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_min_lines: Option<usize>,

    /// Override the minimum number of instances for a clone group in combined mode (must be >= 2).
    #[arg(hide_short_help = true, long = "dupes-min-occurrences", global = true, value_parser = parse_min_occurrences, help_heading = "Duplication")]
    pub dupes_min_occurrences: Option<usize>,

    /// Report only the clone groups with instances in two or more directories in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-skip-local",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_skip_local: bool,

    /// Enable cross-language duplicate detection in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-cross-language",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_cross_language: bool,

    /// Exclude imports, re-exports and top-level static `require` bindings
    /// from duplicate detection in combined mode (default). Pass `--dupes-no-ignore-imports` to include them.
    #[arg(
        hide_short_help = true,
        long = "dupes-ignore-imports",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_ignore_imports: bool,

    /// Include imports, re-exports and top-level static `require` bindings
    /// in duplicate detection in combined mode, overriding the default exclusion.
    #[arg(
        hide_short_help = true,
        long = "dupes-no-ignore-imports",
        global = true,
        conflicts_with = "dupes_ignore_imports",
        help_heading = "Duplication"
    )]
    pub dupes_no_ignore_imports: bool,

    /// Exclude symlinked clone instances in combined mode.
    #[arg(
        hide_short_help = true,
        long = "dupes-ignore-symlinks",
        global = true,
        help_heading = "Duplication"
    )]
    pub dupes_ignore_symlinks: bool,

    /// Include symlinked clone instances in combined mode, overriding
    /// `duplicates.ignoreSymlinks: true` in the config file.
    #[arg(
        hide_short_help = true,
        long = "dupes-no-ignore-symlinks",
        global = true,
        conflicts_with = "dupes_ignore_symlinks",
        help_heading = "Duplication"
    )]
    pub dupes_no_ignore_symlinks: bool,

    /// Compute the health score in combined mode.
    #[arg(hide_short_help = true, long, help_heading = "Health")]
    pub score: bool,

    /// Compare current health metrics against the most recent saved snapshot.
    ///
    /// Implies `--score`. Snapshots are in `.fallow/snapshots/`. Without a
    /// snapshot, fallow prints a note to stderr and the run continues.
    #[arg(hide_short_help = true, long, help_heading = "Health")]
    pub trend: bool,

    /// Compare current health metrics against a specific snapshot file in
    /// combined mode. Implies `--trend` and `--score`.
    #[arg(
        hide_short_help = true,
        long,
        value_name = "PATH",
        help_heading = "Health"
    )]
    pub trend_from: Option<PathBuf>,

    /// Save a health snapshot for trend tracking in combined mode. Omit `PATH`
    /// to write under `.fallow/snapshots/`, or pass a path inside the project
    /// root, its Git work tree, the CI workspace, or a temp directory.
    #[expect(
        clippy::option_option,
        reason = "clap pattern: None=not passed, Some(None)=default path, Some(Some(path))=custom path"
    )]
    #[arg(hide_short_help = true, long, value_name = "PATH", num_args = 0..=1, default_missing_value = "", help_heading = "Health")]
    pub save_snapshot: Option<Option<String>>,

    /// Path to Istanbul or raw V8 coverage data for measured CRAP scores in
    /// combined mode. Also settable via `FALLOW_COVERAGE` or `health.coverage`.
    #[arg(
        hide_short_help = true,
        long,
        value_name = "PATH",
        help_heading = "Health"
    )]
    pub coverage: Option<PathBuf>,

    /// Absolute path prefix to strip from coverage file paths in combined mode.
    /// Also settable via `FALLOW_COVERAGE_ROOT` or `health.coverageRoot`.
    #[arg(
        hide_short_help = true,
        long = "coverage-root",
        value_name = "PATH",
        help_heading = "Health"
    )]
    pub coverage_root: Option<PathBuf>,

    /// Compare clone groups against a saved baseline in combined mode (created
    /// by `fallow dupes --save-baseline`).
    #[arg(
        hide_short_help = true,
        long = "dupes-baseline",
        value_name = "PATH",
        help_heading = "Baselines"
    )]
    pub dupes_baseline: Option<PathBuf>,

    /// Compare health findings against a saved baseline in combined mode
    /// (created by `fallow health --save-baseline`).
    #[arg(
        hide_short_help = true,
        long = "health-baseline",
        value_name = "PATH",
        help_heading = "Baselines"
    )]
    pub health_baseline: Option<PathBuf>,

    /// Report unused exports in entry points instead of marking them as used.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Scope")]
    pub include_entry_exports: bool,

    /// Include unused exports, types, class members, enum members, and
    /// namespace escapes inside unused files. Hidden by default (since
    /// deleting the file removes them) and counted in `cascade_hidden`.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub show_cascade: bool,

    /// Enable opt-in TypeScript type-aware analysis for project-wide symbol
    /// resolution. Does not emit compiler diagnostics or typed lint findings.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Type-aware"
    )]
    pub type_aware: bool,

    /// Disable type-aware analysis even if `typeAware.enabled` or
    /// `FALLOW_TYPE_AWARE` is set, keeping this run purely syntactic.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        conflicts_with = "type_aware",
        help_heading = "Type-aware"
    )]
    pub no_type_aware: bool,

    /// Path to a TypeScript `tsconfig.json` file for type-aware analysis (repeatable).
    #[arg(hide_short_help = true, long, global = true, value_name = "PATH", action = clap::ArgAction::Append, help_heading = "Type-aware")]
    pub type_aware_project: Vec<PathBuf>,

    /// Control whether incomplete type-aware analysis is advisory (`best-effort`)
    /// or fails the gate (`complete`).
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_enum,
        help_heading = "Type-aware"
    )]
    pub type_aware_require: Option<TypeAwareRequireArg>,

    /// Disable incremental caching.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Performance"
    )]
    pub no_cache: bool,

    /// Number of worker threads to use.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Performance"
    )]
    pub threads: Option<usize>,

    /// Print per-stage timing breakdown.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Performance"
    )]
    pub performance: bool,
}
