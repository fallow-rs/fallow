//! Clap definition of the `fallow` command line.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::cli_agent::AgentCli;
use crate::cli_format::Format;
use crate::cli_hooks::HooksCli;
use crate::cli_impact::{ImpactCli, ImpactSortCli};
use crate::duplication::DuplicationMode;
use crate::health::SortBy;
use crate::runtime_support::{AnalysisKind, GroupBy};
#[path = "cli_args_min_occurrences.rs"]
mod min_occurrences;
use crate::{doctor, flags, mutation_cli, security, similar_code_cli, viz};
use fallow_engine::programmatic::decision_surface as audit_decision_surface;
use min_occurrences::{parse_min_occurrences, parse_min_tokens};

#[path = "cli_args_root.rs"]
mod root_args;
pub use root_args::{Cli, CodeConfigArg, TOP_LEVEL_AFTER_LONG_HELP};

#[path = "cli_args_overrides.rs"]
mod overrides;

#[path = "cli_args_analysis.rs"]
mod analysis;
pub use analysis::*;

#[path = "cli_args_metrics.rs"]
mod metrics;
pub use metrics::*;

fn parse_non_negative_usize(s: &str) -> Result<usize, String> {
    s.parse::<usize>()
        .map_err(|_| format!("`{s}` is not a non-negative integer"))
}

#[derive(Subcommand)]
pub enum Command {
    #[command(external_subcommand)]
    Extension(Vec<OsString>),
    #[command(flatten)]
    Connect(crate::ext_dispatch::ConnectCommand),

    /// Analyze a project for unused code and dependency hygiene.
    #[command(name = "dead-code")]
    Check(Box<CheckArgs>),

    /// Check import cycles, boundaries, and policy rules after editing.
    ///
    /// Run `fallow guard <files>` before editing to see which rules apply to
    /// those files.
    Architecture(Box<ArchitectureArgs>),

    /// Watch for file changes and re-run analysis.
    Watch {
        /// Do not clear the terminal between runs.
        #[arg(long)]
        no_clear: bool,
    },

    /// Diagnose project setup without running analysis or modifying files.
    ///
    /// Checks the project root, config resolution, workspace discovery,
    /// external plugins, and optional type-aware analysis. Performs local reads
    /// only, with no cache writes, telemetry, network requests, or third-party
    /// execution. Supports human and JSON output.
    #[command(override_help = doctor::HELP)]
    Doctor,

