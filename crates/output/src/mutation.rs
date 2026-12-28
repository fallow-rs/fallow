//! Independent JSON contracts for mutation testing.
//!
//! A mutation report never contains source text, so a report can leave the
//! machine without the code of the project. A mutant is identified by its id, file, position and operator.
//! The `change` of a mutant uses a fixed vocabulary of operator tokens,
//! literals and placeholders, never project text.
//! The `inspect` command shows the code of one mutant.

use fallow_types::envelope::{ElapsedMs, ToolVersion};
use fallow_types::mutation_typecheck::TypecheckMode;
use serde::{Deserialize, Serialize};

use crate::audit_test_reach::TestReachClass;
use crate::gate_outcomes::GateOutcomes;
pub use crate::mutation_cache::{
    MUTATION_KEEP_REASONS, MutationCacheOutput, MutationKeptByOutput, MutationReachSelectionMode,
    MutationReachSelectionOutput, MutationReachSelectionSource, MutationReachViolation,
    MutationSourceKey, MutationTestRunFactsOutput,
};
use crate::mutation_cause::{MutantCause, MutationSurvivorCausesOutput};
pub use crate::mutation_plan_runner::MutationPlanRunner;
use crate::mutation_replay::{MutantWitness, MutationRecordingOutput, MutationReplayOutput};
use crate::mutation_skipped::{MutationPlanSkipped, MutationSkippedByReason};
pub use crate::mutation_tasks::{
    MutationTask, MutationTaskCoveringFile, MutationTasksOutput, MutationTasksSchemaVersion,
    MutationTasksScope, MutationTasksSummary, serialize_mutation_tasks_json_output,
};
pub use crate::mutation_workers::{
    MutationWorkerChecks, MutationWorkerModeUse, MutationWorkerModes,
};
use crate::root_envelopes::serialize_named_json_output;

/// The mutant ID epoch of a new report or plan.
pub const MUTATION_ID_EPOCH: u32 = 2;
/// Current mutation report schema version.
pub const MUTATION_SCHEMA_VERSION: u32 = 1;
/// Current mutation plan schema version.
pub const MUTATION_PLAN_SCHEMA_VERSION: u32 = 1;
/// Current mutation inspect schema version.
pub const MUTATION_INSPECT_SCHEMA_VERSION: u32 = 1;
/// Current mutation tasks schema version.
pub const MUTATION_TASKS_SCHEMA_VERSION: u32 = 1;
/// The code of the run finding for tests that share a test id in the dry run.
pub const DUPLICATE_TEST_IDS_CODE: &str = "duplicate-test-ids";
/// The code of the run finding for tests that the dry run skipped or marked as
/// todo, in a test file of the plan. Such a test checks nothing.
pub const SKIPPED_TESTS_CODE: &str = "skipped-tests";
/// The code of the run finding for a run whose tests failed with no active
/// mutant after they passed in the dry run.
pub const UNRELIABLE_BASELINE_CODE: &str = "unreliable-baseline";
/// The code of the run finding for a mutant whose killing test also fails with
/// no active mutant, so the kill is no evidence.
pub const UNPROVEN_KILL_CODE: &str = "unproven-kill";

crate::wire::report_version!(MutationSchemaVersion);

crate::wire::report_version!(MutationPlanSchemaVersion);

/// The result of one mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutantStatus {
    /// A covering test failed.
    Killed,
    /// The run passed its timeout. A retry in a new companion with twice the
    /// time also timed out, when the time budget allowed the retry. The
    /// mutant counts as detected.
    Timeout,
    /// Each covering test passed, also in a retry in a new companion when
    /// the time budget allowed the retry.
    Survived,
    /// No test reaches the mutant.
    NoCoverage,
    /// The runner failed for a reason outside the tests.
    RuntimeError,
    /// The second run in a new companion changed whether the tests detect
    /// the mutant.
    Flaky,
    /// A static rule or a run filter (such as `--ignore-static` or
    /// `--kill-matrix-for`) removed the mutant.
    Pruned,
    /// The mutant did not run: the mutant limit or the time budget ended first.
    Pending,
    /// A verdict marks the mutant as equivalent to the original code: no
    /// test can detect it.
    Equivalent,
    /// The mutated file does not type-check. Only a run with `--typecheck`
    /// gives this status: to a survivor after its tests, or with
    /// `--typecheck=all` to a mutant that ran no test. The mutant does not
    /// count in the score.
    CompileError,
    /// Each covering `--kill-matrix-for` target test passed, and the
    /// target-first mode ran no other test. It is a final status of that
    /// mode, but it says nothing about the other tests: they can kill the
    /// mutant or let it survive. The mode has no score.
    NotKilledByTarget,
}

/// The `pending_reason` of a mutant that the `--mutants-per-line` limit left
/// out of the plan.
pub const SAMPLED_OUT_REASON: &str = "sampled-out";

/// The `pending_reason` of a mutant that a test killed with an error, when the
/// time budget ended before a control run of the test.
pub const TIME_BUDGET_REASON: &str = "time-budget";

/// The `pending_reason` of a mutant that a test killed with an error, when a
/// signal ended the run before a control run of the test.
pub const INTERRUPTED_REASON: &str = "interrupted";

/// The `pending_reason` of a mutant that did not run, because no covering test
/// passes with no active mutant any more.
pub const NO_PASSING_TEST_REASON: &str = "no-passing-test";

/// The `pending_reason` of a mutant that reached `--mutant-time-cap` with no
/// kill.
pub const MUTANT_TIME_CAP_REASON: &str = "mutant-time-cap";

/// The `prune_reason` of a covered static mutant that `--ignore-static` or
/// `mutation.ignoreStatic` skipped without running tests.
pub const IGNORED_STATIC_REASON: &str = "ignored-static";

/// True when no mutant got a test result and each mutant is final. `mutants`
/// gives the status and the `prune_reason` of each mutant.
///
/// A `pending` mutant means that a limit stopped the run. A run in which
/// `--ignore-static` skipped each mutant that could run is a choice of the
/// user. Neither run counts here.
#[must_use]
pub fn mutation_run_has_no_result<'a>(
    mutants: impl IntoIterator<Item = (MutantStatus, Option<&'a str>)>,
) -> bool {
    let mut counts = MutationStatusCounts::default();
    let mut has_ignored_static = false;
    for (status, prune_reason) in mutants {
        counts.add(status);
        has_ignored_static |=
            status == MutantStatus::Pruned && prune_reason == Some(IGNORED_STATIC_REASON);
    }
    let tested = counts.killed
        + counts.timeout
        + counts.survived
        + counts.flaky
        + counts.not_killed_by_target;
    let only_ignored = has_ignored_static && counts.no_coverage == 0 && counts.runtime_error == 0;
    tested == 0 && counts.pending == 0 && !only_ignored
}

/// The number of mutants for each status, and the mutation score.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationStatusCounts {
    /// Each mutant.
    pub total: usize,
    /// Killed mutants.
    pub killed: usize,
    /// Mutants that passed their timeout.
    pub timeout: usize,
    /// Mutants that each covering test let pass.
    pub survived: usize,
    /// Mutants that no test reaches.
    pub no_coverage: usize,
    /// Mutants with a runner fault.
    pub runtime_error: usize,
    /// Mutants where the second run in a new companion changed whether the
    /// tests detect the mutant.
    pub flaky: usize,
    /// Mutants that a static rule or a run filter removed.
    pub pruned: usize,
    /// Mutants that did not run.
    pub pending: usize,
    /// Mutants that a verdict marks as equivalent.
    pub equivalent: usize,
    /// Mutants that do not type-check. A report from a version before
    /// `--typecheck` has no such field, so it reads as 0.
    #[serde(default)]
    pub compile_error: usize,
    /// The `compile_error` mutants that ran no test, because the type check
    /// before the tests rejected them (`--typecheck=all`). They are part of
    /// `compile_error`. Absent when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub compile_error_before_tests: usize,
    /// Mutants that no target test kills in the target-first mode of
    /// `--kill-matrix-for`. A report from a version before this mode has no
    /// such field, so it reads as 0.
    #[serde(default)]
    pub not_killed_by_target: usize,
}

