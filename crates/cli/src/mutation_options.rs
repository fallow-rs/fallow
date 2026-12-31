//! The command syntax and validation shared by both mutation hosts.

use super::MutationRunOptions;
#[cfg(feature = "mutation")]
use super::{authored_mutants, parse_operators};
use crate::json_style::JsonStyle;
use clap::{Args, Subcommand};
use fallow_config::{MutationConfig, OutputFormat};
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::mutation::{DryRunScope, MutationRunScope, TypecheckMode};
use fallow_output::ProgrammaticError;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The exit code of a run that misses a score or coverage minimum.
pub const MIN_SCORE_EXIT_CODE: u8 = 1;
/// The exit code of invalid input and execution errors.
pub const INPUT_EXIT_CODE: u8 = 2;

/// The command that runs the project with a mutation plan.
pub const TEST_RUN_COMMAND: &str = "test-run";

/// The values of `--record-args`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RecordArgsFlag {
    /// Keep the types of the arguments only.
    Shapes,
    /// Keep the argument values, after the redaction of secrets.
    Values,
}

/// The values of `--reach-selection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ReachSelectionFlag {
    /// No reach record and no selection.
    Off,
    /// Record the reach, and leave out the test files that the record drops.
    On,
    /// Record the reach, dry-run each test file, and report each dropped
    /// test file that covers a mutant.
    Check,
}

/// The values of `--retry-scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RetryScopeFlag {
    /// Each test of the test files of the covering tests.
    File,
    /// Only the tests of the first run.
    Covering,
}

/// The values of `--typecheck`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TypecheckFlag {
    /// Check the survivors after their tests.
    Survivors,
    /// Check each covered mutant before its tests.
    All,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct InspectArgs {
    /// The `mutant_id` from the report.
    #[arg(value_name = "MUTANT_ID")]
    pub mutant_id: String,
    /// A saved `fallow mutation --format json` report or `--plan` document
    /// (default: the report of the last run).
    #[arg(long, value_name = "PATH")]
    pub report: Option<PathBuf>,
    /// Call the export of the mutated function with `--args` on the
    /// original and on the mutant, three times each, and compare the
    /// results. Runs project code. A difference that each call repeats is
    /// a witness. Equal results are "no witness found", never
    /// "equivalent".
    #[arg(long)]
    pub replay: bool,
    /// The arguments of the replay call as a JSON array, for example
    /// `[2, 3]`. Objects with a `$replay` tag give `undefined`, special
    /// numbers, bigints, dates, regular expressions, maps, sets and
    /// typed arrays (default: up to 3 inputs that a `fallow mutation
    /// --record-args values` run recorded for the export).
    #[arg(long = "args", value_name = "JSON", requires = "replay")]
    pub replay_args: Option<String>,
    /// The export to call (default: the export that holds the mutated
    /// function).
    #[arg(long = "export", value_name = "NAME", requires = "replay")]
    pub replay_export: Option<String>,
    /// The time limit of one replay call, for example `30s` (default:
    /// 5s, at most 10m). A call past it is `timed_out`.
    #[arg(long = "call-timeout", value_name = "DURATION", requires = "replay")]
    pub call_timeout: Option<String>,
    /// The authored mutants document of the run. The report holds no
    /// text of an authored edit, so the code of an authored mutant needs
    /// its entry.
    #[arg(long = "mutants", value_name = "PATH", conflicts_with = "replay")]
    pub authored_mutants: Option<PathBuf>,
}

/// The document that `fallow mutation export` writes (`--export-format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum MutationExportFormat {
    /// `mutation-testing-report-schema` version 2 (default)
    Json,
    /// One HTML page with no script and no network request
    Html,
}