    /// Find semantically similar functions using a pinned local model (opt-in).
    ///
    /// Results are unverified candidates: the similarity score is not a
    /// probability, gate, vulnerability verdict, or refactor approval. Model
    /// setup is explicit, and project source stays local and offline during
    /// analysis.
    SimilarCode {
        #[command(subcommand)]
        subcommand: Option<similar_code_cli::SimilarCodeSubcommand>,
        /// Minimum cosine similarity score for a candidate pair.
        #[arg(long, value_name = "0..1", allow_negative_numbers = true)]
        threshold: Option<f64>,
        /// Minimum source lines per extracted function.
        #[arg(
            long,
            value_name = "N",
            allow_negative_numbers = true,
            value_parser = parse_non_negative_usize
        )]
        min_lines: Option<usize>,
        /// Maximum number of candidate pairs to display.
        #[arg(
            long,
            value_name = "N",
            allow_negative_numbers = true,
            value_parser = parse_non_negative_usize
        )]
        top: Option<usize>,
        /// Only report pairs involving these project-relative files (repeatable).
        #[arg(long, value_name = "PATH")]
        file: Vec<PathBuf>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Measure how well tests detect changes in your code (opt-in).
    ///
    /// Introduces small code changes (mutants) and runs your test suite against
    /// each one; a mutant that passes all tests survives. By default, scopes to
    /// changed code against the base ref like `fallow audit`. `--plan` and
    /// `inspect` run no tests. Fallow does not modify project files, and
    /// reports any paths that your tests modify.
    #[command(disable_help_subcommand = true)]
    Mutation {
        #[command(subcommand)]
        subcommand: Option<mutation_cli::MutationSubcommand>,
        #[command(flatten)]
        args: Box<mutation_cli::MutationArgs>,
    },

    /// Inspect a file or exported symbol with bundled evidence.
    Inspect(Box<InspectArgs>),

    /// Trace a symbol's call chain or the shortest import path between two
    /// modules (best-effort, syntactic).
    ///
    /// Walks callers (modules that import the symbol) and callees (imported
    /// symbols and local calls) through the module graph up to `--depth`.
    /// Because analysis is syntactic, both resolved and unresolved callees are
    /// reported. This command is separate from the ranked review brief and
    /// does not affect the focus map.
    ///
    /// `--path <FROM> <TO>` finds the shortest import chain from one module to
    /// another. Type-only hops are included, and an unreachable pair reports
    /// `reachable: false` instead of failing.
    #[command(subcommand_negates_reqs = true)]
    Trace(Box<TraceArgs>),

    /// Auto-fix safe findings: remove unused exports, dependencies, and enum
    /// members, and add duplicate-export rules to the config file.
    ///
    /// Outside a monorepo workspace, if no config file exists, Fallow creates
    /// `.fallowrc.json` using the same defaults as `fallow init` and adds the
    /// duplicate-export rules. Inside a monorepo workspace, Fallow stops and
    /// points to the workspace root. Pass `--no-create-config` to skip config
    /// creation (recommended for pre-commit hooks, CI bots, and `fallow watch`).
    ///
    /// Pass `--dry-run` to preview source and config edits without writing.
    Fix(Box<FixArgs>),

    /// Create a fallow config file, `AGENTS.md` guide, or Git pre-commit hook.
    ///
    /// Writes `.fallowrc.json` (or `.fallowrc.jsonc` for editor JSONC support;
    /// both extensions are auto-discovered). `--hooks` creates a Git pre-commit
    /// hook in `.git/hooks/` that runs fallow on changed files, equivalent to
    /// `fallow setup hooks install --target git`.
    Init(Box<InitArgs>),

    /// Show which architecture rules apply to files before editing them.
    Guard {
        /// File paths to check (root-relative or absolute; files do not need to exist yet).
        #[arg(required = true, num_args = 1..)]
        files: Vec<String>,
    },

    /// Find code duplication and clone groups across the project.
    Duplication(Box<DuplicationArgs>),

    /// Analyze cyclomatic and cognitive complexity, maintainability, hotspots,
    /// and coverage gaps.
    ///
    /// Shows all default sections (health score, complexity findings, file
    /// scores, hotspots, and refactoring targets) unless one or more section
    /// flags are passed.
    Health(Box<HealthArgs>),

    /// Detect feature flag usage patterns in the codebase (opt-in).
    ///
    /// Identifies environment variable flags (`process.env.FEATURE_*`), common
    /// SDK calls, and config object patterns. Reports flag locations,
    /// confidence, and dead-code cross-references.
    Flags(Box<FlagsArgs>),

    /// Explain a rule without running analysis.
    ///
    /// Print the rationale, an example, fix guidance and the documentation URL.
    /// Use a report code such as `unused-export` or `code-duplication`,
    /// or a SARIF ID such as `fallow/unused-export`.
    Explain {
        /// Report code or SARIF ID to explain.
        #[arg(required = true, num_args = 1.., value_name = "RULE")]
        rule: Vec<String>,
    },

    /// Audit changed files for dead code, complexity, duplication, and styling.
    ///
    /// Runs dead-code, complexity, duplication, and styling checks on changed
    /// files and returns a verdict (`pass`, `warn`, or `fail`).
    ///
    /// `fallow audit` gates CI by exiting with code 1 on a `fail` verdict.
    /// `--brief` runs the same analysis as a deterministic
    /// review brief and exits 0, unless a `--type-aware-require complete` gate
    /// fails. `--format` works with both modes. If
    /// `--changed-since` (or `--base`) is unset, the base ref is the git
    /// merge-base against the branch's upstream or remote default
    /// (`origin/HEAD`, `origin/main`, or `origin/master`), or
    /// `FALLOW_AUDIT_BASE` if set. By default, only findings introduced by the
    /// changeset affect the verdict; inherited findings are still shown and
    /// marked `introduced: false` in JSON output. The default gate also reports
    /// the dead-code findings that the change introduced outside the changed
    /// files, for example a dependency that lost its last import. Pass `--gate all` (or `audit.gate = "all"`) to gate on
    /// every finding in changed files without running a base snapshot.
    ///
    /// Global `--baseline` and `--save-baseline` are rejected on `audit`; use
    /// `--dead-code-baseline`, `--health-baseline`, and `--duplication-baseline`
    /// instead because each analysis uses its own baseline format.
    Audit(Box<AuditArgs>),

    /// Find local security candidates for verification (opt-in).
    ///
    /// By default, fallow reports `weak-crypto`, `insecure-randomness`,
    /// `postmessage-wildcard-origin`, and sinks whose arguments trace to an
    /// untrusted source. For `client-server-leak`, fallow requires a sensitive
    /// name such as `API_TOKEN`. Use `--only-rules client-server-leak` to see
    /// all matches for this rule. List codes or groups in
    /// `security.candidates` to report matches without source evidence.
    /// Enable `hardcoded-secret` and `secret-to-network` individually with
    /// `warn` or `error` in rules. An explicit `off` disables the rule.
    ///
    /// All findings are candidates to verify, not confirmed vulnerabilities.
    /// Security findings appear only under `fallow security`, never under bare
    /// `fallow` or `fallow audit`. Build-config and test files are excluded,
    /// and public prefixes such as `NEXT_PUBLIC_` and `VITE_` are ignored.
    /// Supports `--root`, `--format` (`human`, `json`, `sarif`, `codeclimate`,
    /// `github-annotations`, `github-summary`),
    /// `--changed-since`, `--file`, `--gate`, `--diff-file`, `--diff-stdin`,
    /// `--workspace`, `--changed-workspaces`, `--ci`, `--fail-on-findings`,
    /// `--no-findings-gate`, `--sarif-file`, `--summary`, `--explain`, and `--surface`.
    Security(Box<SecurityArgs>),

    /// Render a saved `--format json` results file in another output format
    /// without re-running analysis. Supports GitHub annotations and summary,
    /// CodeClimate, SARIF, Markdown, and GitHub or GitLab PR-comment and review
    /// formats.
    Report {
        /// Path to a JSON results file produced by `--format json`
        /// (`dead-code`, `architecture`, `duplication`, `health`, `audit`,
        /// `audit-brief`, `security`, `fix`, or bare combined mode).
        #[arg(long, value_name = "PATH")]
        from: PathBuf,
        /// Scope the saved report to a JSON array of root-relative file paths.
        /// Use with --format json. The gates still describe the original run.
        #[arg(long, value_name = "PATH", conflicts_with_all = ["mutation_report", "mutation_not_run"])]
        changed_files: Option<PathBuf>,
        /// Path to a saved `fallow mutation --format json` report (or
        /// failed-run JSON error output) to include in the rendered report.
        /// Supported by `pr-comment`, `review`, `github-summary`,
        /// `github-annotations`, `codeclimate`, and `sarif` formats. Paths in the
        /// report must be relative to the same `--root`.
        #[arg(long, value_name = "PATH")]
        mutation_report: Option<PathBuf>,
        /// Reason why mutation testing did not run in this job, shown in the
        /// rendered report. Supported by the same formats as
        /// `--mutation-report`.
        #[arg(long, value_name = "REASON", conflicts_with = "mutation_report")]
        mutation_not_run: Option<MutationNotRunArg>,
    },
    /// Dump fallow's capability manifest (commands, flags, rules, MCP
    /// tools, plugins, and environment variables) as JSON. Always outputs JSON
    /// regardless of `--format`.
    Schema(crate::schema::SchemaArgs),

    /// Upgrade a Fallow config or import a knip, jscpd, or stylelint config.
    #[command(args_conflicts_with_subcommands = true)]
    Migrate(Box<MigrateArgs>),

    #[command(flatten)]
    Runtime(crate::ext_dispatch::CoverageCommand),

    /// Generate an interactive HTML map of the codebase.
    Viz(Box<VizArgs>),

    /// Set up hooks, coding agents, CI templates and type-aware analysis.
    #[command(subcommand)]
    Setup(SetupCli),

    #[command(hide = true, subcommand)]
    Hooks(crate::cli_hooks::GateCli),

    /// Use `fallow config show` to print the configuration. Manage plugins, rule packs, baselines and caches.
    #[command(subcommand)]
    Config(ConfigCli),

    /// Inspect project files, workspaces, boundaries, suppressions and impact.
    #[command(subcommand)]
    Project(ProjectCli),
}