impl MutationStatusCounts {
    /// The mutants that ran against the tests: `killed`, `timeout`,
    /// `survived`, `runtime_error`, `flaky`, `compile_error` and
    /// `not_killed_by_target`. A `compile_error` mutant that the type check
    /// before the tests rejected did not run.
    #[must_use]
    pub const fn executed(&self) -> usize {
        self.killed
            .saturating_add(self.timeout)
            .saturating_add(self.survived)
            .saturating_add(self.runtime_error)
            .saturating_add(self.flaky)
            .saturating_add(
                self.compile_error
                    .saturating_sub(self.compile_error_before_tests),
            )
            .saturating_add(self.not_killed_by_target)
    }

    /// Adds the mutant of `result`.
    pub const fn add_result(&mut self, result: &MutantResult) {
        self.add(result.status);
        if result.rejected_before_tests {
            self.compile_error_before_tests += 1;
        }
    }

    /// Adds one mutant with `status`. [`Self::add_result`] also counts a
    /// mutant that ran no test.
    pub const fn add(&mut self, status: MutantStatus) {
        self.total += 1;
        match status {
            MutantStatus::Killed => self.killed += 1,
            MutantStatus::Timeout => self.timeout += 1,
            MutantStatus::Survived => self.survived += 1,
            MutantStatus::NoCoverage => self.no_coverage += 1,
            MutantStatus::RuntimeError => self.runtime_error += 1,
            MutantStatus::Flaky => self.flaky += 1,
            MutantStatus::Pruned => self.pruned += 1,
            MutantStatus::Pending => self.pending += 1,
            MutantStatus::Equivalent => self.equivalent += 1,
            MutantStatus::CompileError => self.compile_error += 1,
            MutantStatus::NotKilledByTarget => self.not_killed_by_target += 1,
        }
    }

    /// Removes one mutant with `status`. The count never goes below zero.
    pub const fn remove(&mut self, status: MutantStatus) {
        let count = match status {
            MutantStatus::Killed => &mut self.killed,
            MutantStatus::Timeout => &mut self.timeout,
            MutantStatus::Survived => &mut self.survived,
            MutantStatus::NoCoverage => &mut self.no_coverage,
            MutantStatus::RuntimeError => &mut self.runtime_error,
            MutantStatus::Flaky => &mut self.flaky,
            MutantStatus::Pruned => &mut self.pruned,
            MutantStatus::Pending => &mut self.pending,
            MutantStatus::Equivalent => &mut self.equivalent,
            MutantStatus::CompileError => &mut self.compile_error,
            MutantStatus::NotKilledByTarget => &mut self.not_killed_by_target,
        };
        if *count > 0 {
            *count -= 1;
            self.total -= 1;
        }
    }

    /// The mutation score over the executed mutants: `(killed + timeout) /
    /// (killed + timeout + survived)`, from 0 to 1. `None` when no mutant
    /// ran to a tested result.
    ///
    /// `no_coverage` mutants stay out of the score;
    /// [`MutationSummary::coverage`] reports them. Runtime errors, flaky, pruned,
    /// pending, equivalent, compile-error and not-killed-by-target mutants
    /// never count.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "mutant counts are far below 2^52"
    )]
    pub fn score(&self) -> Option<f64> {
        let detected = self.killed.saturating_add(self.timeout);
        let executed = detected.saturating_add(self.survived);
        (executed > 0).then(|| detected as f64 / executed as f64)
    }

    /// [`Self::score`] with `more` survivors.
    #[must_use]
    pub fn score_with_survivors(mut self, more: usize) -> Option<f64> {
        self.survived = self.survived.saturating_add(more);
        self.score()
    }
}

/// The values that the mutation gates compare, each a fraction from 0 to 1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MutationGateMeasurements {
    /// The score, with each mutant of `unproven_kills` as a survivor.
    pub score: Option<f64>,
    /// The coverage.
    pub coverage: Option<f64>,
    /// The mutants with an `unproven-kill` error. [`MutationSummary::score`]
    /// leaves them out.
    pub unproven_kills: usize,
}

/// Whether the result is conclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationCompletionStatus {
    /// Each planned mutant has a final status. `not_killed_by_target` is a
    /// final status of the target-first mode. An empty survivor list is
    /// conclusive.
    Complete,
    /// At least one planned mutant has no final status.
    Partial,
}

/// Why a run is partial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationIncompleteReason {
    /// At least one mutant has the status `runtime_error`.
    RuntimeError,
    /// The mutant limit left covered mutants `pending`.
    MutantLimit,
    /// The `--mutants-per-line` limit left mutants out of the plan. They are
    /// `pending` with the reason `sampled-out`.
    SampledOut,
    /// The time budget ended before each mutant ran.
    TimeBudget,
    /// At least one mutant reached `--mutant-time-cap` with no kill. It is
    /// `pending` with the reason `mutant-time-cap`.
    MutantTimeCap,
    /// The plan did not instrument at least one selected file.
    SkippedFiles,
    /// The runner never loaded at least one instrumented file that has a
    /// planned mutant and a static test file.
    UnloadedFiles,
    /// The runner does not list at least one static test file, so its tests
    /// never ran. A mutant that only such a file reaches is `no_coverage` or
    /// `survived` without proof. The `errors` entry
    /// `test-files-not-discovered` names the files.
    TestFilesNotDiscovered,
    /// A test or a test file failed before any mutant was active.
    BaselineFailure,
    /// The run changed the git worktree.
    WorktreeChanged,
    /// The type check of the survivors failed, so a survivor can be a
    /// mutant that does not type-check.
    TypecheckFailed,
    /// The end-of-run worktree check failed, so stray writes are unknown.
    WorktreeUnchecked,
    /// A signal stopped the run during the mutant runs. Each mutant whose
    /// run did not end before the signal is `pending`, and a survivor or a
    /// timeout that got no retry keeps its first status.
    Interrupted,
}

/// The completion status of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCompletion {
    /// `complete` or `partial`.
    pub status: MutationCompletionStatus,
    /// Why the run is partial, sorted. Empty for a complete run.
    pub reasons: Vec<MutationIncompleteReason>,
}

impl MutationCompletion {
    /// A completion with `reasons`. The status is `complete` only when the
    /// list is empty.
    #[must_use]
    pub fn from_reasons(mut reasons: Vec<MutationIncompleteReason>) -> Self {
        reasons.sort_unstable();
        reasons.dedup();
        let status = if reasons.is_empty() {
            MutationCompletionStatus::Complete
        } else {
            MutationCompletionStatus::Partial
        };
        Self { status, reasons }
    }
}

/// Which code a run mutates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationScopeKind {
    /// The added lines against a base ref.
    Changed,
    /// Each source file of the project.
    All,
    /// The files at the given paths.
    Paths,
}

/// The scope of a plan or a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationScopeOutput {
    /// The kind of scope.
    pub kind: MutationScopeKind,
    /// The base ref of a `changed` scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
}

/// The JavaScript runtime that ran the companion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRuntimeOutput {
    /// `node` or `bun`.
    pub name: String,
    /// The version that the runtime reports.
    pub version: String,
}

/// The test runner of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRunnerOutput {
    /// The runner name, for example `vitest`.
    pub name: String,
    /// The runner version from the project.
    pub version: String,
    /// The wire protocol version of the companion.
    pub protocol_version: u32,
    /// The runtime of the mutation runner.
    pub runtime: MutationRuntimeOutput,
    /// The number of mutation runner processes that ran mutants.
    pub concurrency: usize,
    /// Facts of the runner setup that limit the result, kebab-case.
    /// `typecheck-not-run`: the project config enables the Vitest type-check
    /// pass, and the run did not execute it, so a type-level kill is not
    /// counted. Absent when the runner states no fact.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The mutant runs and their time in each worker mode of the runner, and
    /// the checks that decided the modes. Absent when no mutant run stated a
    /// mode and no check ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_modes: Option<MutationWorkerModes>,
}

/// The source position of a mutant. No source text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutantLocation {
    /// The stable mutant id.
    pub mutant_id: String,
    /// The root-relative path, with forward slashes.
    pub file: String,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based column.
    pub column: u32,
    /// The byte span in the original file.
    pub span: (u32, u32),
    /// The operator name, kebab-case.
    pub operator: String,
    /// The name of the enclosing function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The 1-based first line of the enclosing function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_line: Option<u32>,
    /// The byte span of the enclosing function. It equals the `span` of the
    /// `functions[]` entry that counts the mutant. Absent in a report that
    /// an older version wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_span: Option<(u32, u32)>,
    /// The 1-based execution rank of a planned mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    /// The edit of the mutant, without project text. Absent in a report
    /// that an older version wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<MutantChange>,
    /// True when the mutant is a string literal inside a structured logger
    /// call (`*.debug`, `*.trace`, `logger.*`, `log.*`) or a pure removal of
    /// one. Absent for all other mutants.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_logger_call: bool,
}