#[derive(Subcommand)]
pub enum MutationSubcommand {
    /// Show one mutant of a saved report against the current file. Runs no code.
    ///
    /// Prints the original and the mutated code, the covering tests and the
    /// killing test. When the file changed after the report, the status is
    /// `stale` and no code is shown. Without `--report`, it reads the report
    /// that the last run saved in the Fallow cache.
    Inspect(Box<InspectArgs>),
    /// List the open tasks of a saved report as one batch. Runs no code.
    ///
    /// A task is a `survived` or `no_coverage` mutant with the source lines
    /// before and after the change. The human and markdown output is a list
    /// that an agent or a person can use to write the missing tests. Without
    /// `--report`, it reads the report that the last run saved in the Fallow
    /// cache.
    Tasks {
        /// A saved `fallow mutation --format json` report (default: the report
        /// of the last run).
        #[arg(long, value_name = "PATH")]
        report: Option<PathBuf>,
        /// The authored mutants document of the run. The report holds no
        /// text of an authored edit, so the code of an authored task needs
        /// its entry.
        #[arg(long = "mutants", value_name = "PATH")]
        authored_mutants: Option<PathBuf>,
    },
    /// Check each defect claim of a claim document against its control.
    /// Runs project code.
    ///
    /// Runs the test of each claim three times on the current code, on the
    /// control (a git ref or a patch) and on a separate checkout of the
    /// current code, and checks the quoted authority. A claim is
    /// `confirmed` only when the test fails with an assertion on the
    /// current code, passes on the control, also fails with an assertion on
    /// the separate checkout, and the quoted text is on the cited line.
    Claims {
        /// The claim document (JSON, `schema_version` "1").
        #[arg(long, value_name = "PATH")]
        claims: PathBuf,
    },
    /// Check each law of a law document that the project adopts. Runs
    /// project code.
    ///
    /// Calls the exported function of each law with the arguments of each
    /// case, in fresh workers with a fixed clock and seed. A calibration runs
    /// first: the law must hold on its calibration case and reject a fixed
    /// wrong value. Only then does each case get the verdict `holds`,
    /// `violated`, `error` or `unstable`, and each authored mutant of the law
    /// the result `caught`, `missed` or `error-not-predicate`.
    Laws {
        /// The law document (JSON, `schema_version` "1").
        #[arg(long, value_name = "PATH")]
        laws: PathBuf,
    },
    /// Check that the changed test files detect the production change
    /// against a base ref. Runs project code.
    ///
    /// Selects the runner test files that changed against the merge base of
    /// `--base` and `HEAD`, with the changes of the worktree. Runs each file
    /// three times on the head code, then three times on the base code with
    /// the head version of the test file. A test is `fail-to-pass` only when
    /// each head run passes and each base run fails with an assertion. Exits
    /// with code 1 when a test fails on the head code, or when no test is
    /// `fail-to-pass` while production files changed. Pass the base ref with
    /// `--base` (default: the base ref that `fallow mutation` detects).
    VerifyTests,
    /// Write a saved report in the open `mutation-testing-report-schema`
    /// format, or as one HTML page. Runs no code.
    ///
    /// Mutation dashboards and HTML report viewers read the JSON format. The
    /// document holds the source of each mutated file, so each file must be
    /// as the run saw it. `--export-format html` writes the results as one
    /// page that needs no network and no script. Without `--report`, it reads
    /// the report that the last run saved in the Fallow cache.
    Export {
        /// A saved `fallow mutation --format json` report (default: the report
        /// of the last run).
        #[arg(long, value_name = "PATH")]
        report: Option<PathBuf>,
        /// The format of the export. Use `-o <path>` to write it to a file.
        #[arg(long, default_value = "json")]
        export_format: MutationExportFormat,
    },
    /// Run the test command so that it records the dry-run facts of this
    /// scope (Vitest only).
    ///
    /// Plans as `fallow mutation` with the same flags, and runs the command
    /// after `--` with the plan in `FALLOW_MUTATION_TEST_RUN`. The Vitest
    /// config must hold `plugins: [fallowMutation()]` from `fallow/vitest`.
    /// Give the same scope flags as the later `fallow mutation` run (for
    /// example `--base`, paths, `--all`, `--root`, `--max-mutants`); flags
    /// that only change the run (`--format`, `--time-budget`, `--min-score`,
    /// `-o`) have no effect here. The next `fallow mutation` run with the same
    /// scope uses the facts in place of its dry run. The exit code is the exit
    /// code of the command, or 2 when the command does not start. When fallow
    /// cannot plan, it prints one line and runs the command without the plan.
    #[command(name = TEST_RUN_COMMAND)]
    TestRun {
        #[command(flatten)]
        args: Box<MutationArgs>,
        /// The test command and its arguments, for example `-- npx vitest
        /// run`.
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
}

/// The flags of `fallow mutation`.
#[derive(Args, Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct MutationArgs {
    /// Mutate every source file instead of the changed code, filtered by
    /// `mutation.include` and `mutation.ignore` when configured.
    #[arg(long, conflicts_with = "paths", help_heading = "Scope")]
    pub all: bool,
    /// Build the plan only: select, map and rank mutants. Runs no code.
    #[arg(long, help_heading = "Run")]
    pub plan: bool,
    /// With `--plan`: also list the mutants that Fallow leaves out because a
    /// syntactic rule proves them equivalent, and count them by reason.
    #[arg(long, requires = "plan", help_heading = "Run")]
    pub skipped: bool,
    /// Run at most N covered mutants, in rank order. Uncovered mutants do not
    /// count. The others are `pending`.
    #[arg(long, value_name = "N", help_heading = "Scope")]
    pub max_mutants: Option<usize>,
    /// Keep at most N mutants on each source line. The plan keeps the most
    /// productive mutants of the line (relational, condition, arithmetic and
    /// logical operators first). The others are `pending` with the reason
    /// `sampled-out` and do not run (default: the `mutation.mutantsPerLine`
    /// key, else each mutant).
    #[arg(long, value_name = "N", help_heading = "Scope")]
    pub mutants_per_line: Option<usize>,
    /// Widen each changed line to the whole function that holds it, so that a
    /// changed parameter or signature selects the mutants of the function.
    /// Only the changed-code scope uses it (default: the
    /// `mutation.functionScope` key, else the changed lines only).
    #[arg(long, conflicts_with_all = ["all", "paths"], help_heading = "Scope")]
    pub function_scope: bool,
    /// Stop starting mutants after this time, for example `90s`, `10m` or `1h`.
    /// The others are `pending`.
    #[arg(long, value_name = "DURATION", help_heading = "Run")]
    pub time_budget: Option<String>,
    /// The cap of the measured test time of one mutant, for example `90s`
    /// or `10m`, or `off` (default: `3m`, and `off` with `--kill-matrix`).
    /// A mutant whose estimate from the dry run is over the cap runs its
    /// covering tests in stages. When the measured time of the stages
    /// reaches the cap before each covering test ran and no test killed the
    /// mutant, it is `pending` with the reason `mutant-time-cap`. Overrides
    /// `mutation.mutantTimeCap`.
    #[arg(long, value_name = "DURATION", help_heading = "Run")]
    pub mutant_time_cap: Option<String>,
    /// The number of mutation runner processes (default: one for each core up to 4, then half the
    /// cores and at least 4, and fewer when memory is low).
    #[arg(long, value_name = "N", help_heading = "Run")]
    pub concurrency: Option<usize>,
    /// The JavaScript runtime: a name on PATH such as `node`, or a file path
    /// (default from PATH: `node` for node:test, `bun` for bun test, and
    /// `node`, then `bun`, for Vitest).
    #[arg(long, value_name = "PATH", help_heading = "Run")]
    pub runtime: Option<PathBuf>,
    /// Run in a dirty git worktree. The run still reports the paths that it
    /// changed.
    #[arg(long, help_heading = "Run")]
    pub allow_dirty: bool,
    /// Keep mutants in functions that reach a file system, process, network
    /// or database sink. A mutant can then remove a guard of a real side
    /// effect. This is a flag only, never a config key.
    #[arg(long, help_heading = "Scope")]
    pub allow_side_effects: bool,
    /// Skip static mutants (module-level code that executes during module
    /// load) without running tests and exclude them from the mutation score.
    /// Overrides `mutation.ignoreStatic`.
    #[arg(long, help_heading = "Scope")]
    pub ignore_static: bool,
    /// Run static mutants, overriding `mutation.ignoreStatic: true` in the
    /// config file.
    #[arg(long, conflicts_with = "ignore_static", help_heading = "Scope")]
    pub no_ignore_static: bool,
    /// Record the arguments of the changed exported functions in a record pass
    /// (off by default). `shapes` keeps their types, `values` keeps the
    /// values for `fallow mutation inspect --replay`. The values stay in the
    /// gitignored cache directory for 7 days, and an input with a secret
    /// (by key name or by entropy) is not kept.
    #[arg(long, value_name = "MODE", value_enum, help_heading = "Detection")]
    pub record_args: Option<RecordArgsFlag>,
    /// Replay each recorded input of each changed function on its base body
    /// and on its head body, and list each input with another result in
    /// `reverted_changes.changes[].divergences`. Needs a changed scope,
    /// `--operators reverted-change` and `--record-args values`. A divergence
    /// is a behavior change, not a defect.
    #[arg(long, help_heading = "Detection")]
    pub divergences: bool,
    /// Run the tests once more after the mutant runs, and give each survived
    /// mutant of a pure expression an advisory `cause`: no test took the
    /// other branch, the change never changed the value, or no assertion saw
    /// the changed value. The cause never changes the status or the score.
    #[arg(long, help_heading = "Detection")]
    pub survivor_causes: bool,
    /// Run each test file that the runner lists without the dry-run cache.
    /// Report which tests reach mutants outside the static import map.
    /// This overrides reach selection and can run more tests.
    #[arg(long, conflicts_with = "plan", help_heading = "Run")]
    pub reach_audit: bool,
    /// Select the dry-run test files by recorded function reach (default:
    /// `on` for Vitest, `off` for other runners). `on` records in the cache
    /// which functions each test file enters, and leaves a test file out of a
    /// later dry run when its record proves that it cannot run a mutant.
    /// `check` records, dry-runs each file, and reports each dropped file
    /// that covers a mutant. Needs the cache. Overrides
    /// `mutation.reachSelection`.
    #[arg(long, value_name = "MODE", value_enum, help_heading = "Run")]
    pub reach_selection: Option<ReachSelectionFlag>,
    /// The tests of the retry that confirms a survivor (default: `file`).
    /// `file` runs each test of the test files of the covering tests, so it
    /// also finds a test that reads a value that an earlier test of its file
    /// cached. `covering` runs only the tests of the first run again: faster,
    /// but a survivor is weaker evidence. Overrides `mutation.retryScope`.
    #[arg(long, value_name = "SCOPE", value_enum, help_heading = "Run")]
    pub retry_scope: Option<RetryScopeFlag>,
    /// Dry-run the test files a second time before the mutant runs (off by
    /// default). A test that gives another result or reaches other mutants in
    /// the second dry run becomes a baseline failure with a
    /// `nondeterministic:` message, so it decides no mutant status. Costs one
    /// more dry run.
    #[arg(long, help_heading = "Run")]
    pub repeat_dry_run: bool,
    /// Exit with code 1 when the mutation score is below this percentage.
    #[arg(long, value_name = "0-100", help_heading = "Gates")]
    pub min_score: Option<f64>,
    /// Exit with code 1 when mutant coverage (`summary.coverage * 100`) is
    /// below this percentage. Applies to both capped (`--max-mutants`) and
    /// uncapped runs. Overrides `mutation.minCoverage`.
    #[arg(
        long,
        value_name = "0-100",
        allow_negative_numbers = true,
        help_heading = "Gates"
    )]
    pub min_coverage: Option<f64>,
    /// The operators to use, comma-separated. Default: the default set. The
    /// opt-in operators (block-statement, array-literal, object-literal,
    /// method-expression, switch-case, call-expression, throw-statement,
    /// regex-constructor, regex-assertion, nullish-fallback, reverted-change)
    /// run only when named here. reverted-change needs a changed scope with a
    /// git base and stays outside the score.
    #[arg(
        long,
        value_name = "NAMES",
        value_delimiter = ',',
        help_heading = "Scope"
    )]
    pub operators: Vec<String>,
    /// A verdict document that marks mutants as equivalent. Equivalent
    /// mutants leave the score.
    #[arg(long, value_name = "PATH", help_heading = "Detection")]
    pub verdicts: Option<PathBuf>,
    /// A JSON array of authored mutants: entries with `id`, `source`,
    /// `find`, `replace`, `intent` and `author`. Each edit runs in memory
    /// as a mutant with the operator `authored`. The report lists them in
    /// `authored`, outside the score.
    #[arg(
        long = "mutants",
        value_name = "PATH",
        conflicts_with = "plan",
        help_heading = "Detection"
    )]
    pub authored_mutants: Option<PathBuf>,
    /// Wait this long for each runner process to start, finish each dry-run
    /// test file, or reload, for example `5m` on a slow or busy host (default:
    /// `2m`). Overrides `mutation.setupTimeout`.
    #[arg(long, value_name = "DURATION", help_heading = "Run")]
    pub setup_timeout: Option<String>,
    /// The config file of the test runner, for example
    /// `vitest.integration.config.mjs` (default: the
    /// `mutation.runnerConfig` key, else the runner's own discovery). The file
    /// must be inside the project root. Only Vitest reads it. This is not
    /// `--config`, which selects the Fallow config.
    #[arg(long, value_name = "PATH", help_heading = "Run")]
    pub runner_config: Option<PathBuf>,
    /// Use only this Vitest project, as the Vitest `--project` flag does.
    /// Repeat the flag for more projects. A name can hold a `*` wildcard.
    /// Each other project of the config stays out of the run, also a
    /// project from a separate config file (default: the
    /// `mutation.runnerProjects` key, else each project). Only Vitest reads
    /// it.
    #[arg(long = "runner-project", value_name = "NAME", help_heading = "Run")]
    pub runner_projects: Vec<String>,
    /// Type-check each survived mutant through the type-aware
    /// companion. A survivor that does not type-check becomes
    /// `compile_error` and leaves the score. `--typecheck=all` checks each
    /// covered mutant before its tests, so a mutant that does not type-check
    /// runs no test. Write the value with `=`. An optional-chaining or
    /// nullish-fallback survivor on a receiver whose type excludes `null` and
    /// `undefined` gets an advisory `equivalence_hint`. Its status and the
    /// score do not change (default: the `mutation.typecheck` key, else no
    /// check).
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "survivors",
        help_heading = "Detection"
    )]
    pub typecheck: Option<TypecheckFlag>,
    /// Continue an interrupted or partial run: reuse the killed and confirmed
    /// survived mutants in its journal and run only the others. A journal of
    /// other inputs exits 2.
    #[arg(long, help_heading = "Reruns")]
    pub resume: bool,
    /// Collect all killing tests and report redundant-test candidates for
    /// individual review. Run every covering test without stopping at a failure.
    #[arg(long, help_heading = "Detection")]
    pub kill_matrix: bool,
    /// Check whether this test is redundant: a test file (each test in it) or
    /// a test id (`file::name`). Repeat the flag for more targets. Only the
    /// mutants that a target covers run. The target tests run first. A
    /// mutant that no target kills is `not_killed_by_target` and runs no
    /// other test. After a target kill, the other covering tests run up to
    /// the first failure.
    #[arg(
        long,
        value_name = "TARGET",
        conflicts_with = "kill_matrix",
        help_heading = "Detection"
    )]
    pub kill_matrix_for: Vec<String>,
    /// With `--kill-matrix-for`: also run the other covering tests of a
    /// mutant that no target kills, and retry the survivors as in normal
    /// mode. Each mutant then gets a normal status, and the run has a
    /// score. Without this flag, the run has no score and `--min-score` is
    /// an error. Slower.
    #[arg(long, requires = "kill_matrix_for", help_heading = "Detection")]
    pub kill_matrix_full: bool,
    /// Rerun the open tasks of a saved report (its `survived` and
    /// `no_coverage` mutants) against the current tests. The worktree may
    /// change test files only. The report keeps the earlier result of each
    /// other mutant, so its summary counts the full set. The recheck does not
    /// run those mutants again: after you remove or change a test that killed
    /// them, run `fallow mutation` without `--recheck`. The run replaces the
    /// saved report, so `fallow mutation tasks` then lists the mutants that
    /// are still open.
    #[arg(
        long,
        conflicts_with_all = ["all", "paths", "plan", "resume", "allow_dirty", "max_mutants", "mutants_per_line", "function_scope", "min_score", "min_coverage", "ignore_static", "no_ignore_static"],
        help_heading = "Reruns",
    )]
    pub recheck: bool,
    /// The saved report of `--recheck` (default: the report of the last run).
    /// A recheck without `--mutant` replaces this file and the report of the
    /// last run.
    #[arg(
        long,
        value_name = "PATH",
        requires = "recheck",
        help_heading = "Reruns"
    )]
    pub report: Option<PathBuf>,
    /// Recheck only these mutant ids of the report, comma-separated or
    /// repeated (default: each open task). The saved report then stays as it
    /// is, so `fallow mutation tasks` keeps the other open tasks.
    #[arg(
        long = "mutant",
        value_name = "ID",
        value_delimiter = ',',
        requires = "recheck",
        help_heading = "Reruns"
    )]
    pub mutants: Vec<String>,
    /// Compare this run with a saved complete report: list each mutant that
    /// the report detects (`killed` or `timeout`) and this run does not
    /// (`survived` or `no_coverage`), with its earlier killing tests. A
    /// report or a run that is not complete exits 2. Add
    /// `--fail-on-regression` to exit 1 when the list has such a mutant.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["plan", "recheck"], help_heading = "Reruns")]
    pub compare: Option<PathBuf>,
    /// Mutate only these files or directories instead of the changed code.
    /// Overrides `mutation.include`; `mutation.ignore` and `ignorePatterns`
    /// still exclude matching files.
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,
}