#[derive(Subcommand)]
pub enum ProjectCli {
    /// List discovered entry points, files, plugins,
    /// startup import weight, the tests that a diff affects, and gaps in
    /// workflow path filters.
    Info(Box<ListArgs>),

    /// List monorepo workspaces and discovery diagnostics.
    Workspaces { path: Option<PathBuf> },

    /// List architecture boundary zones and rules.
    Boundaries { path: Option<PathBuf> },

    /// List active `fallow-ignore` suppression markers (read-only).
    ///
    /// Lists every `fallow-ignore-next-line`, `fallow-ignore-file`, and
    /// `fallow-ignore-start`/`fallow-ignore-end` marker in analyzed files with
    /// line, kind, level, and reason, plus project totals and a stale
    /// cross-reference. `summary.stale` counts markers checked by the dead-code
    /// stale pass; marker kinds that pass skips (such as `code-duplication`,
    /// `complexity`, or dependency kinds, where `fallow duplication` checks
    /// `code-duplication`) and core kinds with unverified type-aware groups
    /// appear in `summary.stale_unchecked_kinds`. Exits 0 on normal inventory
    /// output; exits 2 on invalid input or when `--type-aware-require complete`
    /// fails. Supports `--root`, `--format` (`human` or `json`), `--workspace`,
    /// `--changed-workspaces`, `--changed-since`, `--type-aware`,
    /// `--no-type-aware`, `--type-aware-project`, `--type-aware-require`, and
    /// `--quiet`.
    Suppressions {
        /// Only list suppressions in the specified files (repeatable).
        #[arg(long, value_name = "PATH")]
        file: Vec<std::path::PathBuf>,
    },