/// The edit of a mutant, without project text.
///
/// Each side is an operator token (for example `??` or `<=`), a fixed literal
/// (`true`, `undefined`, `""`, `"fallow"`, `void 0`), a regular expression
/// token (`^`, `$`, `[`, `[^`, `+`, `{n,m}`, `\d`), or a placeholder for a
/// side that is project code: `<condition>`, `<call>`, `<expression>`,
/// `<string>`, `<template>`, `<statement>`, `<statements>`, `<array>` or
/// `<object>`. An
/// empty side means that the edit removes the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutantChange {
    /// The token or placeholder before the edit.
    pub from: String,
    /// The token or placeholder after the edit.
    pub to: String,
}

/// One mutant of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct MutantResult {
    /// The mutant and its position.
    #[serde(flatten)]
    pub location: MutantLocation,
    /// The final status.
    pub status: MutantStatus,
    /// Evidence about this result. `unplanned-reach` means that a test file
    /// hit the mutant without a path in the static test map.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reliability_notes: Vec<String>,
    /// Why a `pruned` mutant did not run, kebab-case (a static rule,
    /// `no-target-coverage`, `not-selected`, or `ignored-static`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune_reason: Option<String>,
    /// Why a `pending` mutant has no final status, kebab-case.
    /// `clock-unconfirmed` means the watchdog stopped both attempts and the
    /// control run did not pass or could not start.
    /// `sampled-out`: the `--mutants-per-line` limit left the mutant out of
    /// the plan. `mutant-time-cap`: the measured test time of the mutant
    /// reached `--mutant-time-cap` before each covering test ran, and the
    /// tests that ran did not kill the mutant; `tests_run`,
    /// `estimated_test_ms`, `time_cap_ms` and `duration_ms` give the cost.
    /// `time-budget` and `interrupted`: a test killed the mutant with an error
    /// that is no assertion failure, and the time budget or a signal ended the
    /// run before a control run showed that the test passes without the mutant.
    /// `no-passing-test`: the mutant did not run, because no covering test
    /// passes with no active mutant any more. A mutant that the mutant limit
    /// or the time budget left out has no reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_reason: Option<String>,
    /// The covering tests that ran for a `mutant-time-cap` mutant: the first
    /// tests of its run order that ran before the measured test time reached
    /// the cap. The length of `covering_tests` is the count of all covering
    /// tests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests_run: Option<usize>,
    /// The estimated test time of a `mutant-time-cap` mutant in
    /// milliseconds: 1.5 times the dry-run time of each covering test and
    /// the setup time of their test files. A mutant whose estimate is over
    /// the cap runs its covering tests in stages. The cap compares the
    /// measured time of the stages (`duration_ms`), not this estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_test_ms: Option<u64>,
    /// The `--mutant-time-cap` of a `mutant-time-cap` mutant in
    /// milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_cap_ms: Option<u64>,
    /// The test that killed the mutant in this run. Absent for a kill by an
    /// error outside a test.
    ///
    /// This is evidence of one run, not a stable fact. A normal run stops at
    /// the first failing test. A kill matrix run retains each failing test
    /// in `killing_tests`. Tests run in measured fastest-first order, so a
    /// second run on the same code can name another first killer. No
    /// fingerprint or baseline comparison uses this field.
    ///
    /// The retry of a survivor also runs the other tests of its test files,
    /// so this test can be absent from `covering_tests`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count. Empty
    /// outside `--kill-matrix`; `killed_by` keeps the first killer.
    pub killing_tests: Vec<String>,
    /// True only for exact requested membership with terminal pass or fail results.
    pub kill_matrix_complete: bool,
    /// The tests that reached the mutant in the dry run, sorted by test id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covering_tests: Vec<String>,
    /// True when the mutant runs while a module loads, outside each test.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub static_mutant: bool,
    /// The duration of one run in milliseconds. A `killed` mutant after a
    /// retry reports the retry. Each other status reports the first run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// How tests reach the code of the mutant in the module graph. A
    /// `no_coverage` mutant has this field. A `survived` static mutant in a
    /// value export declaration has it too, so a reader can see which test
    /// files name the export. The other mutants do not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_reach: Option<MutantTestReach>,
    /// True when the status comes from a first run and a retry in a new
    /// companion. A `survived` or `timeout` mutant that the time budget kept
    /// from its retry has `unretried` in place of this field. A static
    /// `survived` mutant that ran each covering test has neither field: it
    /// gets no retry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retried: bool,
    /// True when the mutant is `survived` or `timeout` and got no retry,
    /// because the time budget ended first. Its status comes from one run,
    /// so a slow or flaky first run can give it. Also true for a `killed`
    /// mutant whose killing test is doubtful, when the kill got no repeat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unretried: bool,
    /// The runs that gave the status of a `retried` mutant: the first run,
    /// then each later run. Absent when the mutant got no retry, and absent for a
    /// `cached` mutant. Each duration is evidence of one run, so no
    /// fingerprint or baseline comparison uses this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<MutantAttempt>,
    /// True when the status comes from the result cache of an earlier run.
    /// The mutant did not run in this run. `--no-cache` runs each mutant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached: bool,
    /// True when the status comes from the journal of an interrupted run
    /// (`--resume`). The mutant did not run in this run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumed: bool,
    /// True when the status and its evidence come from the earlier report
    /// of a `--recheck` run: the recheck did not select the mutant, its file
    /// has the digest of that report, and each test file of its killing
    /// tests exists. The mutant did not run in this run, and the kill matrix
    /// of this run has no evidence of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
    /// The TypeScript diagnostic codes of the new errors of a
    /// `compile_error` mutant, sorted, at most 8.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_error_codes: Vec<u32>,
    /// True for a `compile_error` mutant that ran no test, because the type
    /// check before the tests rejected it (`--typecheck=all`). Absent for a
    /// `compile_error` mutant that survived its tests first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rejected_before_tests: bool,
    /// An advisory hint that the mutant may be equivalent to the original
    /// code. The hint never changes the status: the mutant stays `survived`
    /// and counts in the score. A person decides, and records the decision in
    /// a verdict file. The hint can be wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equivalence_hint: Option<MutantEquivalenceHint>,
    /// The replay of a recorded input. Present only after a `--record-args
    /// values` run, for a survived or uncovered mutant with a recorded input
    /// of its export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<MutantWitness>,
    /// What stopped the run that gave a `timeout` status: the loop check of
    /// the mutant switch, or a clock. Absent for each other status, and for
    /// a `timeout` of a report from a version before this field. A retried
    /// timeout has the cause of its retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_cause: Option<MutantTimeoutCause>,
    /// How the deciding run detected a killed mutant. A failed assertion
    /// gives `assertion`. Other exceptions, including module load errors,
    /// give `error`. A test past its time limit gives `timeout`. Two worker
    /// failures with a passing control give `crash`.
    /// Absent for each other status, for a `cached` or `resumed` result, and
    /// when the runner did not state the kind. A `carried` result keeps the
    /// kind of the earlier report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<MutantFailureKind>,
    /// Why no test detected a `survived` mutant. Present only after a
    /// `--survivor-causes` run, for a survivor of a pure expression site that
    /// the observe pass evaluated. Advisory: it never changes the status or
    /// the score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<MutantCause>,
}

/// What stopped a run that timed out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutantTimeoutCause {
    /// The mutant switch counted its calls in a test and, at a count check,
    /// found the CPU time of the test thread over `loop_budget_ms`. Load from
    /// other processes on the host does not move that clock.
    LoopCheck,
    /// A wall clock: the test timeout of the runner, the watchdog of the
    /// companion, or a loop check on a runtime with no thread CPU clock.
    /// Host load can cause such a timeout.
    Clock,
}