/// What `--compare` does with a lost mutant.
#[cfg(feature = "mutation")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    /// The compare lists the mutant.
    List,
    /// `--fail-on-regression`: the compare is a gate.
    Gate,
}

pub struct MutationCliInput<'a> {
    pub(crate) root: &'a Path,
    pub(crate) config_path: Option<&'a Path>,
    /// The `--root` flag as typed, for the suggested inspect command.
    #[cfg(feature = "mutation")]
    pub(crate) root_flag: Option<&'a Path>,
    /// The `--output-file` path. The run writes it after the run, and the
    /// worktree check leaves it out.
    pub(crate) output_file: Option<&'a Path>,
    pub(crate) allow_remote_extends: bool,
    pub(crate) no_cache: bool,
    #[cfg(feature = "mutation")]
    pub(crate) compare_mode: CompareMode,
    pub(crate) production: Option<bool>,
    pub(crate) threads: usize,
    pub(crate) changed_since: Option<&'a str>,
    pub(crate) diff_file: Option<&'a Path>,
    pub(crate) quiet: bool,
    pub(crate) output: OutputFormat,
    pub(crate) json_style: JsonStyle,
    pub(crate) config: MutationConfig,
    pub(crate) args: MutationArgs,
    pub(crate) subcommand: Option<MutationSubcommand>,
    /// The host of the run. `Some` makes the run resolve as the CLI.
    pub(crate) host: Option<fallow_config::HostInputs>,
}