    /// Show local fallow project impact: findings tracked, trend since the last run,
    /// and commits blocked then cleared by the pre-commit gate.
    ///
    /// Local-only and opt-in: enable per project with `fallow project impact enable`,
    /// or globally with `fallow project impact default on`. History is stored in your
    /// user config directory (never in the repository), disabled in CI, never
    /// uploaded, and never changes exit codes.
    Impact {
        #[command(subcommand)]
        subcommand: Option<ImpactCli>,
        /// Aggregate metrics across all tracked projects in your user config
        /// directory. Ignores `--root` and cannot be combined with a
        /// subcommand.
        #[arg(long)]
        all: bool,
        /// Sort order for `--all` rows (default: most recently recorded first).
        #[arg(long, value_enum, default_value_t = ImpactSortCli::Recent)]
        sort: ImpactSortCli,
        /// Maximum number of `--all` rows to print. Totals still include all
        /// tracked projects.
        #[arg(long)]
        limit: Option<usize>,
    },
}

#[derive(Subcommand)]
pub enum ConfigCli {
    /// Show the resolved config and which config file was loaded.
    ///
    /// Searches upward from the project root for `.fallowrc.json`,
    /// `.fallowrc.jsonc`, `fallow.toml`, or `.fallow.toml`, resolves `extends`,
    /// and prints the final config as JSON. Pass `--path` to print only the
    /// config file path (exits with code 3 if no config file exists). The
    /// default view always exits 0, printing effective defaults on zero-config
    /// projects.
    ///
    /// Within one directory, precedence is `.fallowrc.json`, then
    /// `.fallowrc.jsonc`, then `fallow.toml`, then `.fallow.toml`, walking up
    /// to the workspace root. Both `.fallowrc.json` and `.fallowrc.jsonc`
    /// accept comments and trailing commas. If two config files exist in the
    /// same directory, Fallow loads the higher-precedence file and warns on
    /// stderr about the ignored file.
    Show(ConfigArgs),