/// Why a survivor may be equivalent: a fact of the type check or of the
/// call evidence. The hint is advisory and never changes the status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutantEquivalenceHint {
    /// The mutant removes an optional-chaining link (`?.`) or a nullish
    /// fallback (`a ?? b` to `a`), and the declared type of the receiver
    /// excludes `null` and `undefined`. If no run-time
    /// value can be nullish, the mutant is equivalent. A run-time value can
    /// still be nullish, for example in a method that loses its `this`, or
    /// in a call whose declared return type hides a nullish value.
    TypeNonNullish,
    /// The mutant sets a branch or loop test to a constant. The test reads a
    /// parameter, each visible call of the function passes the same literal
    /// for it, and the literal gives the test the same constant. The
    /// call evidence and the closed-world gate of the `constant-parameter`
    /// rule prove the calls. A caller outside the project can still pass
    /// another value.
    ConstantParameter,
}

/// One run of a retried mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutantAttempt {
    /// The status of this run alone.
    pub status: MutantStatus,
    /// The duration of this run in milliseconds. A watchdog timeout reports
    /// the wait of the watchdog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The test that killed the mutant in this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count. Empty
    /// outside `--kill-matrix`; `killed_by` keeps the first killer.
    pub killing_tests: Vec<String>,
    /// True only for exact requested membership with terminal pass or fail results.
    pub kill_matrix_complete: bool,
    /// How the run detected the mutant. Absent for a run that did not detect
    /// it, and absent when the runner did not state the kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<MutantFailureKind>,
    /// The first line of the reason of a `runtime_error` run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// True when the watchdog stopped this run before the runner gave a
    /// result. A test timeout of the runner leaves it false. A hang and
    /// high host load can both cause a watchdog stop. Only a retried
    /// mutant has `attempts`, so a mutant with no retry has no marker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub watchdog: bool,
}

/// How a run detected a mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutantFailureKind {
    /// A test assertion failed.
    Assertion,
    /// A test or the module load threw an error that is not an assertion.
    Error,
    /// The worker failed twice with the mutant and passed without it.
    Crash,
    /// A test or the run passed its time limit.
    Timeout,
}

impl MutantFailureKind {
    /// The kind of a `failure_kind` value of the companion protocol. An
    /// unknown value gives `None`.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "assertion" => Some(Self::Assertion),
            "error" => Some(Self::Error),
            "timeout" => Some(Self::Timeout),
            _ => None,
        }
    }
}

/// How tests reach the code of one mutant in the module graph. On a
/// `no_coverage` mutant, the class gives a static reason why no test covers
/// the mutant. On a `survived` static mutant, `tests` names the test files
/// that reference the export.
///
/// A mutant in the top-level statement that declares a value export gets the
/// class of that export. A mutant outside each such statement gets the class
/// of its file: `none-file` when no test loads the file, `mocked-only` when no
/// test loads the file and a mock explains an export of the file, and `none`
/// when a test loads the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutantTestReach {
    /// The reach class. The same open set as the test reach of `audit`.
    pub reach: TestReachClass,
    /// The export whose declaration holds the mutant. Absent for a mutant
    /// outside each value export declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_name: Option<String>,
    /// The test files that name the export, sorted. For `direct`, the test
    /// files whose references a test covers. For `mocked-only`, the test
    /// files whose references a mock removed. Absent for the other classes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    /// For `mocked-only`: the mocked modules on the reference paths, sorted.
    /// A mocked module can be a barrel in front of the file of the mutant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mocked_targets: Vec<String>,
}

/// The resume facts of a `--resume` run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationResumeOutput {
    /// The path of the outcome journal, relative to the project root. When
    /// the cache directory is outside the root, the path is absolute: the
    /// report has no other cache path, so no other rule applies. The file
    /// stays only when the run did not complete. A run with
    /// `completion.status: complete` removes it.
    pub journal: String,
    /// The mutants whose status came from the journal. They did not run.
    pub reused: usize,
    /// The journal results whose key does not match this run, because an
    /// input of the mutant changed. These results were not reused from the
    /// journal. The mutant ran again, or its status came from the result
    /// cache.
    pub rejected: usize,
    /// Why the run did not read a journal and started from the beginning,
    /// for example because no journal exists. Absent when the run read the
    /// journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The results of the mutants of one function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationFunctionResult {
    /// The root-relative path, with forward slashes.
    pub file: String,
    /// The function name. `null` for code outside each function, and for an
    /// anonymous function.
    pub name: Option<String>,
    /// The 1-based first line. `null` for code outside each function.
    pub line: Option<u32>,
    /// The 1-based last line. `null` for code outside each function.
    pub end_line: Option<u32>,
    /// The byte span of the function in the original file. Two functions
    /// can share the file, the name and the first line, for example two
    /// callbacks on one line. The span tells them apart: it equals the
    /// `function_span` of each mutant of the entry. Absent for code outside
    /// each function, and in a report that an older version wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<(u32, u32)>,
    /// True when an added line of the diff is in the function.
    pub in_diff: bool,
    /// The cyclomatic complexity, when the analysis measured the function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyclomatic: Option<u16>,
    /// The number of mutants for each status.
    pub counts: MutationStatusCounts,
    /// The mutation score of the function. `null` in the target-first mode
    /// of `--kill-matrix-for`.
    pub score: Option<f64>,
    /// The ids of the survived mutants, in rank order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub survived: Vec<String>,
}

/// The totals of a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationSummary {
    /// The number of mutants for each status.
    pub counts: MutationStatusCounts,
    /// The mutation score over the executed mutants, a fraction from 0 to 1:
    /// `(killed + timeout) / (killed + timeout + survived)`. `null` when no
    /// mutant ran to a tested result, and in the target-first mode of
    /// `--kill-matrix-for`, which has no survivors. `--min-score` and
    /// `mutation.minScore` compare this value in percent.
    pub score: Option<f64>,
    /// The share of mutants that a test reaches, a fraction from 0 to 1:
    /// `covered / (covered + no_coverage)` over the whole plan. `covered`
    /// counts each executed mutant with a covering test, each `pending`
    /// mutant that a passing dry-run test covers, and each `pruned` mutant
    /// with `prune_reason` `ignored-static` (the dry run proved reach). A
    /// `pending` mutant that no dry-run test covers is `no_coverage`, so a run
    /// that `--max-mutants` caps reports the coverage of the full run. Other
    /// `pruned` mutants and `equivalent` mutants never count. `null` when no
    /// mutant is covered or unreached. `--min-coverage` and
    /// `mutation.minCoverage` compare this value in percent.
    pub coverage: Option<f64>,
    /// The `pending` mutants that the `--mutants-per-line` limit left out of
    /// the plan. They are part of `counts.pending`.
    pub sampled_out: usize,
    /// The `pending` mutants that reached `--mutant-time-cap` with no kill.
    /// They are part of `counts.pending`.
    pub mutant_time_capped: usize,
    /// The `pending` mutants with the `pending_reason` `time-budget` or
    /// `interrupted`: a test killed each of them with an error, and no control
    /// run shows that the test passes without the mutant. They are part of
    /// `counts.pending`, so they are not in `score`. Absent when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unchecked_kills: usize,
    /// The `pending` mutants with the `pending_reason` `no-passing-test`. They
    /// are part of `counts.pending`, so they are not in `score`. Absent when
    /// zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub no_passing_test: usize,
    /// The `timeout` mutants with the `timeout_cause` `clock`. They are part
    /// of `counts.timeout` and count as detected in `score`. Host load can
    /// cause a clock timeout, so this count shows how much of the score
    /// depends on the wall clock. A report from a version before this field
    /// has no such field, so it reads as 0.
    #[serde(default)]
    pub clock_timeouts: usize,
    /// Kills from confirmed worker crashes. Saved reports store the failure
    /// kind on each mutant.
    #[serde(skip)]
    pub crashes: usize,
    /// The `killed` mutants whose `failure_kind` is `error`. They are part
    /// of `counts.killed` and of the score. A `cached` or `resumed` kill has
    /// no `failure_kind`, so it does not count here; a `carried` kill keeps
    /// the kind of the earlier report. Absent when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub killed_by_error: usize,
    /// The covered static mutants that `--ignore-static` or
    /// `mutation.ignoreStatic` skipped without running tests. They have status
    /// `pruned` with `prune_reason` `ignored-static`, are part of
    /// `counts.pruned`, stay out of `score`, and stay counted as covered in
    /// `coverage`. Absent when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ignored_static: usize,
}