pub(super) fn input_error(message: impl Into<String>, context: &str) -> ProgrammaticError {
    ProgrammaticError::new(message, INPUT_EXIT_CODE)
        .with_code("FALLOW_INVALID_MUTATION_OPTIONS")
        .with_context(context)
}

/// Parses a duration: a number with the unit `ms`, `s`, `m` or `h`. A bare
/// number is seconds. Rejects zero and values that overflow the monotonic clock.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    let split = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let value: u64 = number.parse().ok()?;
    let duration = match unit {
        "ms" => Duration::from_millis(value),
        "" | "s" => Duration::from_secs(value),
        "m" => Duration::from_secs(value.checked_mul(60)?),
        "h" => Duration::from_secs(value.checked_mul(3600)?),
        _ => return None,
    };
    (!duration.is_zero() && std::time::Instant::now().checked_add(duration).is_some())
        .then_some(duration)
}

pub(super) fn scope(input: &MutationCliInput<'_>) -> Result<MutationRunScope, ProgrammaticError> {
    let args = &input.args;
    if args.all && input.changed_since.is_some() {
        return Err(input_error(
            "--all mutates every file; it cannot be combined with --changed-since",
            "mutation.scope",
        ));
    }
    if !args.paths.is_empty() && input.changed_since.is_some() {
        return Err(input_error(
            "paths select files to mutate; they cannot be combined with --changed-since",
            "mutation.scope",
        ));
    }
    if args.all {
        return Ok(MutationRunScope::All);
    }
    if args.paths.is_empty() {
        return Ok(MutationRunScope::Changed {
            base: input.changed_since.map(str::to_owned),
        });
    }
    let mut paths = Vec::with_capacity(args.paths.len());
    for raw in &args.paths {
        let resolved = crate::scope_path::resolve_scope_path(input.root, raw)
            .map_err(|message| input_error(message, "mutation.paths"))?;
        paths.push(resolved.absolute);
    }
    Ok(MutationRunScope::Paths(paths))
}