    /// Dry-run external plugins and report what each activates and seeds.
    Plugins,

    /// Manage declarative rule packs (policy-as-code).
    RulePack {
        #[command(subcommand)]
        subcommand: RulePackCli,
    },

    /// Maintain committed baseline files configured in the project.
    Baselines {
        #[command(subcommand)]
        subcommand: BaselinesCli,
    },

    /// Maintain reusable audit base-snapshot caches.
    Cache {
        #[command(subcommand)]
        subcommand: CacheCli,
    },
}

#[derive(Subcommand)]
pub enum SetupCli {
    /// Install or remove fallow-managed Git and coding-agent hooks.
    ///
    /// Use `fallow setup hooks install --target git` for a Git pre-commit hook, or
    /// `fallow setup hooks install --target agent` for a commit gate that blocks
    /// coding-agent `git commit` and `git push` commands until `fallow audit`
    /// passes.
    Hooks {
        #[command(subcommand)]
        subcommand: HooksCli,
    },

    /// Set up fallow for coding agents used in this project (`AGENTS.md`,
    /// skill, MCP server, and commit gate), or inspect and remove what is
    /// installed. `fallow init --agents` and
    /// `fallow setup hooks install --target agent` install individual pieces.
    Agent {
        #[command(subcommand)]
        subcommand: AgentCli,
    },

    /// Print or vendor CI integration templates.
    ///
    /// Run `fallow setup ci-template gitlab` to print the GitLab CI template, or
    /// `fallow setup ci-template gitlab --vendor` to write the template and helper
    /// scripts locally so pipelines do not download scripts at runtime.
    CiTemplate {
        #[command(subcommand)]
        subcommand: CiTemplateCli,
    },

    /// Manage optional TypeScript type-aware analysis.
    TypeAware {
        #[command(subcommand)]
        subcommand: TypeAwareCli,
    },

    /// Recommend a project-tailored config file (read-only).
    ///
    /// Inspects frameworks, workspace layout, and tooling, then outputs what
    /// Fallow detected, a proposed config file, and decisions grouped into
    /// `auto` (from detection), `default` (overridable defaults), and `taste`
    /// (choices left to the team). Supports `--root` and `--format`.
    Recommend,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct FixJournalArgs {
    /// Restore files from a pending fix journal left by an interrupted apply.
    #[arg(
        long,
        conflicts_with_all = ["discard_journal", "dry_run", "plan"]
    )]
    restore_journal: bool,

    /// Remove a pending fix journal without modifying workspace files.
    #[arg(
        long,
        conflicts_with_all = ["restore_journal", "dry_run", "plan"]
    )]
    discard_journal: bool,
}

impl FixJournalArgs {
    pub const fn action(&self) -> Option<crate::fix::JournalAction> {
        if self.restore_journal {
            Some(crate::fix::JournalAction::Restore)
        } else if self.discard_journal {
            Some(crate::fix::JournalAction::Discard)
        } else {
            None
        }
    }
}

#[derive(clap::Args)]
#[group(skip)]
pub struct FixArgs {
    /// Preview planned edits without modifying files.
    ///
    /// For a fix that adds a config rule, the preview shows a unified diff
    /// of the config file. In JSON output, the fix entry holds this diff in
    /// `proposed_diff`.
    #[arg(long)]
    pub dry_run: bool,