impl MutationSummary {
    /// The totals, the score and the coverage of `results`. The
    /// `reverted-change` mutants stay out: the `reverted_changes` section of
    /// the report counts them.
    #[must_use]
    pub fn from_results(results: &[MutantResult]) -> Self {
        let mut counts = MutationStatusCounts::default();
        let (mut covered, mut uncovered) = (0usize, 0usize);
        let (mut sampled_out, mut mutant_time_capped) = (0usize, 0usize);
        let (mut unchecked_kills, mut no_passing_test) = (0usize, 0usize);
        let mut clock_timeouts = 0usize;
        let mut killed_by_error = 0usize;
        let mut crashes = 0usize;
        let mut ignored_static = 0usize;
        for result in results
            .iter()
            .filter(|result| !crate::mutation_revert::is_reverted_change(result))
        {
            counts.add_result(result);
            if result.status == MutantStatus::Timeout
                && result.timeout_cause == Some(MutantTimeoutCause::Clock)
            {
                clock_timeouts += 1;
            }
            if result.status == MutantStatus::Killed {
                match result.failure_kind {
                    Some(MutantFailureKind::Crash) => crashes += 1,
                    Some(MutantFailureKind::Error) => killed_by_error += 1,
                    _ => {}
                }
            }
            let is_ignored_static = result.status == MutantStatus::Pruned
                && result.prune_reason.as_deref() == Some(IGNORED_STATIC_REASON);
            if is_ignored_static {
                ignored_static += 1;
            }
            if result.status == MutantStatus::Pending {
                match result.pending_reason.as_deref() {
                    Some(SAMPLED_OUT_REASON) => sampled_out += 1,
                    Some(MUTANT_TIME_CAP_REASON) => mutant_time_capped += 1,
                    Some(TIME_BUDGET_REASON | INTERRUPTED_REASON) => unchecked_kills += 1,
                    Some(NO_PASSING_TEST_REASON) => no_passing_test += 1,
                    _ => {}
                }
            }
            match result.status {
                MutantStatus::NoCoverage => uncovered += 1,
                MutantStatus::Pending => covered += 1,
                MutantStatus::Pruned if is_ignored_static => covered += 1,
                MutantStatus::Killed
                | MutantStatus::Timeout
                | MutantStatus::Survived
                | MutantStatus::RuntimeError
                | MutantStatus::Flaky
                | MutantStatus::CompileError
                | MutantStatus::NotKilledByTarget
                    if !result.covering_tests.is_empty() || result.static_mutant =>
                {
                    covered += 1;
                }
                _ => {}
            }
        }
        Self {
            counts,
            score: counts.score(),
            coverage: ratio(covered, covered + uncovered),
            sampled_out,
            mutant_time_capped,
            unchecked_kills,
            no_passing_test,
            clock_timeouts,
            crashes,
            killed_by_error,
            ignored_static,
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "mutant counts are far below 2^52"
)]
fn ratio(part: usize, whole: usize) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64)
}

/// A test or a test file that failed with no active mutant. Its tests do not
/// decide a mutant status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationBaselineFailure {
    /// The test file, root-relative. `null` for an error outside each test
    /// file.
    pub file: Option<String>,
    /// The test id, for a failed test.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_id: Option<String>,
    /// The error message. For an error outside a test, the error. For a test
    /// that failed in the first dry run, the first error of the test. For a
    /// test that failed in a control run or in the dry run of a restarted
    /// companion, the reason, then `: ` and the first error of the test. A
    /// test error has its name and message on the first line and the stack
    /// frames of the project after it. Absent for a test of the first dry
    /// run when the companion sent no error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The mutants that ran without this test, because the test did not pass
    /// in a restarted companion: in its dry run, or in the control run of a
    /// test that it took from the first dry run. Each of them ran with its
    /// other covering tests. Absent for a failure of the first dry run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutant_ids: Vec<String>,
}

/// A selected file that the plan did not instrument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationSkippedFile {
    /// The root-relative path, with forward slashes.
    pub path: String,
    /// Why the plan skipped the file, kebab-case.
    pub reason: String,
}

/// A path of a `paths` scope that selects no file, with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationUnmatchedPath {
    /// The path relative to the project root, with forward slashes. The
    /// entry at the same index of `unmatched_paths` holds the path as given,
    /// so match the two fields by index, not by value.
    pub path: String,
    /// Why the path selects no file, kebab-case: `not-found` (the path does
    /// not exist), `ignored` (the `ignorePatterns` of the config or a built-in
    /// ignore exclude the path or a file under it), `mutation-ignored` (the
    /// `mutation.ignore` globs of the config exclude the path or a file under
    /// it) or `no-source-file` (the path holds only test code, declaration
    /// files or files outside the module graph).
    pub reason: String,
}

/// The git worktree check of a run: a run refuses a dirty worktree unless
/// `--allow-dirty` is set, and it compares the worktree after the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationWorktreeCheck {
    /// False when the root is not in a git worktree, so no check ran.
    pub checked: bool,
    /// True when the caller allowed a dirty worktree.
    pub allow_dirty: bool,
    /// The paths that were dirty before the run, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirty_at_start: Vec<String>,
    /// The paths that the run changed, sorted. A non-empty list is an error.
    pub changed_paths: Vec<String>,
}

/// An error of a run that did not stop the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRunFinding {
    /// A stable kebab-case code: `cache-write-failed`,
    /// `duplicate-test-ids`, `journal-write-failed`,
    /// `reach-selection-violation`, `runtime-error`, `skipped-tests`,
    /// `static-map-miss`, `test-files-not-discovered`,
    /// `typecheck-before-tests-failed`, `typecheck-failed`,
    /// `unproven-kill`, `unreliable-baseline`, `worktree-changed` or
    /// `worktree-check-failed`.
    pub code: String,
    /// A description.
    pub message: String,
    /// The mutant of the finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutant_id: Option<String>,
    /// The last part of the companion stderr.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

#[path = "mutation_timings.rs"]
mod mutation_timings;
pub use mutation_timings::{MutationTimings, MutationTypecheckSkip};

/// Why the type check did not check a survivor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationTypecheckSkipReason {
    /// No TypeScript project includes the file.
    NoProject,
    /// The checker does not check the file: a `// @ts-nocheck` comment, or a
    /// JavaScript file without `checkJs`.
    NotTypeChecked,
    /// The file changed after the plan.
    SourceChanged,
    /// The file does not exist.
    FileMissing,
    /// The checker cannot read the file type: a Vue, Svelte or Astro
    /// component file.
    UnsupportedFile,
}

/// The type check of the mutants (`--typecheck`).
///
/// The counts of the check after the tests and of the check before the tests
/// (`--typecheck=all`) are separate: no mutant is in both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTypecheckOutput {
    /// True when the type check gave a result for each survivor that it
    /// received. False when the companion failed; the survivors then keep
    /// the status `survived`.
    pub completed: bool,
    /// The survivors that the type check received after their tests. A
    /// survivor with a result from before its tests is not in it.
    pub survivors: usize,
    /// The survivors that the checker checked.
    pub checked: usize,
    /// The checked survivors that do not type-check. They have the status
    /// `compile_error`.
    pub compile_errors: usize,
    /// The mutants of the final report that have the `type-non-nullish`
    /// hint. They keep the status `survived`. A verdict that makes a mutant
    /// `equivalent` removes its hint and lowers this count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hinted: usize,
    /// The survivors that the checker did not check, by reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<MutationTypecheckSkip>,
    /// Which mutants the run type-checks: `survivors` or `all`. Never `off`,
    /// because a run without the type check has no `typecheck` object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<TypecheckMode>,
    /// The mutants that the checker checked before their tests. Present only
    /// in the `all` mode, as are the next three fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prechecked: Option<usize>,
    /// The `prechecked` mutants that do not type-check. They have the status
    /// `compile_error` and ran no test.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compile_errors_before_tests: Option<usize>,
    /// The mutants without a result from before their tests: the checker
    /// cannot check the file, the check failed, or the time budget ended.
    /// They ran their tests, and the survivors among them got the check after
    /// the tests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked_before_tests: Option<usize>,
    /// The wall time of the check before the tests, in milliseconds. It is
    /// part of `timings.typecheck_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck_ms: Option<u64>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip predicate signature"
)]
const fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// The quality of observed test-to-mutant evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationKillMatrixStatus {
    /// Each eligible test has a terminal result for each covered mutant.
    Complete,
    /// At least one result is missing or inconclusive.
    Incomplete,
    /// The run did not request a kill matrix.
    Unavailable,
}

