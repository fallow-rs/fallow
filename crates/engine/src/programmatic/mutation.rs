//! Mutation run inputs shared across the process boundary.
use super::AnalysisOptions;
use fallow_output::{
    GateAdjustment, GateAdjustmentReason, GateName, GateOutcome, GateOutcomes, GateStatus,
    MutationGateMeasurements, MutationReport,
};
pub use fallow_types::mutation_typecheck::TypecheckMode;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// The code that a mutation run mutates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationRunScope {
    /// The added lines against a base ref. `None` detects the base ref the
    /// same way as `audit`. An explicit `analysis.diff_file` wins over the
    /// base ref.
    Changed {
        /// The base ref.
        base: Option<String>,
    },
    /// Each source file of the project.
    All,
    /// The files at these paths, or below these directories. A relative
    /// path is relative to the project root.
    Paths(Vec<PathBuf>),
}

impl Default for MutationRunScope {
    fn default() -> Self {
        Self::Changed { base: None }
    }
}

/// How a run records the arguments of the changed exported functions in its
/// dry run. The values stay in the gitignored cache directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordArgsMode {
    /// No recording.
    #[default]
    Off,
    /// Keep the types of the arguments only.
    Shapes,
    /// Keep the argument values, after the redaction of secrets, so that a
    /// replay can use them.
    Values,
}

/// Which test files to run before the mutant runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DryRunScope {
    /// Start with the test files in the static reach map.
    #[default]
    StaticReach,
    /// Run each test file that the runner lists and check the static map.
    AllListed,
}

impl DryRunScope {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes each field by reference to the skip predicate"
    )]
    const fn is_static(&self) -> bool {
        matches!(self, Self::StaticReach)
    }
}

/// The selection of the dry-run test files by recorded function reach. A run
/// with reach selection probes each file that a dry-run test file reaches,
/// keeps the functions that each test file entered in the dry-run cache, and
/// leaves a test file out of a later dry run when its record proves that it
/// cannot run a mutant of that run. It needs the cache, so `--no-cache` turns
/// it off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachSelectionMode {
    /// No probes and no selection.
    #[default]
    Off,
    /// Record the reach and leave out the test files that the record drops.
    On,
    /// Record the reach and dry-run each test file. The report gives each
    /// test file that the record drops and that covers a mutant.
    Check,
}

/// Where the reach selection mode of a run comes from. The report gives it
/// as `cache.reach_selection.source`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachSelectionSource {
    /// The caller set the mode, for example with `--reach-selection`. A
    /// programmatic caller that sets [`RunOptions::reach_selection`]
    /// counts as this source.
    #[default]
    Flag,
    /// The `mutation.reachSelection` config key.
    Config,
    /// Neither the caller nor the config set the mode. The mode is then
    /// [`DEFAULT_REACH_SELECTION`]. A mode other than `off` from this source
    /// applies only to the Vitest runner, because the soundness evidence of
    /// the selection exists for Vitest only. With another runner, the run
    /// adds no probes and builds the run of an `off` mode.
    Default,
}

/// The reach selection mode of a run when neither the caller nor the config
/// sets one (issue #5533).
pub const DEFAULT_REACH_SELECTION: ReachSelectionMode = ReachSelectionMode::On;

/// The cap of the measured test time of one mutant (issues #5501 and
/// #5538). A mutant whose estimate is over the cap runs its covering tests
/// in stages. When the measured time reaches the cap before each covering
/// test ran and no test killed it, it is `pending` with the reason
/// `mutant-time-cap`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutantTimeCap {
    /// [`DEFAULT_MUTANT_TIME_CAP`], and no cap in a `--kill-matrix` run: a
    /// capped mutant gives no complete kill evidence.
    #[default]
    Default,
    /// No cap.
    Off,
    /// The given cap.
    Limit(Duration),
}

/// The default cap of the estimated test time of one mutant: 1.5 times the
/// dry-run time of its covering tests and the setup time of their files.
pub const DEFAULT_MUTANT_TIME_CAP: Duration = Duration::from_secs(180);

impl MutantTimeCap {
    /// The cap of a run, `None` for no cap.
    #[must_use]
    pub const fn resolve(self, kill_matrix: bool) -> Option<Duration> {
        match self {
            Self::Default if kill_matrix => None,
            Self::Default => Some(DEFAULT_MUTANT_TIME_CAP),
            Self::Off => None,
            Self::Limit(cap) => Some(cap),
        }
    }
}

/// The tests of the retry that confirms a survivor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryScope {
    /// Each passing test of the test files of the covering tests. A test
    /// can read a value that an earlier test of its file cached, so the dry
    /// run attributes no hit to it (issue #3670). The wide set finds that
    /// test.
    #[default]
    File,
    /// Only the tests of the first run, again in a fresh companion. The
    /// retry costs about as much as the first run, but it does not find the
    /// test of a cached value, so a survivor is weaker evidence.
    Covering,
}