    /// Apply an approved JSON preview from --dry-run --format json.
    /// Use --plan - to read it from standard input. Repeat the scope and
    /// policy flags. A change to the plan stops all writes.
    #[arg(long, value_name = "FILE", conflicts_with = "dry_run")]
    pub plan: Option<PathBuf>,

    #[command(flatten)]
    pub journal: FixJournalArgs,

    /// Require an approved --plan, even at a terminal. The same rule applies to --force.
    #[arg(long, alias = "force")]
    pub yes: bool,

    /// Do not create a new config file if none exists. Recommended for
    /// pre-commit hooks, CI bots, and `fallow watch`. Source-file edits
    /// still apply.
    ///
    /// When no config file exists, fallow skips the duplicate-export config
    /// rules and gives a `skip_reason`. An existing config file still gets
    /// the rules.
    #[arg(long)]
    pub no_create_config: bool,

    /// Limit planned and applied fixes to this file or directory (default:
    /// whole project). Fallow still builds the full project graph and
    /// narrows only the reported findings and edits.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct InitArgs {
    /// Generate `fallow.toml` instead of JSONC.
    #[arg(long)]
    pub toml: bool,

    /// Create a starter `AGENTS.md` guide for coding agents.
    ///
    /// Fills in only the commands that fallow can read from the project,
    /// and leaves the other lines blank. Does not overwrite an existing
    /// `AGENTS.md`.
    #[arg(long, conflicts_with_all = ["toml", "hooks"])]
    pub agents: bool,

    /// Install a Git pre-commit hook in `.git/hooks/` that runs fallow on
    /// changed files. Alias for `fallow setup hooks install --target git`.
    #[arg(long)]
    pub hooks: bool,