/// The quality of the evidence of one `--kill-matrix-for` target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationKillMatrixTargetStatus {
    /// Each test of the target has complete evidence for each covered mutant.
    Complete,
    /// The run or at least one covered mutant has incomplete evidence.
    Incomplete,
}

/// The observed mutant kills of one eligible test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTestKillRow {
    /// The runner test id.
    pub test_id: String,
    /// The root-relative test file.
    pub file: String,
    /// The observed killed mutant ids, sorted.
    pub kills: Vec<String>,
    /// The mutant ids that no other eligible test kills, sorted.
    pub unique_kills: Vec<String>,
    /// The tests whose kill sets contain this full kill set, sorted. The
    /// full matrix leaves out the duplicate test ids of the dry run, whose
    /// kills can belong to a twin test.
    pub subsuming_tests: Vec<String>,
    /// Conservative evidence notes, sorted.
    pub notes: Vec<String>,
    /// The kills that other target tests also detect and no non-target test
    /// detects, sorted by mutant id. Only `--kill-matrix-for` sets this
    /// field. The test stays redundant only while one of `targets` for each
    /// entry stays in the suite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_only_kills: Option<Vec<MutationTargetOnlyKill>>,
}

/// A kill of a target test that only other target tests share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTargetOnlyKill {
    /// The killed mutant.
    pub mutant_id: String,
    /// The other target tests that also kill the mutant, sorted.
    pub targets: Vec<String>,
}

/// One `--kill-matrix-for` target and the dry-run tests that it selects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationKillMatrixTarget {
    /// The target as the caller gave it, after path normalization: a test
    /// file or a runner test id.
    pub target: String,
    /// The dry-run test ids that the target selects, sorted.
    pub test_ids: Vec<String>,
    /// Whether the evidence of this target supports candidate analysis:
    /// `complete` or `incomplete`. Only the tests of a complete target can
    /// be candidates.
    pub status: MutationKillMatrixTargetStatus,
    /// Why the evidence of this target is incomplete, sorted.
    /// `baseline-failure` means that a test failed with no active mutant, and
    /// that the failure can affect this target: the failing test is a test
    /// of the target or is in a test file of the target, or it covers, kills,
    /// or ran without a mutant that a test of the target covers or kills.
    /// `partial-mutation-run` means that the run is partial. When baseline
    /// failures are the only cause of a partial run, only the targets with
    /// `baseline-failure` get it. Each other cause applies to each target,
    /// and so does `missing-test-file-metadata`.
    /// `incomplete-mutant-results` means that a test of this target covers a
    /// mutant with incomplete evidence. `unmatched-target` means that the
    /// target selects no test. With it, `not-a-test-file` means that the
    /// runner does not list the file of the target as a test file, and
    /// `no-planned-code` means that the file reaches no planned code, so
    /// the dry run does not run it. A run stops only when no target selects
    /// a test.
    pub reasons: Vec<String>,
    /// The baseline failures that give this target `baseline-failure`,
    /// sorted: the test id, or the test file for an error outside a test.
    /// Never serialized: the human output names them, and the JSON consumer
    /// reads `baseline_failures` of the report.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub baseline_failures: Vec<String>,
}

/// Redundancy signals over the observed mutants. Candidates need review.
/// Removing candidates together can remove all tests for a mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationKillMatrix {
    /// Whether the matrix supports candidate analysis.
    pub status: MutationKillMatrixStatus,
    /// Why evidence is unavailable or incomplete, sorted.
    pub reasons: Vec<String>,
    /// Each eligible test with observed coverage, sorted by test id.
    pub tests: Vec<MutationTestKillRow>,
    /// Tests with nonempty kills and no unique kills, sorted by test id.
    /// In target mode, only the tests of complete targets. The full matrix
    /// leaves out the duplicate test ids of the dry run.
    pub candidates: Vec<String>,
    /// Tests with coverage and no observed kills, sorted by test id. The full
    /// matrix leaves out the duplicate test ids of the dry run.
    pub coverage_without_kills: Vec<String>,
    /// The `--kill-matrix-for` targets, in the given order. Absent outside
    /// target mode. In target mode, `tests` has only target tests, and
    /// `subsuming_tests` is empty, because bail hides the other killers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<MutationKillMatrixTarget>>,
    /// How the `--kill-matrix-for` run selected the tests of each mutant.
    /// Absent outside target mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_mode: Option<MutationKillMatrixTargetMode>,
}

/// How a `--kill-matrix-for` run selects the tests of each mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationKillMatrixTargetMode {
    /// The target tests run first. A mutant that no target kills is
    /// `not_killed_by_target` and runs no other test. After a target kill,
    /// the other covering tests run until the first kill.
    TargetFirst,
    /// Each mutant runs its target tests and then its other covering tests,
    /// and each survivor gets a retry (`--kill-matrix-full`).
    Full,
}

impl MutationReport {
    /// Removes the scores of a target-first `--kill-matrix-for` run. That
    /// mode runs no other test after the target tests pass, so no mutant is
    /// `survived`, and a score would always be 100%.
    pub fn withhold_target_first_scores(&mut self) {
        if self.kill_matrix.target_mode != Some(MutationKillMatrixTargetMode::TargetFirst) {
            return;
        }
        self.summary.score = None;
        for function in &mut self.functions {
            function.score = None;
        }
    }
}

impl Default for MutationKillMatrix {
    fn default() -> Self {
        Self {
            status: MutationKillMatrixStatus::Unavailable,
            reasons: vec!["kill-matrix-disabled".to_owned()],
            tests: Vec::new(),
            candidates: Vec::new(),
            coverage_without_kills: Vec::new(),
            targets: None,
            target_mode: None,
        }
    }
}

/// The retry scope of a run that confirmed survivors with a narrow set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationRetryScopeOutput {
    /// Each survivor ran again with the tests of its first run only.
    Covering,
}

/// Test reach observed during a dry run of all listed test files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationReachAudit {
    /// The test files in the dry run, sorted by project-relative path.
    pub test_files: Vec<String>,
    /// Paths absent from the static map, sorted by test file and source file.
    pub unplanned_edges: Vec<MutationUnplannedEdge>,
}

/// A test file that hit mutants outside its static reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationUnplannedEdge {
    /// The project-relative test file path.
    pub test_file: String,
    /// The project-relative source file path.
    pub file: String,
    /// The distinct mutant IDs that the test file hit, sorted by ID.
    pub mutants: Vec<String>,
}