impl RetryScope {
    /// The value of `--retry-scope` and `mutation.retryScope`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Covering => "covering",
        }
    }

    /// True for the default wide scope.
    #[must_use]
    pub const fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }
}

/// Run options shared by the API and extension host. The host can pass
/// operator names and an authored document path without linking the mutator.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The protocol defines separate fields for these values"
)]
pub struct RunOptions<Operators, Authored> {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The code to mutate.
    pub scope: MutationRunScope,
    /// The operators to use. `None` uses the default set
    /// (`Operator::DEFAULT`).
    pub operators: Operators,
    /// Keep mutants near a file system, process, network or database sink.
    /// Only an explicit caller option can set this, never project config,
    /// because the run has no sandbox copy.
    pub allow_side_effects: bool,
    /// Execute all covering tests and retain complete killing test sets.
    pub kill_matrix: bool,
    /// The `--kill-matrix-for` targets: test files or runner test ids. Each
    /// mutant that a target test covers runs its target tests without bail.
    /// After a target kill, its other covering tests run with bail. A mutant
    /// that no target kills is `not_killed_by_target`, unless
    /// `kill_matrix_full` is set. The other mutants are `pruned`. Exclusive
    /// with `kill_matrix`.
    pub kill_matrix_targets: Vec<String>,
    /// Run the other covering tests of each target mutant also when no target
    /// kills it, and retry each survivor (`--kill-matrix-full`). Each mutant
    /// then gets a final status. Needs `kill_matrix_targets`.
    pub kill_matrix_full: bool,
    /// The maximum number of covered mutants to run, in rank order. A
    /// mutant that no dry-run test covers is `no_coverage` and does not
    /// count. The others become `pending`.
    pub max_mutants: Option<usize>,
    /// The maximum number of mutants on one source line, chosen at plan time
    /// in a fixed operator order. The others become `pending` with the reason
    /// `sampled-out`, and the run never executes them. `None` uses the
    /// `mutation.mutantsPerLine` config key, else keeps each mutant. A run of
    /// `mutant_ids` never samples.
    pub mutants_per_line: Option<usize>,
    /// Widen each changed line of the changed-code scope to the whole
    /// function that holds it. The other scopes ignore it. `false` still
    /// uses the `mutation.functionScope` config key.
    pub function_scope: bool,
    /// Run in a dirty git worktree, or outside a git worktree. The run still
    /// compares the worktree after the run.
    pub allow_dirty: bool,
    /// The JavaScript runtime. `None` uses the runtime of the runner from
    /// `PATH`: `node` for `node:test`, `bun` for `bun test`, and `node`,
    /// then `bun`, for Vitest.
    pub runtime: Option<PathBuf>,
    /// The number of companion processes. `None` uses one for each usable
    /// core up to 4 and half the cores above 4, capped by the memory.
    pub concurrency: Option<usize>,
    /// The time budget of the run. Mutants that did not start before it
    /// ends become `pending`.
    pub time_budget: Option<Duration>,
    /// The timeout of the companion `init` and the dry run. `None` uses
    /// 120 seconds.
    pub runner_timeout: Option<Duration>,
    /// The config file of the test runner, for example a separate Vitest
    /// config of the integration tests. A relative path is relative to the
    /// project root. The file must exist inside the project root. `None`
    /// uses the `mutation.runnerConfig` config key, else the default config
    /// discovery of the runner. Only the Vitest runner reads a config file.
    pub runner_config: Option<PathBuf>,
    /// The names of the Vitest projects that the run uses, as the Vitest
    /// `--project` flag selects them. Empty uses the
    /// `mutation.runnerProjects` config key, else each project. Only the
    /// Vitest runner reads it.
    pub runner_projects: Vec<String>,
    /// The files that the caller writes after the run, for example the
    /// `--output-file` report. The worktree check leaves them out, so an old
    /// report does not make the worktree dirty. A relative path is relative
    /// to the process directory, as the caller writes it.
    pub output_paths: Vec<PathBuf>,
    /// Which mutants to type-check through the TypeScript-Go companion of
    /// `--type-aware`: none, the survivors after their tests, or each
    /// covered mutant before its tests. A mutant whose mutated file does not
    /// type-check becomes `compile_error` and leaves the score. The run fails
    /// before the tests start when no trusted companion exists. The wire form
    /// is a boolean, or `"all"`.
    #[serde(with = "fallow_types::mutation_typecheck::setting")]
    pub typecheck: TypecheckMode,
    /// Reuse the final results in the outcome journal of an interrupted
    /// earlier run, and run only the other mutants. A journal of other
    /// inputs stops the run with `FALLOW_MUTATION_RESUME_MISMATCH`. With no
    /// journal, the run starts from the beginning and the report says so.
    /// Without this option, the run starts a new journal.
    pub resume: bool,
    /// Run only the mutants with these ids, for example the survivors of an
    /// earlier report after new tests. Each id must be in the plan of the
    /// scope, or the run fails with `FALLOW_MUTATION_UNKNOWN_MUTANT`. Empty
    /// runs each mutant of the scope.
    pub mutant_ids: Vec<String>,
    /// Allow a dirty worktree when each dirty path is a test file: a path
    /// that the test path rules match, or a test file of the plan. Another
    /// dirty path fails the run with `FALLOW_MUTATION_NON_TEST_CHANGE`, so
    /// the run proves a change of the tests only. `allow_dirty` wins.
    pub test_changes_only: bool,
    /// Record the arguments of the changed exported functions in a record
    /// pass after the mutant runs. Off by default.
    pub record_args: RecordArgsMode,
    /// Replay each recorded input of each `reverted-change` mutant on the
    /// base body and on the head body, and report the inputs whose results
    /// differ. Needs a changed scope, the `reverted-change` operator and
    /// [`RecordArgsMode::Values`]. Off by default.
    pub divergences: bool,
    /// Run an observe pass after the mutant runs and give each `survived`
    /// mutant of a pure expression site an advisory `cause`. Off by default.
    pub survivor_causes: bool,
    /// The test files to include in the dry run.
    #[serde(skip_serializing_if = "DryRunScope::is_static")]
    pub dry_run_scope: DryRunScope,
    /// The selection of the dry-run test files by recorded function reach.
    /// Off by default for programmatic callers; the CLI resolves unset
    /// inputs to [`DEFAULT_REACH_SELECTION`] with
    /// [`ReachSelectionSource::Default`].
    pub reach_selection: ReachSelectionMode,
    /// Where `reach_selection` comes from. With
    /// [`ReachSelectionSource::Default`], a mode other than `off` applies
    /// only to the Vitest runner.
    pub reach_selection_source: ReachSelectionSource,
    /// The tests of the retry that confirms a survivor. The default is
    /// [`RetryScope::File`].
    pub retry_scope: RetryScope,
    /// The cap of the estimated test time of one mutant.
    pub mutant_time_cap: MutantTimeCap,
    /// Dry-run the test files a second time before the mutant runs. A test
    /// that does not repeat its result or the mutants that it reaches becomes
    /// a baseline failure, so it decides no mutant status. Off by default.
    pub repeat_dry_run: bool,
    /// The authored mutants to run with the operator mutants (`--mutants`).
    /// The report holds them in its `authored` section, outside the score.
    pub authored: Authored,
    /// Skip covered static mutants (module-level code executed during module
    /// load) without running tests, marking them `pruned` with `prune_reason`
    /// `ignored-static` and excluding them from the score. `None` defers to
    /// `mutation.ignoreStatic` (default `false`); `Some(bool)` overrides it.
    pub ignore_static: Option<bool>,
    /// List the mutants that a syntactic rule proves equivalent. Only a plan
    /// reads this option.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// One percent-threshold mutation gate, `None` when no minimum applies.
fn mutation_percent_gate(measured: Option<f64>, minimum: Option<f64>) -> Option<GateOutcome> {
    let minimum = minimum?;
    Some(measured.map_or_else(
        || GateOutcome {
            threshold: Some(minimum),
            ..GateOutcome::new(GateStatus::Skipped, true)
        },
        |fraction| {
            let percent = fraction * 100.0;
            GateOutcome::measured(
                if percent < minimum {
                    GateStatus::Fail
                } else {
                    GateStatus::Pass
                },
                true,
                percent,
                minimum,
            )
        },
    ))
}

/// The gates of a `fallow mutation` run, `None` when no minimum applies.
///
/// `min_score` and `min_coverage` are the minimums in percent. When
/// `measured` counts unproven kills, the score entry gives their number in
/// `observed_adjustment`, because its `observed` is not `summary.score`. Each
/// gate compares `fraction * 100` with its minimum, which is the rule that
/// `run_exit_code` of the mutation command reads off these entries.
/// A run with no measured value reports `skipped` and keeps the minimum as its
/// `threshold`. Each gate is always enforced: a recheck drops the minimums and
/// gets no entries.
pub fn mutation_gate_outcomes(
    measured: MutationGateMeasurements,
    min_score: Option<f64>,
    min_coverage: Option<f64>,
) -> Option<GateOutcomes> {
    let mut gates = GateOutcomes::new();
    gates.insert_if(
        GateName::MutationMinScore,
        mutation_percent_gate(measured.score, min_score).map(|gate| GateOutcome {
            observed_adjustment: (measured.unproven_kills > 0).then_some(GateAdjustment {
                reason: GateAdjustmentReason::UnprovenKill,
                count: measured.unproven_kills,
            }),
            ..gate
        }),
    );
    gates.insert_if(
        GateName::MutationMinCoverage,
        mutation_percent_gate(measured.coverage, min_coverage),
    );
    gates.into_option()
}

/// The exit code of the gates of a finished run, read off `gate_outcomes`:
/// 1 only when at least one gate entry (`mutation-min-score` or
/// `mutation-min-coverage`) is an enforced `fail`, so the exit code and the
/// published verdicts are one rule. Survivors alone never fail a run. A run
/// with no measured value has a `skipped` entry and passes here; a run in
/// which baseline failures leave each mutant without a test result exits 2
/// through `baseline_blocked_run_error` instead, and a gated run with an
/// `unreliable-baseline` error through `unreliable_gate_error`. A `--reach-selection check`
/// run whose selection dropped a test file that covers a mutant exits 2: the
/// selection is wrong, so the run found a defect of the tool.
#[must_use]
pub fn run_exit_code(report: &MutationReport) -> u8 {
    let violated = report
        .cache
        .as_ref()
        .and_then(|cache| cache.reach_selection.as_ref())
        .is_some_and(|reach| !reach.violations.is_empty());
    if violated {
        return 2;
    }
    let failed = report
        .gate_outcomes
        .as_ref()
        .is_some_and(GateOutcomes::fails_run);
    u8::from(failed)
}

/// Operation selected explicitly by the extension host.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// Build a plan without running project code.
    Plan,
    /// Run the project tests.
    Run,
    /// Check a claim document.
    Claims(PathBuf),
    /// Check a law document.
    Laws(PathBuf),
    /// Compare changed tests against a base ref.
    VerifyTests,
    /// Prepare a plan for the host's test command.
    PrepareTestRun,
}