/// Configured score and coverage minimums in percent for one run.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
#[cfg(feature = "mutation")]
pub(super) struct MutationThresholds {
    pub(super) min_score: Option<f64>,
    pub(super) min_coverage: Option<f64>,
}

/// Validates a percentage threshold in 0..=100.
fn validate_percent_flag(
    value: Option<f64>,
    flag: &str,
    context: &str,
) -> Result<Option<f64>, ProgrammaticError> {
    if let Some(percent) = value
        && (!percent.is_finite() || !(0.0..=100.0).contains(&percent))
    {
        return Err(input_error(
            format!("{flag} must be between 0 and 100 (got {percent})"),
            context,
        ));
    }
    Ok(value.map(|percent| if percent == 0.0 { 0.0 } else { percent }))
}

/// The minimum score in percent: the flag, else the config.
pub(super) fn min_score(input: &MutationCliInput<'_>) -> Result<Option<f64>, ProgrammaticError> {
    let value = validate_percent_flag(
        input.args.min_score.or(input.config.min_score),
        "--min-score",
        "mutation.minScore",
    )?;
    if input.args.min_score.is_some()
        && !input.args.kill_matrix_for.is_empty()
        && !input.args.kill_matrix_full
    {
        return Err(input_error(
            "--min-score needs a score, and the target-first mode of --kill-matrix-for has none; pass --kill-matrix-full to score each mutant",
            "mutation.minScore",
        ));
    }
    Ok(value)
}