/// The envelope of `fallow mutation`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationReport {
    /// The version of the mutant IDs in this document.
    pub id_epoch: u32,
    /// Independent schema version.
    pub schema_version: MutationSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// The total wall time.
    pub elapsed_ms: ElapsedMs,
    /// Whether the result is conclusive.
    pub completion: MutationCompletion,
    /// The observed kill matrix and candidate review signals.
    pub kill_matrix: MutationKillMatrix,
    /// The mutated code.
    pub scope: MutationScopeOutput,
    /// The runner. Absent when no companion started, for example when no
    /// test file reaches a mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<MutationRunnerOutput>,
    /// Test paths outside the static map. Present only with `--reach-audit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_audit: Option<MutationReachAudit>,
    /// The result cache. Absent with `--no-cache`, and when no companion
    /// started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<MutationCacheOutput>,
    /// The resume facts. Absent without `--resume`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<MutationResumeOutput>,
    /// The tests of the retry that confirmed each survivor. Present only for
    /// `covering`: each survivor ran again with the tests of its first run
    /// only, which is weaker evidence than the default retry with each test
    /// of its files. Absent means `file`, also in a report of an older
    /// version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_scope: Option<MutationRetryScopeOutput>,
    /// The totals. The `reverted-change` mutants stay out of the totals and
    /// the score; `reverted_changes` counts them.
    pub summary: MutationSummary,
    /// Each mutant, ranked mutants first.
    pub mutants: Vec<MutantResult>,
    /// The results per enclosing function, by file and line.
    pub functions: Vec<MutationFunctionResult>,
    /// True when Fallow found no test files. When the project has tests, set
    /// `mutation.runner`, or name the test files in a `package.json` script.
    pub no_test_files: bool,
    /// The tests and test files that failed with no active mutant.
    pub baseline_failures: Vec<MutationBaselineFailure>,
    /// The selected files that the plan did not instrument.
    pub skipped_files: Vec<MutationSkippedFile>,
    /// The paths of a `paths` scope that select no file.
    pub unmatched_paths: Vec<String>,
    /// The reason for each entry of `unmatched_paths`, at the same index.
    /// Each path is relative to the project root. Absent when
    /// `unmatched_paths` is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmatched_path_reasons: Vec<MutationUnmatchedPath>,
    /// The instrumented files that the runner never loaded.
    pub unloaded_paths: Vec<String>,
    /// The git worktree check.
    pub worktree: MutationWorktreeCheck,
    /// The errors that did not stop the run.
    pub errors: Vec<MutationRunFinding>,
    /// The wall time of each phase.
    pub timings: MutationTimings,
    /// The mutated files with their SHA-256 digest at plan time, sorted by
    /// path. `fallow mutation inspect` compares the digest with the current
    /// file.
    pub files: Vec<MutationPlanFile>,
    /// The join with a verdict document. Absent when the run read no verdict
    /// document (`--verdicts` not set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdicts: Option<MutationVerdictJoin>,
    /// The type check of the mutants. Absent when the run did not check
    /// them (`--typecheck` not set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typecheck: Option<MutationTypecheckOutput>,
    /// The result of each rechecked mutant against its status in the earlier
    /// report. Absent outside `--recheck`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck: Option<MutationRecheck>,
    /// The mutants whose result differs from a saved report. Absent outside
    /// `--compare`, and absent when this run is not complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<MutationCompare>,
    /// The verdicts of the configured mutation gates (`mutation-min-score`,
    /// `mutation-min-coverage` and `mutation-regression`). `mutation-regression`
    /// needs `--compare` with `--fail-on-regression`. A minimum applies from
    /// `--min-score` / `mutation.minScore` or `--min-coverage` /
    /// `mutation.minCoverage` when the run is not a recheck. The exit code of
    /// the run reads these entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_outcomes: Option<GateOutcomes>,
    /// The argument recording of the dry run. Present only with
    /// `--record-args`. It holds counts and reasons, never argument values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<MutationRecordingOutput>,
    /// The results of the opt-in `reverted-change` operator. Present only
    /// when the run selects that operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverted_changes: Option<crate::mutation_revert::MutationRevertedChanges>,
    /// The observe pass of `--survivor-causes`. Present only with that
    /// flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survivor_causes: Option<MutationSurvivorCausesOutput>,
    /// The authored mutants of `--mutants`. They do not count in `summary`,
    /// `functions` or `mutants`. Absent without `--mutants`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<crate::mutation_authored::MutationAuthoredOutput>,
    /// The id of the outcome journal that this run wrote. A caller passes the
    /// report to the journal removal, which removes only this journal. It is
    /// not part of the JSON report.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub journal_run_id: Option<String>,
}

/// How one mutant of a compare differs from the saved report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationCompareChange {
    /// The saved report detects the mutant (`killed` or `timeout`), and this
    /// run does not (`survived` or `no_coverage`). The tests lost the
    /// detection of the mutant.
    Regressed,
    /// The mutant is `flaky` in one of the two runs, so the comparison of
    /// this mutant proves nothing.
    Inconclusive,
    /// Only this run has the mutant id.
    Added,
    /// Only the saved report has the mutant id.
    Removed,
}

/// One mutant of a compare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCompareMutant {
    /// The id of the mutant.
    pub mutant_id: String,
    /// The project-root-relative path of the mutated file.
    pub file: String,
    /// The 1-based line of the mutant.
    pub line: u32,
    /// How the mutant differs from the saved report.
    pub change: MutationCompareChange,
    /// The status in the saved report. Absent for an `added` mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_status: Option<MutantStatus>,
    /// The status in this run. Absent for a `removed` mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<MutantStatus>,
    /// The tests that killed the mutant in the saved report, sorted: its
    /// `killing_tests`, else its `killed_by`. Empty when the saved report
    /// names no killing test.
    pub previous_killing_tests: Vec<String>,
}

/// The compare facts of a `--compare` run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCompare {
    /// The SHA-256 digest of the saved report.
    pub report_sha256: String,
    /// The number of mutant ids in both runs.
    pub compared: usize,
    /// The number of mutants for each change.
    pub regressed: usize,
    /// See `regressed`.
    pub inconclusive: usize,
    /// See `regressed`.
    pub added: usize,
    /// See `regressed`.
    pub removed: usize,
    /// Each mutant with a change, sorted by file, line and mutant id. A
    /// mutant in both runs without a change is not in the list.
    pub mutants: Vec<MutationCompareMutant>,
    /// The verdict of `--fail-on-regression`. Absent without that option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<crate::MutationCompareGate>,
}

/// What a recheck shows for one mutant of the earlier report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationRecheckOutcome {
    /// A test now fails on the mutant (`killed` or `timeout`).
    Killed,
    /// Each covering test still passes on the mutant.
    Survived,
    /// No test reaches the mutant.
    NoCoverage,
    /// A test of the run fails on the original code, so the run proves no
    /// survivor. Fix that test first.
    TestsFailOnOriginal,
    /// The mutant has no final result, for example `runtime_error`, `flaky`
    /// or `pending`. `status` gives the reason.
    Unsettled,
}

/// One rechecked mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRecheckMutant {
    /// The id of the mutant.
    pub mutant_id: String,
    /// The project-root-relative path of the mutated file.
    pub file: String,
    /// The 1-based line of the mutant.
    pub line: u32,
    /// The status in the earlier report.
    pub previous_status: MutantStatus,
    /// The status in this run.
    pub status: MutantStatus,
    /// What the recheck shows.
    pub outcome: MutationRecheckOutcome,
    /// The `id` of an authored mutant. Absent for an operator mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored_id: Option<String>,
}

/// The recheck facts of a `--recheck` run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRecheck {
    /// The SHA-256 digest of the earlier report.
    pub report_sha256: String,
    /// The number of mutants for each outcome.
    pub killed: usize,
    /// See `killed`.
    pub survived: usize,
    /// See `killed`.
    pub no_coverage: usize,
    /// See `killed`.
    pub tests_fail_on_original: usize,
    /// See `killed`.
    pub unsettled: usize,
    /// The rechecked mutants, sorted by file, line and mutant id.
    pub mutants: Vec<MutationRecheckMutant>,
    /// The mutants of the report that keep their result from the earlier
    /// report (`carried`), because the recheck did not select them. The
    /// summary counts them. The recheck does not run them again, so a test
    /// that became weaker does not change their result.
    #[serde(default)]
    pub carried: usize,
    /// The files of the earlier report outside this run whose earlier
    /// results do not apply, sorted: the source changed after the report,
    /// the test file of a killing test is gone, or the report has no digest
    /// or no readable entry for the file. The report leaves out their
    /// mutants. Run `fallow mutation` on them for new
    /// results.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_files: Vec<String>,
}

/// Version singleton for a mutation verdict document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationVerdictSchemaVersion {
    /// Initial independent contract.
    #[serde(rename = "1")]
    V1,
}

/// The judgment of a mutation verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationVerdictKind {
    /// The mutant behaves the same as the original code, so no test can kill
    /// it. It gets the status `equivalent` and leaves the score.
    Equivalent,
}

/// One reviewed mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationVerdict {
    /// The `mutant_id` from the report with the same `id_epoch`.
    pub review_key: String,
    /// The judgment.
    pub verdict: MutationVerdictKind,
    /// A short reason, for human review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A versioned verdict document, authored by a person or an agent, for
/// `fallow mutation --verdicts <file>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationVerdictInput {
    /// The ID epoch of the report that supplied the review keys. Absent means epoch 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_epoch: Option<u32>,
    /// Independent verdict document schema version.
    pub schema_version: MutationVerdictSchemaVersion,
    /// The verdicts. Each `review_key` occurs one time.
    pub verdicts: Vec<MutationVerdict>,
}

/// The result of the join of a run with a verdict document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerdictJoin {
    /// The SHA-256 digest of the verdict document, lowercase hex.
    pub verdicts_sha256: String,
    /// The mutants that got the status `equivalent`, sorted.
    pub applied: Vec<String>,
    /// The verdicts that a test contradicts, sorted: the mutant was killed or
    /// timed out, so it is not equivalent. The status stays.
    pub contradicted: Vec<String>,
    /// The verdicts for mutants with no tested result (`pending`,
    /// `runtime_error` or `pruned`), sorted. The status stays.
    pub deferred: Vec<String>,
    /// The verdicts that match no mutant of this run, sorted. A verdict
    /// document can hold keys for code outside the scope of the run, and an
    /// edit of a function gives its mutants new keys.
    pub unmatched: Vec<String>,
}

