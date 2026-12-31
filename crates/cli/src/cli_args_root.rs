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
Analyze:
  dead-code      Analyze unused code and dependency hygiene
  duplication    Find exact and structural code duplication
  health         Analyze complexity, maintainability, hotspots and coverage gaps
  architecture   Check import cycles, boundaries and policy rules
  security       Find local security candidates for verification (opt-in)
  flags          Detect feature flag usage
  similar-code   Find semantically similar functions for verification (opt-in, local)
  mutation       Measure how well tests detect code changes (opt-in, runs tests)

Review:
  audit          Review changed code (--brief, --decisions)"
    };
}

macro_rules! top_level_extended_command_groups {
    () => {
        "\
Look up:
  inspect        Inspect a file or exported symbol
  trace          Trace a symbol, an import path or a runtime error
  guard          Show which architecture rules apply before edits
  explain        Explain a rule
  project        Inspect the project (info, boundaries, workspaces, suppressions, impact)

Act:
  fix            Apply safe fixes
  watch          Run analysis when files change

Project:
  init           Create a configuration or a project guide
  doctor         Check the project setup
  migrate        Upgrade or import a configuration
  setup          Set up tools (hooks, agent, ci-template, type-aware, recommend)
  config         Manage configuration (show, plugins, rule-pack, baselines, cache)

Output:
  report         Convert saved JSON reports
  viz            Generate an interactive map
  schema         Print CLI capabilities or a schema
  help           Print help for a command"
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
    "When no command is given, fallow runs dead-code, duplication, and health together.\n",
    "Use --only-analyses or --skip-analyses to select specific analyses."
);

#[derive(Parser)]
#[command(
    name = "fallow",
    about = "Keep TypeScript and JavaScript codebases clean: dead code, duplication, architecture rules, import cycles, complexity hotspots, styling drift, and PR gates",
    version,
    disable_version_flag = true,
    help_template = TOP_LEVEL_HELP_TEMPLATE,
    after_help = TOP_LEVEL_AFTER_HELP,
    after_long_help = crate::ext_dispatch::long_help()
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub global: GlobalArgs,
}

impl std::ops::Deref for Cli {
    type Target = GlobalArgs;

    fn deref(&self) -> &Self::Target {
        &self.global
    }
}

/// Execution policy for JavaScript and TypeScript code configs (`--code-config`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CodeConfigArg {
    /// Evaluate `fallow.config.{ts,mts,js,mjs}` in a worker child process.
    Allow,
    /// Refuse `fallow.config.{ts,mts,js,mjs}` with exit code 2 (`FALLOW_CODE_CONFIG_UNTRUSTED`).
    Deny,
}

impl From<CodeConfigArg> for fallow_config::CodeConfigTrust {
    fn from(arg: CodeConfigArg) -> Self {
        match arg {
            CodeConfigArg::Allow => Self::Allow,
            CodeConfigArg::Deny => Self::Deny,
        }
    }
}