/// The minimum mutant coverage in percent: the flag, else the config.
pub(super) fn min_coverage(input: &MutationCliInput<'_>) -> Result<Option<f64>, ProgrammaticError> {
    validate_percent_flag(
        input.args.min_coverage.or(input.config.min_coverage),
        "--min-coverage",
        "mutation.minCoverage",
    )
}

/// Builds the run options from the flags and the `mutation` config section.
/// A flag wins over its config key.
///
/// # Errors
///
/// Returns an exit-2 error for an invalid flag value or a scope conflict.
/// The duration of a flag such as `--time-budget`, or `None` without it.
fn duration_flag(
    text: Option<&str>,
    flag: &str,
    context: &str,
) -> Result<Option<Duration>, ProgrammaticError> {
    text.map(|text| {
        parse_duration(text).ok_or_else(|| {
            input_error(
                format!("{flag} `{text}` is not a duration such as 90s, 10m or 1h"),
                context,
            )
        })
    })
    .transpose()
}

fn validate_limits(args: &MutationArgs) -> Result<(), ProgrammaticError> {
    if args.concurrency == Some(0) {
        return Err(input_error(
            "--concurrency must be at least 1",
            "mutation.concurrency",
        ));
    }
    if args.max_mutants == Some(0) {
        return Err(input_error(
            "--max-mutants must be at least 1",
            "mutation.maxMutants",
        ));
    }
    if args.mutants_per_line == Some(0) {
        return Err(input_error(
            "--mutants-per-line must be at least 1",
            "mutation.mutantsPerLine",
        ));
    }
    Ok(())
}

pub fn run_options(input: &MutationCliInput<'_>) -> Result<MutationRunOptions, ProgrammaticError> {
    let time_budget = duration_flag(
        input.args.time_budget.as_deref(),
        "--time-budget",
        "mutation.timeBudget",
    )?;
    let mutant_time_cap = mutant_time_cap(input)?;
    let (reach_selection, reach_selection_source) = reach_selection(input)?;
    let runner_timeout = setup_timeout(input)?;
    let runner_config = match input.args.runner_config.as_deref() {
        Some(raw) => Some(
            crate::scope_path::resolve_scope_path(input.root, raw)
                .map_err(|message| {
                    input_error(
                        format!("--runner-config: {message}"),
                        "mutation.runnerConfig",
                    )
                })?
                .absolute,
        ),
        None => None,
    };
    validate_limits(&input.args)?;
    Ok(MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(input.root.to_path_buf()),
            config_path: input.config_path.map(Path::to_path_buf),
            allow_remote_extends: input.allow_remote_extends,
            no_cache: input.no_cache,
            production_override: input.production,
            threads: Some(input.threads),
            diff_file: input.diff_file.map(Path::to_path_buf),
            host: input.host.clone(),
            ..AnalysisOptions::default()
        },
        scope: scope(input)?,
        #[cfg(not(feature = "mutation"))]
        operators: (!input.args.operators.is_empty()).then(|| {
            input
                .args
                .operators
                .iter()
                .map(|name| name.trim().to_owned())
                .collect()
        }),
        #[cfg(feature = "mutation")]
        operators: parse_operators(&input.args.operators)?,
        allow_side_effects: input.args.allow_side_effects,
        max_mutants: input.args.max_mutants,
        mutants_per_line: input.args.mutants_per_line,
        function_scope: input.args.function_scope,
        allow_dirty: input.args.allow_dirty,
        runtime: input.args.runtime.clone(),
        concurrency: input.args.concurrency.or(input.config.concurrency),
        time_budget,
        runner_timeout,
        runner_config,
        runner_projects: input.args.runner_projects.clone(),
        output_paths: input
            .output_file
            .into_iter()
            .chain(recheck_report_file(input))
            .map(absolute_output_path)
            .collect(),
        typecheck: typecheck_mode(input),
        resume: input.args.resume,
        kill_matrix: input.args.kill_matrix,
        kill_matrix_targets: input.args.kill_matrix_for.clone(),
        kill_matrix_full: input.args.kill_matrix_full,
        mutant_ids: Vec::new(),
        test_changes_only: false,
        record_args: match input.args.record_args {
            None => fallow_engine::programmatic::mutation::RecordArgsMode::Off,
            Some(RecordArgsFlag::Shapes) => {
                fallow_engine::programmatic::mutation::RecordArgsMode::Shapes
            }
            Some(RecordArgsFlag::Values) => {
                fallow_engine::programmatic::mutation::RecordArgsMode::Values
            }
        },
        divergences: input.args.divergences,
        survivor_causes: input.args.survivor_causes,
        reach_selection,
        reach_selection_source,
        retry_scope: retry_scope(input),
        mutant_time_cap,
        dry_run_scope: dry_run_scope(&input.args),
        repeat_dry_run: input.args.repeat_dry_run,
        #[cfg(not(feature = "mutation"))]
        authored: Vec::new(),
        #[cfg(feature = "mutation")]
        authored: authored_mutants(input)?,
        ignore_static: crate::dispatch::resolve_negatable_flag(
            input.args.ignore_static,
            input.args.no_ignore_static,
        ),
        skipped: input.args.skipped,
    })
}