/// The status of a mutant in a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationPlanDisposition {
    /// A run executes the mutant.
    Planned,
    /// The mutant is after the mutant limit. The plan limit comes before
    /// the coverage is known: a run executes a pending mutant in the place
    /// of a planned mutant that no test covers.
    Pending,
    /// No test file reaches the file of the mutant.
    NoCoverage,
    /// A static rule removes the mutant.
    Pruned,
}

/// One mutant of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationPlanMutant {
    /// The mutant and its position.
    #[serde(flatten)]
    pub location: MutantLocation,
    /// The status in the plan.
    pub disposition: MutationPlanDisposition,
    /// The static rule of a `pruned` mutant, kebab-case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune_reason: Option<String>,
    /// Why a `pending` mutant did not run, kebab-case. Only `sampled-out` has
    /// a reason: the `--mutants-per-line` limit left the mutant out of the
    /// plan. A mutant that the mutant limit or the time budget left out has
    /// no reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_reason: Option<String>,
    /// How tests reach the code of the mutant in the module graph. Only a
    /// `no_coverage` mutant has this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_reach: Option<MutantTestReach>,
}

/// One instrumented file of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationPlanFile {
    /// The root-relative path, with forward slashes.
    pub path: String,
    /// The SHA-256 digest of the file, lowercase hex.
    pub source_sha256: String,
    /// The test files that reach the file in the module graph, sorted.
    pub static_test_files: Vec<String>,
}

/// The totals of a plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationPlanCountsOutput {
    /// Each mutant.
    pub total: usize,
    /// Planned mutants.
    pub planned: usize,
    /// Mutants after the mutant limit, and the sampled-out mutants.
    pub pending: usize,
    /// The `pending` mutants that the `--mutants-per-line` limit left out.
    pub sampled_out: usize,
    /// Mutants that no test file reaches.
    pub no_coverage: usize,
    /// Mutants in unused files.
    pub pruned_dead_code: usize,
    /// Mutants in generated files.
    pub pruned_generated: usize,
    /// Mutants near a file system, process, network or database sink.
    pub pruned_side_effect_sink: usize,
    /// Mutants in framework config exports.
    pub pruned_framework_config: usize,
    /// Mutants in files that only tool config files reach. Absent when 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pruned_build_tool_only: usize,
    /// The equivalent mutants of `skipped` for each reason. They are not in
    /// `total`. Present only with `--skipped`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_by_reason: Option<MutationSkippedByReason>,
}

/// The envelope of `fallow mutation --plan`. It runs no user code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationPlanOutput {
    /// The version of the mutant IDs in this document.
    pub id_epoch: u32,
    /// Independent schema version.
    pub schema_version: MutationPlanSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// The total wall time.
    pub elapsed_ms: ElapsedMs,
    /// The mutated code.
    pub scope: MutationScopeOutput,
    /// The totals.
    pub counts: MutationPlanCountsOutput,
    /// Each mutant, ranked mutants first.
    pub mutants: Vec<MutationPlanMutant>,
    /// The mutants that a syntactic rule proves equivalent, by file and
    /// position. The plan and a run leave them out. Present only with
    /// `--skipped`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Vec<MutationPlanSkipped>>,
    /// The instrumented files.
    pub files: Vec<MutationPlanFile>,
    /// The union of the static test files, sorted.
    pub test_files: Vec<String>,
    /// True when Fallow found no test files. When the project has tests, set
    /// `mutation.runner`, or name the test files in a `package.json` script.
    pub no_test_files: bool,
    /// True when the plan applied the `framework-config` and
    /// `build-tool-only` prune rules.
    pub framework_config_checked: bool,
    /// The selected files that the plan did not instrument.
    pub skipped_files: Vec<MutationSkippedFile>,
    /// The paths of a `paths` scope that select no file.
    pub unmatched_paths: Vec<String>,
    /// The reason for each entry of `unmatched_paths`, at the same index.
    /// Each path is relative to the project root. Absent when
    /// `unmatched_paths` is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmatched_path_reasons: Vec<MutationUnmatchedPath>,
    /// The selected test runner and the verdict on its installed version.
    pub runner: MutationPlanRunner,
}

crate::wire::report_version!(MutationInspectSchemaVersion);

/// Whether the saved report still describes the current file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationInspectStatus {
    /// The file has the digest of the report, and the mutant is reproduced.
    Fresh,
    /// The file changed, is missing, or no longer gives the mutant. The
    /// packet then has no code.
    Stale,
}

/// Why an inspect packet is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationStaleReason {
    /// The saved IDs use different rules from this build.
    IdEpochMismatch,
    /// The file does not exist or cannot be read.
    FileMissing,
    /// The report has no digest for the file.
    NoDigest,
    /// The SHA-256 digest of the file differs from the report.
    SourceChanged,
    /// The file has the digest of the report, but the instrumentation does
    /// not give the mutant.
    MutantNotReproduced,
    /// The report holds no text of an authored edit, and the command got no
    /// authored mutants document (`--mutants`) with the entry.
    PatchMissing,
    /// The entry of the authored mutants document is not the patch of the
    /// report: its `patch_sha256` differs.
    PatchChanged,
}

/// The code of one mutant, from the current file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationInspectCode {
    /// The original text of the span.
    pub original: String,
    /// The text that replaces the span.
    pub replacement: String,
    /// The source lines that contain the span, before the mutation.
    pub original_lines: String,
    /// The same lines with the replacement applied.
    pub mutated_lines: String,
}

/// The envelope of `fallow mutation inspect`. It runs no user code, except
/// with `--replay`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationInspectOutput {
    /// The version of the mutant IDs in this document.
    pub id_epoch: u32,
    /// Independent schema version.
    pub schema_version: MutationInspectSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// Whether the report still describes the current file.
    pub status: MutationInspectStatus,
    /// Why the packet is stale. Absent for a fresh packet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<MutationStaleReason>,
    /// The mutant and its position, from the report.
    #[serde(flatten)]
    pub location: MutantLocation,
    /// The status of the mutant in the report. Absent for a plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_status: Option<MutantStatus>,
    /// The SHA-256 digest of the file in the report.
    pub report_sha256: Option<String>,
    /// The SHA-256 digest of the current file. `null` when the file is
    /// missing, resolves outside the project root, is not a regular file,
    /// or is too large to read.
    pub current_sha256: Option<String>,
    /// The original and mutated code. `null` for a stale packet.
    pub code: Option<MutationInspectCode>,
    /// The tests that reached the mutant in the dry run, sorted.
    pub covering_tests: Vec<String>,
    /// The test files that reach the file in the module graph, sorted.
    pub static_test_files: Vec<String>,
    /// The test that killed the mutant in the run of the report.
    pub killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count. Empty
    /// outside `--kill-matrix`; `killed_by` keeps the first killer.
    pub killing_tests: Vec<String>,
    /// True only for exact requested membership with terminal pass or fail results.
    pub kill_matrix_complete: bool,
    /// The test reach of the mutant in the report. Present only when the
    /// report has it: on a `no_coverage` mutant, and on a `survived` static
    /// mutant in a value export declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_reach: Option<MutantTestReach>,
    /// The replay of the mutant. Present only with `--replay`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<MutationReplayOutput>,
    /// The entry of an authored mutant. Absent for an operator mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<crate::MutationAuthoredRef>,
}

/// Serialize a mutation report with its root discriminator.
///
/// # Errors
///
/// Returns a serde error when the envelope cannot be converted to JSON.
pub fn serialize_mutation_json_output(
    output: MutationReport,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation")
}

/// Serialize a mutation plan with its root discriminator.
///
/// # Errors
///
/// Returns a serde error when the envelope cannot be converted to JSON.
pub fn serialize_mutation_plan_json_output(
    output: MutationPlanOutput,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation-plan")
}

/// Serialize a mutation inspect packet with its root discriminator.
///
/// # Errors
///
/// Returns a serde error when the envelope cannot be converted to JSON.
pub fn serialize_mutation_inspect_json_output(
    output: MutationInspectOutput,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation-inspect")
}

#[cfg(test)]
#[path = "mutation_tests.rs"]
mod tests;