// Build the global options in a separate frame from the subcommands.
#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct GlobalArgs {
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

    /// Path to a config file (`.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, `.fallow.toml`, or `fallow.config.{ts,mts,js,mjs}`).
    #[arg(short, long, global = true, help_heading = "Project")]
    pub config: Option<PathBuf>,

    /// Allow trusted config files to extend HTTPS URLs.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Project")]
    pub allow_remote_extends: bool,

    /// Execution policy for JavaScript and TypeScript code config files (`allow` or `deny`).
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_enum,
        help_heading = "Project"
    )]
    pub code_config: Option<CodeConfigArg>,

    /// Output format.
    #[arg(
        short,
        long,
        global = true,
        default_value = "human",
        help_heading = "Output"
    )]
    pub format: Format,

    #[command(flatten)]
    pub json: JsonPresentationArgs,

    /// Suppress progress output. On `audit`, print only actionable findings.
    #[arg(short, long, global = true, help_heading = "Output")]
    pub quiet: bool,

    /// Scope the findings to the files changed since this git ref (for example `main` or `HEAD~5`).
    ///
    /// Project-level dependency findings and clone groups with one changed
    /// instance stay in the report. With the default `new-only` gate,
    /// `fallow audit` also keeps each dead-code finding that the change
    /// introduced in another file, and leaves out the old dependency findings
    /// of an unchanged manifest.
    ///
    /// Replaces any per-package refs configured under `workspaces.changedSince`
    /// for this run. On `fallow project info --entry-weight`, compares the eager
    /// closure of each runtime entry with this ref instead. On
    /// `fallow project info --affected-tests`, selects the tests for the files changed
    /// since this ref. An unresolved comparison exits with code 2.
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
    /// `fallow`, `dead-code`, `architecture`, `duplication`, and `health`. For
    /// `migrate v4`, it names a saved baseline to convert. Other subcommands
    /// reject it. In bare combined mode, this applies to dead-code
    /// findings only. Set `baselines.health` and `baselines.duplication` for the other analyses.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Baselines"
    )]
    pub baseline: Option<PathBuf>,

    /// Match health findings by file, function name and category.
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
    /// `fallow`, `dead-code`, `architecture`, `duplication`, and `health`; other
    /// subcommands reject it. In bare combined mode, this saves the dead-code
    /// baseline only; save the others with
    /// `fallow health --save-baseline health-baseline.json` and
    /// `fallow duplication --save-baseline duplication-baseline.json`. The path must resolve inside the project
    /// root, its Git work tree, the CI workspace, or a temp directory.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Baselines"
    )]
    pub save_baseline: Option<PathBuf>,

    /// Ignore files configured under `baselines` for this run. Cannot be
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
    /// `FALLOW_PRODUCTION_DUPLICATION` sets the same mode and takes precedence over
    /// `FALLOW_PRODUCTION`.
    #[arg(
        hide_short_help = true,
        long = "production-duplication",
        help_heading = "Scope"
    )]
    pub production_duplication: bool,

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
    /// `duplication` and `audit`, and built-in discovery ignores on `dead-code`,
    /// `audit`, and bare `fallow`.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub explain_skipped: bool,

    /// Show only category counts without individual findings.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub summary: bool,

    /// CI mode: equivalent to `--format sarif --fail-on-findings --quiet`.
    #[arg(long, global = true, help_heading = "Gates")]
    pub ci: bool,

    /// Promote warnings to errors and fail on any clone group or security candidate.
    /// Error findings and configured thresholds already fail in every format.
    /// On audit, fail the verdict on counted warnings. Each finding keeps its severity.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_findings: bool,

    /// Report default findings verdicts without enforcing them. Explicit gates stay active.
    /// Do not combine with --fail-on-findings or --ci.
    #[arg(long, global = true, help_heading = "Gates")]
    pub no_findings_gate: bool,

    /// Print findings and gate verdicts without failing the analysis on them.
    /// Invalid input, execution errors and incomplete required comparisons still fail.
    #[arg(long, global = true, help_heading = "Gates")]
    pub report_only: bool,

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
    /// `fallow`, `dead-code`, `architecture`, `duplication`, `health`, `audit`, and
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
    /// With `project info --entry-weight`, fails if any entry point's eager source
    /// bytes grow beyond the tolerance instead of only reporting the change.
    ///
    /// With `mutation --compare`, fails if this run no longer detects a mutant
    /// that the saved report detects. Exits with code 2 if the two runs do not
    /// support a verdict.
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
    /// is loaded. A required comparison that cannot run over the whole project
    /// exits with code 2.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_stale_baseline: bool,

    /// Exit with code 1 if a loaded baseline adds any key that was absent from
    /// the same baseline file at the base ref.
    ///
    /// Keeps committed baselines shrink-only: adding a finding and re-saving
    /// the baseline in the same commit fails this gate and lists each new key
    /// on stderr. A line shift keeps the same finding key. Compares against `--baseline-base`, or the `fallow audit` base
    /// (`--changed-since` or `--base`, then `FALLOW_AUDIT_BASE`, then the
    /// merge-base with the upstream or remote default branch). A baseline file
    /// that does not exist at the base ref passes with a note; an unresolvable
    /// base ref (such as in a shallow clone) exits with code 2. Applies to
    /// `dead-code`, `architecture`, `duplication`, `health`, `audit`, and bare
    /// `fallow`, and sets `gate_outcomes["baseline-growth"]` in JSON output.
    /// For `fallow audit`, `audit.failOnBaselineGrowth` in the config also
    /// turns the gate on.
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
    /// Applies to `dead-code`, `architecture`, `duplication`, `health`,
    /// `audit`, and bare `fallow`, in every output format. Also configurable
    /// via `failOnParseError` in the config file.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Gates")]
    pub fail_on_parse_error: bool,

    /// Allowed finding count increase before flagging a regression (default: 0).
    ///
    /// With `project info --entry-weight`, sets the allowed growth in eager source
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
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Baselines"
    )]
    pub regression_baseline: Option<PathBuf>,

    /// Save the current finding counts in the specified regression baseline file.
    #[expect(
        clippy::option_option,
        reason = "clap pattern: None=not passed, Some(None)=flag only (migration error), Some(Some(path))=write to file"
    )]
    #[arg(hide_short_help = true, long, global = true, value_name = "PATH", num_args = 0..=1, default_missing_value = "", help_heading = "Baselines")]
    pub save_regression_baseline: Option<Option<String>>,

    /// Run only the specified analyses in bare combined mode (comma-separated).
    ///
    /// Values: `dead-code`, `duplication`, `health`, `architecture`.
    /// Use `--only-analyses architecture` for cycles, boundaries and policy rules.
    #[arg(long = "only-analyses", value_delimiter = ',', help_heading = "Scope")]
    pub only: Vec<AnalysisKind>,

    /// Skip the specified analyses in bare combined mode (comma-separated).
    ///
    /// Values: `dead-code`, `duplication`, `health`, `architecture`.
    /// Use `--skip-analyses architecture` to omit cycles, boundaries and policy rules.
    #[arg(long = "skip-analyses", value_delimiter = ',', help_heading = "Scope")]
    pub skip: Vec<AnalysisKind>,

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

    /// Allow trusted type-aware runs on `tsrs` to execute TypeScript content
    /// mappers (`runExternalCode`). Disabled by default and never configurable
    /// from repository config files. Also settable via
    /// `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE`.
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        help_heading = "Type-aware"
    )]
    pub type_aware_run_external_code: bool,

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
        allow_negative_numbers = true,
        value_parser = parse_threads,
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

/// Global flags that change how the JSON document is written.
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct JsonPresentationArgs {
    /// Indent JSON output for readability. Requires JSON output.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub pretty: bool,

    /// Compact JSON output for dead-code, health, and combined reports by omitting empty arrays and zero summary counts, grouping workspace diagnostics, capping health tables, and moving repeated action text to `_meta.actions`. Exits with code 2 on unsupported commands or non-JSON output.
    ///
    /// Run without `--lean` for the full diagnostic list and uncapped tables.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub lean: bool,

    /// With `--lean`, keep all rows in health tables (`hotspots`, `file_scores`, `large_functions`).
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        requires = "lean",
        help_heading = "Output"
    )]
    pub full_tables: bool,
}

/// Maximum number of worker threads accepted by `--threads`.
pub const MAX_THREADS: usize = fallow_engine::thread_pool::MAX_THREADS;

fn parse_threads(s: &str) -> Result<usize, String> {
    let value: usize = s
        .parse()
        .map_err(|_| format!("`{s}` is not a non-negative integer"))?;
    if value > MAX_THREADS {
        return Err(format!(
            "must be at most {MAX_THREADS} (got {value}); pass 0 for automatic sizing"
        ));
    }
    Ok(value)
}