    /// Record that this project intentionally stays without a config file,
    /// suppressing setup prompts. Writes no config file and is idempotent.
    #[arg(long, conflicts_with_all = ["toml", "agents", "hooks"])]
    pub decline: bool,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct MigrateArgs {
    #[command(subcommand)]
    pub upgrade: Option<crate::migrate::v4::Upgrade>,

    /// Generate `fallow.toml` instead of JSONC.
    #[arg(long, conflicts_with = "jsonc")]
    pub toml: bool,

    /// Write `.fallowrc.jsonc` instead of `.fallowrc.json`. Both contain
    /// the same JSONC with comments, while `.jsonc` helps editors enable
    /// comment highlighting. By default, Fallow mirrors the source
    /// extension (`knip.jsonc` writes `.fallowrc.jsonc`; `knip.json` writes
    /// `.fallowrc.json`).
    #[arg(long)]
    pub jsonc: bool,

    /// Preview the generated config file without writing it.
    #[arg(long)]
    pub dry_run: bool,

    /// Source config or saved baseline. Baseline conversion prints JSON to stdout.
    #[arg(long, value_name = "PATH")]
    pub from: Option<PathBuf>,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct VizArgs {
    /// Output file path (default: `fallow-viz.html` in the project root).
    #[arg(long = "out", value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Do not open the output file in a browser.
    #[arg(long)]
    pub no_open: bool,

    /// Visualization output format.
    #[arg(long = "viz-format", default_value = "html")]
    pub viz_format: viz::VizFormat,
}

#[derive(Subcommand)]
pub enum TraceCli {
    /// Resolve stack trace frames to project definitions. Source maps do not apply.
    Error {
        /// Read the stack trace from FILE relative to the project root, or from stdin with `-`.
        #[arg(value_name = "FILE")]
        trace_file: Option<String>,
    },
}

/// Baseline kind selected by `fallow config baselines prune --only-analyses`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, clap::ValueEnum)]
pub enum BaselineKindArg {
    /// Dead-code baseline (`baselines.deadCode`).
    DeadCode,
    /// Health baseline (`baselines.health`).
    Health,
    /// Duplication baseline (`baselines.duplication`).
    Duplication,
}

impl From<BaselineKindArg> for fallow_engine::baseline::BaselineKind {
    fn from(kind: BaselineKindArg) -> Self {
        match kind {
            BaselineKindArg::DeadCode => Self::DeadCode,
            BaselineKindArg::Health => Self::Health,
            BaselineKindArg::Duplication => Self::Duplication,
        }
    }
}

#[derive(clap::Subcommand)]
pub enum BaselinesCli {
    /// Remove baseline entries that match no current finding and tighten
    /// downgraded health severity buckets.
    ///
    /// Reads the files configured under `baselines.deadCode`,
    /// `baselines.health`, and `baselines.duplication`, runs a full-project analysis
    /// (respecting `--production` and the config file), removes entries that
    /// match no current finding, and tightens health severity slots down to the
    /// lower severities they cover. It also lowers saved complexity anchors.
    /// Use `--only-analyses` to select specific baseline
    /// kinds when other configured baselines use another mode. Never adds
    /// entries; use `fallow <command> --save-baseline` to record new findings.
    ///
    /// Exit codes: 0 if pruned or already clean, 1 with `--check` if stale or
    /// tightenable entries exist, and 2 if a file cannot be read or pruned.
    /// Files using an older key format or a different mode (`--production` or
    /// `--include-entry-exports`) are skipped with the command to re-run.
    Prune {
        /// Report entries that would be removed or tightened without modifying any baseline file.
        #[arg(long, help_heading = "Gates")]
        check: bool,

        /// Prune only these baseline kinds (`dead-code`, `health`, `duplication`).
        /// Repeatable or comma-separated.
        #[arg(
            long = "only-analyses",
            value_enum,
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        only: Vec<BaselineKindArg>,

        /// Dead-code baseline file to prune. Overrides `baselines.deadCode`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        dead_code_baseline: Option<PathBuf>,

        /// Health baseline file to prune. Overrides `baselines.health`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        health_baseline: Option<PathBuf>,

        /// Duplication baseline file to prune. Overrides `baselines.duplication`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        duplication_baseline: Option<PathBuf>,

        /// Coverage input for CRAP scores, matching `fallow health --coverage`.
        /// Pass the same input used when saving the health baseline.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage: Option<PathBuf>,

        /// Absolute path prefix to strip from coverage file paths before
        /// joining with the project root.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage_root: Option<PathBuf>,
    },
}

#[derive(clap::Subcommand)]
pub enum CiTemplateCli {
    /// Print or vendor the GitLab CI template and MR integration helpers.
    Gitlab {
        /// Write the template and helper scripts under `DIR/ci/` instead of
        /// printing to stdout. Omit `DIR` to write into the current directory.
        #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = ".")]
        vendor: Option<PathBuf>,

        /// Overwrite existing files that differ from the bundled template.
        #[arg(long)]
        force: bool,
    },
}

#[path = "cli_args_conversions.rs"]
mod conversions;
#[path = "cli_args_health.rs"]
mod health_args;
pub use health_args::*;
#[path = "cli_args_rule_pack.rs"]
mod rule_pack_args;

pub use rule_pack_args::RulePackCli;

#[path = "cli_args_audit.rs"]
mod audit_args;
pub use audit_args::*;
#[path = "cli_args_report.rs"]
mod report_args;
pub use report_args::*;

#[path = "cli_args_security.rs"]
mod cli_args_security;
pub use cli_args_security::SecuritySubcommand;
#[path = "config_args.rs"]
mod config_args;
pub use config_args::{ConfigArgs, ForCommand};
#[path = "cli_args_type_aware.rs"]
mod type_aware_args;
pub use type_aware_args::{TypeAwareCli, TypeAwareRequireArg};

#[cfg(test)]
#[path = "cli_args_report_tests.rs"]
mod report_flag_tests;