/// `--reach-audit` runs each listed test file in the dry run.
const fn dry_run_scope(args: &MutationArgs) -> DryRunScope {
    if args.reach_audit {
        DryRunScope::AllListed
    } else {
        DryRunScope::StaticReach
    }
}

/// The `--output-file` path as the report writer opens it: a relative path
/// is relative to the process directory, also when `--root` names another
/// directory. The worktree check leaves out this same absolute path.
pub(super) fn absolute_output_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
}

/// Refuses an output format that the command cannot write. Only a run has the
/// survivors that SARIF reports.
pub(super) const fn check_output_format(input: &MutationCliInput<'_>) -> Result<(), &'static str> {
    match input.output {
        OutputFormat::Sarif if input.args.plan || input.subcommand.is_some() => Err(
            "`--format sarif` reports the survivors of a `fallow mutation` run; --plan and the subcommands support only human and json output",
        ),
        OutputFormat::Human | OutputFormat::Json | OutputFormat::Sarif => Ok(()),
        _ => Err("`fallow mutation` supports only human, json and sarif output"),
    }
}

/// Writes the SARIF document of a run to the report sink. `report` is the JSON
/// report of the run, with the exit code of the process. The caller opens the
/// `--output-file`, and discards it after an error.
///
/// # Errors
///
/// Returns an error for a run that failed or that a signal stopped. Nothing is
/// written in that case.
pub(super) fn write_run_sarif(
    input: &MutationCliInput<'_>,
    report: &serde_json::Value,
) -> Result<(), ProgrammaticError> {
    use crate::report::sarif_mutation::{mutation_run_evidence, print_mutation_sarif};

    let exit_code = report["exit_code"]
        .as_u64()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(crate::exit_codes::INVALID_INPUT.get());
    let evidence = mutation_run_evidence(report, input.root, exit_code)?;
    print_mutation_sarif(&evidence, input.root)
}

/// Refuses a run flag together with `--plan`.
pub(super) fn refuse_run_flags_in_plan(args: &MutationArgs) -> Result<(), ProgrammaticError> {
    let refused = if args.verdicts.is_some() {
        Some((
            "--verdicts joins the results of a run; a plan has no results",
            "mutation.verdicts",
        ))
    } else if args.typecheck.is_some() {
        Some((
            "--typecheck checks the mutants of a run; a plan has no survivors and runs no mutant",
            "mutation.typecheck",
        ))
    } else if args.kill_matrix {
        Some((
            "--kill-matrix requires a run; a plan collects no test outcomes",
            "mutation.killMatrix",
        ))
    } else if !args.kill_matrix_for.is_empty() {
        Some((
            "--kill-matrix-for requires a run; a plan collects no test outcomes",
            "mutation.killMatrixFor",
        ))
    } else if args.resume {
        Some((
            "--resume continues a run; a plan runs no mutant",
            "mutation.resume",
        ))
    } else if args.ignore_static || args.no_ignore_static {
        Some((
            "--ignore-static and --no-ignore-static need a dry run to detect static mutants; a plan runs no code",
            "mutation.ignoreStatic",
        ))
    } else {
        None
    };
    refused.map_or(Ok(()), |(message, context)| {
        Err(input_error(message, context))
    })
}

/// The reach selection of the run and where it comes from: the flag, else
/// the config key, else the default mode (see
/// [`ReachSelectionSource::Default`]). The selection keeps its record in the
/// cache, so `--no-cache` turns the config key and the default off and
/// refuses the flag.
///
/// [`ReachSelectionSource::Default`]: fallow_engine::programmatic::mutation::ReachSelectionSource::Default
fn reach_selection(
    input: &MutationCliInput<'_>,
) -> Result<
    (
        fallow_engine::programmatic::mutation::ReachSelectionMode,
        fallow_engine::programmatic::mutation::ReachSelectionSource,
    ),
    ProgrammaticError,
> {
    use fallow_config::MutationReachSelection;
    use fallow_engine::programmatic::mutation::{ReachSelectionMode, ReachSelectionSource};
    if input.args.reach_audit {
        return Ok((ReachSelectionMode::Off, ReachSelectionSource::Flag));
    }
    let selected = match input.args.reach_selection {
        Some(ReachSelectionFlag::Off) => (ReachSelectionMode::Off, ReachSelectionSource::Flag),
        Some(ReachSelectionFlag::On) => (ReachSelectionMode::On, ReachSelectionSource::Flag),
        Some(ReachSelectionFlag::Check) => (ReachSelectionMode::Check, ReachSelectionSource::Flag),
        None if input.no_cache => (
            ReachSelectionMode::Off,
            if input.config.reach_selection.is_some() {
                ReachSelectionSource::Config
            } else {
                ReachSelectionSource::Default
            },
        ),
        None => match input.config.reach_selection {
            None => (
                fallow_engine::programmatic::mutation::DEFAULT_REACH_SELECTION,
                ReachSelectionSource::Default,
            ),
            Some(MutationReachSelection::Off) => {
                (ReachSelectionMode::Off, ReachSelectionSource::Config)
            }
            Some(MutationReachSelection::On) => {
                (ReachSelectionMode::On, ReachSelectionSource::Config)
            }
            Some(MutationReachSelection::Check) => {
                (ReachSelectionMode::Check, ReachSelectionSource::Config)
            }
        },
    };
    if input.no_cache && selected.0 != ReachSelectionMode::Off {
        return Err(input_error(
            "--reach-selection keeps its record in the cache, so it cannot run with --no-cache",
            "mutation.reachSelection",
        ));
    }
    if input.args.repeat_dry_run && selected.0 == ReachSelectionMode::Check {
        return Err(input_error(
            "--repeat-dry-run removes nondeterministic tests from the coverage that --reach-selection check compares, so the two cannot run together",
            "mutation.reachSelection",
        ));
    }
    Ok(selected)
}

/// The mutant time cap of the run: the flag, else the config key, else the
/// default.
fn mutant_time_cap(
    input: &MutationCliInput<'_>,
) -> Result<fallow_engine::programmatic::mutation::MutantTimeCap, ProgrammaticError> {
    use fallow_engine::programmatic::mutation::MutantTimeCap;
    let (text, name) = match (&input.args.mutant_time_cap, &input.config.mutant_time_cap) {
        (Some(text), _) => (text.as_str(), "--mutant-time-cap"),
        (None, Some(text)) => (text.as_str(), "mutation.mutantTimeCap"),
        (None, None) => return Ok(MutantTimeCap::Default),
    };
    if text.trim() == "off" {
        return Ok(MutantTimeCap::Off);
    }
    parse_duration(text)
        .map(MutantTimeCap::Limit)
        .ok_or_else(|| {
            input_error(
                format!("{name} `{text}` is not a duration such as 90s or 3m, or `off`"),
                "mutation.mutantTimeCap",
            )
        })
}

/// The setup timeout of the run: the flag, else the config key, else `None`
/// (which uses the API default).
fn setup_timeout(input: &MutationCliInput<'_>) -> Result<Option<Duration>, ProgrammaticError> {
    let (text, name) = match (&input.args.setup_timeout, &input.config.setup_timeout) {
        (Some(text), _) => (text.as_str(), "--setup-timeout"),
        (None, Some(text)) => (text.as_str(), "mutation.setupTimeout"),
        (None, None) => return Ok(None),
    };
    parse_duration(text).map(Some).ok_or_else(|| {
        input_error(
            format!("{name} `{text}` is not a duration such as 90s, 10m or 1h"),
            "mutation.setupTimeout",
        )
    })
}

/// The type check mode of the run: the flag, else the config key, else off.
fn typecheck_mode(input: &MutationCliInput<'_>) -> TypecheckMode {
    match input.args.typecheck {
        Some(TypecheckFlag::Survivors) => TypecheckMode::Survivors,
        Some(TypecheckFlag::All) => TypecheckMode::All,
        None => input.config.typecheck.unwrap_or_default(),
    }
}

/// The retry scope of the run: the flag, else the config key, else `file`.
pub(super) fn retry_scope(
    input: &MutationCliInput<'_>,
) -> fallow_engine::programmatic::mutation::RetryScope {
    use fallow_config::MutationRetryScope;
    use fallow_engine::programmatic::mutation::RetryScope;
    match (input.args.retry_scope, input.config.retry_scope) {
        (Some(RetryScopeFlag::Covering), _) | (None, Some(MutationRetryScope::Covering)) => {
            RetryScope::Covering
        }
        _ => RetryScope::File,
    }
}

/// The `--report` file of a recheck, which the run replaces. The run writes
/// it after the run, so the worktree check leaves it out, as it does for the
/// `--output-file`.
pub(super) fn recheck_report_file<'a>(input: &'a MutationCliInput<'_>) -> Option<&'a Path> {
    input
        .args
        .recheck
        .then_some(input.args.report.as_deref())
        .flatten()
}