/// Wire v1 request for the mutation extension.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request<T> {
    /// The host must explicitly select an operation.
    pub operation: Operation,
    /// Validated options, including the absolute project directory.
    pub options: T,
    /// An authored mutant file that the extension reads before planning.
    pub authored_path: Option<PathBuf>,
    /// An optional verdict file for a run.
    pub verdicts: Option<PathBuf>,
    /// Minimum score in percent.
    pub min_score: Option<f64>,
    /// Minimum coverage in percent.
    pub min_coverage: Option<f64>,
    /// Keep gate verdicts in the saved report without enforcing them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub report_only: bool,
}

/// A completed operation. The host owns the final output stream.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// Exit status of the evaluated gates.
    pub exit_code: u8,
    /// The same JSON document as the in-process command.
    pub document: serde_json::Value,
}

/// The environment variable that gives a test run of the project the plan
/// file of `fallow mutation test-run`. The Vitest entry `fallow/vitest` reads
/// it.
pub const TEST_RUN_PLAN_ENV: &str = "FALLOW_MUTATION_TEST_RUN";

/// The result of the plan step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationTestRunPreparation {
    /// The plan is ready: give `plan_file` to the test run in
    /// [`TEST_RUN_PLAN_ENV`].
    Armed {
        /// The plan file.
        plan_file: PathBuf,
        /// The plan id, the directory name of the plan below the cache.
        plan_id: String,
        /// The covered mutants of the plan.
        mutants: usize,
        /// The static test files of the plan.
        test_files: usize,
    },
    /// The test run gives no facts for this plan. Run the tests without the
    /// variable.
    Unarmed {
        /// Why the plan gives no facts.
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    type Options = RunOptions<Option<Vec<String>>, Vec<serde_json::Value>>;

    /// The options cross a process boundary, and the other process can know
    /// only the boolean form of `typecheck`.
    #[test]
    fn typecheck_keeps_its_boolean_wire_form() {
        for (mode, wire) in [
            (TypecheckMode::Off, serde_json::json!(false)),
            (TypecheckMode::Survivors, serde_json::json!(true)),
            (TypecheckMode::All, serde_json::json!("all")),
        ] {
            let options = Options {
                typecheck: mode,
                ..Options::default()
            };
            let value = serde_json::to_value(&options).expect("serializes");
            assert_eq!(value["typecheck"], wire);
            let read: Options = serde_json::from_value(value).expect("reads");
            assert_eq!(read.typecheck, mode);
        }
        let read: Options =
            serde_json::from_value(serde_json::json!({ "typecheck": "survivors" })).expect("name");
        assert_eq!(read.typecheck, TypecheckMode::Survivors);
        let error = serde_json::from_value::<Options>(serde_json::json!({ "typecheck": "off" }))
            .expect_err("not a wire value");
        assert!(
            error
                .to_string()
                .contains(r#"expected true, false, "survivors" or "all""#),
            "{error}"
        );
    }
}
