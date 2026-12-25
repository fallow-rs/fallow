//! Builds the public mutation envelopes from the plan and the schedule.

use crate::mutation::scheduler::MutantOutcomeFlags;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use fallow_engine::module_graph::ExportTestReach;
use fallow_engine::mutation::{MutantDisposition, MutationPlan, PlannedMutant, PruneReason};
use fallow_output::GateName;
use fallow_output::{
    INTERRUPTED_REASON, MUTANT_TIME_CAP_REASON, MutantEquivalenceHint, MutantLocation,
    MutantResult, MutantStatus, MutantTestReach, MutationBaselineFailure, MutationCompletion,
    MutationFunctionResult, MutationGateMeasurements, MutationIncompleteReason,
    MutationKillMatrixTargetMode, MutationPlanCountsOutput, MutationPlanDisposition,
    MutationPlanFile, MutationPlanMutant, MutationReport, MutationRunFinding, MutationSkippedFile,
    MutationStatusCounts, NO_PASSING_TEST_REASON, SAMPLED_OUT_REASON, SKIPPED_TESTS_CODE,
    TIME_BUDGET_REASON, TestReachClass, UNPROVEN_KILL_CODE, UNRELIABLE_BASELINE_CODE,
};
use fallow_types::envelope::ToolVersion;
use rustc_hash::FxHashSet;

use super::scheduler::{PendingCause, ScheduleOutcome};
use crate::ProgrammaticError;

/// Adds a digest for each mutated file that the run report does not list.
///
/// The plan lists only the files that it instruments, so a file with only
/// `no_coverage` mutants has no digest, and `inspect` could not show its
/// mutants. The run refuses a dirty worktree and reports each path that
/// changed during the run, so the current file is the planned file. A file
/// that changed during the run gets no digest.
pub fn complete_file_digests(report: &mut MutationReport, root: &std::path::Path) {
    let known: rustc_hash::FxHashSet<String> =
        report.files.iter().map(|file| file.path.clone()).collect();
    let missing: std::collections::BTreeSet<&str> = report
        .mutants
        .iter()
        .map(|mutant| mutant.location.file.as_str())
        .filter(|file| {
            !known.contains(*file)
                && !report
                    .worktree
                    .changed_paths
                    .iter()
                    .any(|path| path == file)
        })
        .collect();
    let added: Vec<fallow_output::MutationPlanFile> = missing
        .into_iter()
        .filter_map(|file| {
            let bytes = fallow_io::read_guard::read_bytes_inside(
                root,
                std::path::Path::new(file),
                fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
            )
            .ok()?;
            Some(fallow_output::MutationPlanFile {
                path: file.to_owned(),
                source_sha256: super::authored::sha256_hex(&bytes),
                static_test_files: Vec::new(),
            })
        })
        .collect();
    report.files.extend(added);
    report.files.sort_by(|a, b| a.path.cmp(&b.path));
}

/// The kebab-case name of a serde enum value.
pub fn kebab<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn tool_version() -> ToolVersion {
    ToolVersion(env!("CARGO_PKG_VERSION").to_owned())
}

fn location(mutant: &PlannedMutant) -> MutantLocation {
    MutantLocation {
        mutant_id: mutant.mutant.id.as_str().to_owned(),
        file: mutant.file.clone(),
        line: mutant.mutant.line,
        column: mutant.mutant.column + 1,
        span: mutant.mutant.span,
        operator: mutant.mutant.operator.as_str().to_owned(),
        function: mutant
            .function
            .as_ref()
            .and_then(|function| function.name.clone()),
        function_line: mutant.function.as_ref().map(|function| function.line),
        function_span: mutant.function.as_ref().map(|function| function.span),
        rank: mutant.rank,
        change: Some(fallow_output::MutantChange {
            from: mutant.mutant.change.from.to_owned(),
            to: mutant.mutant.change.to.to_owned(),
        }),
        in_logger_call: mutant.mutant.in_logger_call,
    }
}

/// The prune reason of a mutant that no `--kill-matrix-for` target covers.
pub const NO_TARGET_COVERAGE: &str = "no-target-coverage";

fn prune_reason(mutant: &PlannedMutant) -> Option<String> {
    match mutant.disposition {
        MutantDisposition::Pruned(reason) => Some(kebab::<PruneReason>(&reason)),
        _ => None,
    }
}

/// Why a `pending` plan mutant did not run, when a reason exists.
fn pending_reason(mutant: &PlannedMutant) -> Option<String> {
    (mutant.disposition == MutantDisposition::SampledOut).then(|| SAMPLED_OUT_REASON.to_owned())
}

/// The public test reach of a plan mutant.
fn test_reach(mutant: &PlannedMutant) -> Option<MutantTestReach> {
    let reach = mutant.test_reach.as_ref()?;
    Some(MutantTestReach {
        reach: match reach.reach {
            ExportTestReach::Direct => TestReachClass::Direct,
            ExportTestReach::Transitive => TestReachClass::Transitive,
            ExportTestReach::MockedOnly => TestReachClass::MockedOnly,
            ExportTestReach::None => TestReachClass::None,
            ExportTestReach::NoneFile => TestReachClass::NoneFile,
        },
        export_name: reach.export_name.clone(),
        tests: reach.tests.clone(),
        mocked_targets: reach.mocked_targets.clone(),
    })
}

/// The skipped files of a plan.
pub fn skipped_files(plan: &MutationPlan) -> Vec<MutationSkippedFile> {
    plan.skipped_files
        .iter()
        .map(|file| MutationSkippedFile {
            path: file.path.clone(),
            reason: kebab(&file.reason),
        })
        .collect()
}

/// The paths of a `paths` scope that select no file.
pub fn unmatched_paths(plan: &MutationPlan) -> Vec<String> {
    plan.unmatched_paths
        .iter()
        .map(|entry| entry.path.clone())
        .collect()
}

/// The plan mutants as public plan entries.
pub fn plan_mutants(plan: &MutationPlan) -> Vec<MutationPlanMutant> {
    plan.mutants
        .iter()
        .map(|mutant| MutationPlanMutant {
            location: location(mutant),
            disposition: match mutant.disposition {
                MutantDisposition::Planned => MutationPlanDisposition::Planned,
                MutantDisposition::Pending | MutantDisposition::SampledOut => {
                    MutationPlanDisposition::Pending
                }
                MutantDisposition::NoCoverage => MutationPlanDisposition::NoCoverage,
                MutantDisposition::Pruned(_) => MutationPlanDisposition::Pruned,
            },
            prune_reason: prune_reason(mutant),
            pending_reason: pending_reason(mutant),
            test_reach: (mutant.disposition == MutantDisposition::NoCoverage)
                .then(|| test_reach(mutant))
                .flatten(),
        })
        .collect()
}

/// The plan totals.
pub const fn plan_counts(plan: &MutationPlan) -> MutationPlanCountsOutput {
    MutationPlanCountsOutput {
        total: plan.counts.total,
        planned: plan.counts.planned,
        pending: plan.counts.pending + plan.counts.sampled_out,
        sampled_out: plan.counts.sampled_out,
        no_coverage: plan.counts.no_coverage,
        pruned_dead_code: plan.counts.pruned.dead_code,
        pruned_generated: plan.counts.pruned.generated,
        pruned_side_effect_sink: plan.counts.pruned.side_effect_sink,
        pruned_framework_config: plan.counts.pruned.framework_config,
        pruned_build_tool_only: plan.counts.pruned.build_tool_only,
        skipped_by_reason: None,
    }
}

/// The plan files, with no source text.
pub fn plan_files(plan: &MutationPlan) -> Vec<MutationPlanFile> {
    plan.files
        .iter()
        .map(|file| MutationPlanFile {
            path: file.path.clone(),
            source_sha256: file.source_sha256.clone(),
            static_test_files: file.static_test_files.clone(),
        })
        .collect()
}

/// The result of each plan mutant: the plan disposition, or the scheduler
/// outcome of a planned mutant. A planned mutant with no outcome is
/// `pending`. A pending mutant that the dry run never covered is
/// `no_coverage`. A pending mutant that took the place of an uncovered
/// planned mutant has the outcome of its run. A statically `no_coverage`
/// mutant with an outcome is a static map miss, and the outcome of the
/// dry-run map wins. Each `no_coverage` result gets the test reach of its
/// plan mutant. A `survived` static mutant in a value export declaration
/// gets it too: each test that loads the module covers such a mutant, so
/// the test files that name the export show where an assertion belongs.
pub fn mutant_results(plan: &MutationPlan, outcome: Option<&ScheduleOutcome>) -> Vec<MutantResult> {
    plan.mutants
        .iter()
        .map(|mutant| {
            let mut result = mutant_result(mutant, outcome);
            if result.status == MutantStatus::NoCoverage {
                result.test_reach = test_reach(mutant);
            } else if result.status == MutantStatus::Survived && result.static_mutant {
                result.test_reach = test_reach(mutant).filter(|reach| reach.export_name.is_some());
            }
            if result.status == MutantStatus::Survived && mutant.constant_parameter {
                result.equivalence_hint = Some(MutantEquivalenceHint::ConstantParameter);
            }
            result
        })
        .collect()
}

fn mutant_result(mutant: &PlannedMutant, outcome: Option<&ScheduleOutcome>) -> MutantResult {
    let base = MutantResult {
        location: location(mutant),
        status: MutantStatus::Pending,
        prune_reason: prune_reason(mutant),
        pending_reason: pending_reason(mutant),
        tests_run: None,
        estimated_test_ms: None,
        time_cap_ms: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: None,
        covering_tests: Vec::new(),
        reliability_notes: Vec::new(),
        static_mutant: false,
        duration_ms: None,
        test_reach: None,
        retried: false,
        unretried: false,
        attempts: Vec::new(),
        cached: false,
        resumed: false,
        carried: false,
        type_error_codes: Vec::new(),
        rejected_before_tests: false,
        equivalence_hint: None,
        witness: None,
        timeout_cause: None,
        failure_kind: None,
        cause: None,
    };
    let scheduled = outcome.and_then(|outcome| outcome.results.get(mutant.mutant.id.as_str()));
    let capped = outcome.and_then(|outcome| outcome.capped.get(mutant.mutant.id.as_str()));
    match (mutant.disposition, scheduled) {
        (MutantDisposition::Pruned(_), _) => MutantResult {
            status: MutantStatus::Pruned,
            ..base
        },
        (
            MutantDisposition::Planned
            | MutantDisposition::Pending
            | MutantDisposition::SampledOut
            | MutantDisposition::NoCoverage,
            Some(result),
        ) => MutantResult {
            status: result.status(),
            pending_reason: if result.flags.contains(MutantOutcomeFlags::CLOCK_UNCONFIRMED) {
                Some(CLOCK_UNCONFIRMED)
            } else if let Some(cause) = result.verdict.pending_cause() {
                Some(match cause {
                    PendingCause::NoTest => NO_PASSING_TEST_REASON,
                    PendingCause::UncheckedKill if outcome.is_some_and(|run| run.interrupted) => {
                        INTERRUPTED_REASON
                    }
                    PendingCause::UncheckedKill => TIME_BUDGET_REASON,
                })
            } else {
                capped.map(|_| MUTANT_TIME_CAP_REASON)
            }
            .map(str::to_owned),
            tests_run: capped.map(|capped| capped.tests_run),
            estimated_test_ms: capped.map(|capped| capped.estimated_test_ms),
            time_cap_ms: capped.map(|capped| capped.cap_ms),
            killing_tests: result.killing_tests().to_vec(),
            kill_matrix_complete: result.is_matrix_complete(),
            killed_by: result.killed_by().cloned(),
            failure_kind: result.failure_kind,
            covering_tests: result.covering_tests.clone(),
            static_mutant: result.flags.contains(MutantOutcomeFlags::STATIC_MUTANT),
            duration_ms: result.duration_ms,
            retried: result.flags.contains(MutantOutcomeFlags::RETRIED),
            unretried: !result.flags.contains(MutantOutcomeFlags::RETRIED)
                && outcome.is_some_and(|outcome| {
                    outcome
                        .unretried
                        .binary_search_by(|id| id.as_str().cmp(mutant.mutant.id.as_str()))
                        .is_ok()
                }),
            attempts: result.attempts.clone(),
            cached: result.flags.contains(MutantOutcomeFlags::CACHED),
            resumed: result.flags.contains(MutantOutcomeFlags::RESUMED),
            timeout_cause: result.timeout_cause,
            // The scheduler gives this status only without a test run. The
            // check of the survivors sets it later, on the report results.
            rejected_before_tests: result.status() == MutantStatus::CompileError,
            // Target mode (`no-target-coverage`) and `--ignore-static`
            // (`ignored-static`) prune mutants after the dry run.
            prune_reason: (result.status() == MutantStatus::Pruned)
                .then(|| result.prune_reason.unwrap_or(NO_TARGET_COVERAGE).to_owned()),
            ..base
        },
        (MutantDisposition::NoCoverage, None) => MutantResult {
            status: MutantStatus::NoCoverage,
            ..base
        },
        (
            MutantDisposition::Planned | MutantDisposition::Pending | MutantDisposition::SampledOut,
            _,
        ) => base,
    }
}

/// A function group: the file, then the first line and span of the function.
/// Code outside each function has no line and no span, so it sorts first.
type FunctionKey = (String, Option<u32>, Option<(u32, u32)>);

/// The results per enclosing function, by file, then line. Code outside each
/// function comes first in its file.
pub fn function_results(
    plan: &MutationPlan,
    results: &[MutantResult],
) -> Vec<MutationFunctionResult> {
    let mut groups: BTreeMap<FunctionKey, MutationFunctionResult> = BTreeMap::new();
    for (mutant, result) in plan.mutants.iter().zip(results) {
        if mutant.mutant.operator.policy() != fallow_engine::mutation::MutantPolicy::Standard {
            continue;
        }
        let function = mutant.function.as_ref();
        let key = (
            mutant.file.clone(),
            function.map(|function| function.line),
            function.map(|function| function.span),
        );
        let group = groups.entry(key).or_insert_with(|| MutationFunctionResult {
            file: mutant.file.clone(),
            name: function.and_then(|function| function.name.clone()),
            line: function.map(|function| function.line),
            end_line: function.map(|function| function.end_line),
            span: function.map(|function| function.span),
            in_diff: function.is_some_and(|function| function.in_diff),
            cyclomatic: function.and_then(|function| function.cyclomatic),
            counts: MutationStatusCounts::default(),
            score: None,
            survived: Vec::new(),
        });
        group.counts.add_result(result);
        if result.status == MutantStatus::Survived {
            group.survived.push(result.location.mutant_id.clone());
        }
    }
    groups
        .into_values()
        .map(|mut group| {
            group.score = group.counts.score();
            group
        })
        .collect()
}

/// The `reverted_changes` section, when the run selects the
/// `reverted-change` operator. `base_ref` is the git base of a changed scope;
/// without one the plan has no base text, and the section says why.
pub fn reverted_changes(
    plan: &MutationPlan,
    results: &[MutantResult],
    operators: Option<&[String]>,
    base_ref: Option<&str>,
) -> Option<fallow_output::MutationRevertedChanges> {
    let selected = operators.is_some_and(|names| {
        names
            .iter()
            .any(|name| name == fallow_output::REVERTED_CHANGE_OPERATOR)
    });
    if !selected {
        return None;
    }
    let skipped = plan
        .reverts_skipped
        .iter()
        .map(|skip| fallow_output::MutationRevertSkipOutput {
            file: skip.file.clone(),
            function: skip.function.clone(),
            line: skip.line,
            reason: skip.reason.as_str().to_owned(),
        })
        .collect();
    let note = base_ref.is_none().then(|| {
        "reverted-change needs a changed scope with a git base ref; this run has none, so it has no reverted-change mutant".to_owned()
    });
    Some(fallow_output::MutationRevertedChanges::from_results(
        results, skipped, note,
    ))
}

fallow_types::flag_set! {
    /// Flags for [`CompletionFacts`].
    pub(crate) struct CompletionFactsFlags {
        WORKTREE_CHANGED,
        /// The end-of-run worktree check failed.
        WORKTREE_UNCHECKED,
        /// The time budget ended, or a signal stopped the run, before each
        /// survivor and timeout got its retry.
        UNRETRIED,
        /// A signal stopped the mutant runs.
        INTERRUPTED,
        /// The type check of the survivors failed.
        TYPECHECK_FAILED,
    }
}

/// The facts that decide the completion of a run.
pub struct CompletionFacts<'a> {
    pub plan: &'a MutationPlan,
    pub results: &'a [MutantResult],
    pub baseline_failures: &'a [MutationBaselineFailure],
    pub(crate) flags: CompletionFactsFlags,
    /// The `path_map` keys that the runner did not load in the dry run.
    pub unloaded_paths: &'a [String],
    /// The static test files that the runner does not list.
    pub undiscovered_test_files: &'a [String],
    /// The pending mutants that the scheduler ran in the place of an
    /// uncovered planned mutant.
    pub promoted: &'a [String],
}

const CLOCK_UNCONFIRMED: &str = "clock-unconfirmed";

/// The reasons that the `pending` mutants of `facts` give, in this order:
/// the mutant limit, the sample, the time budget or the signal, the mutant
/// time cap.
fn pending_reasons(
    facts: &CompletionFacts<'_>,
    promoted: &FxHashSet<&str>,
    reasons: &mut Vec<MutationIncompleteReason>,
) {
    let mut limit_pending = false;
    let mut sampled_pending = false;
    let mut budget_pending = false;
    let mut capped_pending = false;
    for (mutant, result) in facts.plan.mutants.iter().zip(facts.results) {
        if result.status != MutantStatus::Pending {
            continue;
        }
        if matches!(
            result.pending_reason.as_deref(),
            Some(CLOCK_UNCONFIRMED | NO_PASSING_TEST_REASON)
        ) {
            continue;
        }
        if result.pending_reason.as_deref() == Some(MUTANT_TIME_CAP_REASON) {
            capped_pending = true;
        } else if result.pending_reason.as_deref() == Some(TIME_BUDGET_REASON)
            || is_scheduled(mutant, promoted)
        {
            budget_pending = true;
        } else if mutant.disposition == MutantDisposition::Pending {
            limit_pending = true;
        } else if mutant.disposition == MutantDisposition::SampledOut {
            sampled_pending = true;
        }
    }
    if limit_pending {
        reasons.push(MutationIncompleteReason::MutantLimit);
    }
    if sampled_pending {
        reasons.push(MutationIncompleteReason::SampledOut);
    }
    // A signal leaves the same pending mutants as the time budget. The
    // signal is the cause, so the reason names it instead.
    if facts.flags.contains(CompletionFactsFlags::INTERRUPTED) {
        reasons.push(MutationIncompleteReason::Interrupted);
    } else if budget_pending || facts.flags.contains(CompletionFactsFlags::UNRETRIED) {
        reasons.push(MutationIncompleteReason::TimeBudget);
    }
    if capped_pending {
        reasons.push(MutationIncompleteReason::MutantTimeCap);
    }
}

/// The completion: `partial` when a planned mutant has no final status or a
/// fact makes the survivor list inconclusive.
pub fn completion(facts: &CompletionFacts<'_>) -> MutationCompletion {
    let mut reasons = Vec::new();
    if facts.results.iter().any(|result| {
        result.status == MutantStatus::RuntimeError
            || result.pending_reason.as_deref() == Some(CLOCK_UNCONFIRMED)
    }) {
        reasons.push(MutationIncompleteReason::RuntimeError);
    }
    let promoted: FxHashSet<&str> = facts.promoted.iter().map(String::as_str).collect();
    pending_reasons(facts, &promoted, &mut reasons);
    if !facts.plan.skipped_files.is_empty() {
        reasons.push(MutationIncompleteReason::SkippedFiles);
    }
    if has_unloaded_reached_file(facts.plan, facts.unloaded_paths, &promoted) {
        reasons.push(MutationIncompleteReason::UnloadedFiles);
    }
    if !facts.undiscovered_test_files.is_empty() {
        reasons.push(MutationIncompleteReason::TestFilesNotDiscovered);
    }
    let has_lost_test =
        |result: &MutantResult| result.pending_reason.as_deref() == Some(NO_PASSING_TEST_REASON);
    if !facts.baseline_failures.is_empty() || facts.results.iter().any(has_lost_test) {
        reasons.push(MutationIncompleteReason::BaselineFailure);
    }
    if facts.flags.contains(CompletionFactsFlags::WORKTREE_CHANGED) {
        reasons.push(MutationIncompleteReason::WorktreeChanged);
    }
    if facts
        .flags
        .contains(CompletionFactsFlags::WORKTREE_UNCHECKED)
    {
        reasons.push(MutationIncompleteReason::WorktreeUnchecked);
    }
    if facts.flags.contains(CompletionFactsFlags::TYPECHECK_FAILED) {
        reasons.push(MutationIncompleteReason::TypecheckFailed);
    }
    MutationCompletion::from_reasons(reasons)
}

/// True when the scheduler gave `mutant` a place inside the `--max-mutants`
/// limit: a planned mutant, or a pending mutant in the place of an uncovered
/// planned mutant.
fn is_scheduled(mutant: &PlannedMutant, promoted: &FxHashSet<&str>) -> bool {
    match mutant.disposition {
        MutantDisposition::Planned => true,
        MutantDisposition::Pending => promoted.contains(mutant.mutant.id.as_str()),
        MutantDisposition::SampledOut
        | MutantDisposition::NoCoverage
        | MutantDisposition::Pruned(_) => false,
    }
}

/// True when the runner did not load a file that has a scheduled mutant and a
/// static test file. The static map says that a dry-run test loads such a
/// file, so its `no_coverage` mutants are a load fault (`protocol.md`
/// section 6), not a fact. A file that no static test reaches stays a fact.
fn has_unloaded_reached_file(
    plan: &MutationPlan,
    unloaded_paths: &[String],
    promoted: &FxHashSet<&str>,
) -> bool {
    if unloaded_paths.is_empty() {
        return false;
    }
    let unloaded: FxHashSet<&str> = unloaded_paths.iter().map(String::as_str).collect();
    plan.files.iter().any(|file| {
        unloaded.contains(file.path.as_str())
            && !file.static_test_files.is_empty()
            && plan
                .mutants
                .iter()
                .any(|mutant| mutant.file == file.path && is_scheduled(mutant, promoted))
    })
}

/// The error of a run in which no mutant got a test result while tests
/// failed with no active mutant.
///
/// A mutant has a test result when it is `killed`, `timeout`, `survived` or
/// `flaky`. Such a run measured nothing, because the failed tests could not
/// detect a mutant. The error fires only when each other mutant is final
/// (`no_coverage`, `runtime_error`, `compile_error`, `equivalent` or
/// `pruned`), or `pending` because no covering test passes any more. Another
/// `pending` mutant means that the time budget or `--max-mutants` stopped the
/// run, so the baseline failure is not the cause.
/// A run without a baseline failure and with only `no_coverage` mutants is a
/// fact about the tests and gets no error. The error has exit code 2 and the
/// code `FALLOW_MUTATION_BASELINE_FAILED`, the same as a dry run that fails
/// outside each test file. It names the first failure and the first line of
/// its message.
#[must_use]
pub fn baseline_blocked_run_error(report: &MutationReport) -> Option<ProgrammaticError> {
    // The summary leaves out the `reverted-change` mutants, and their test
    // results count here too.
    let mut counts = MutationStatusCounts::default();
    let mut has_ignored_static = false;
    let mut pending = 0;
    for mutant in &report.mutants {
        counts.add(mutant.status);
        if mutant.status == MutantStatus::Pending
            && mutant.pending_reason.as_deref() != Some(NO_PASSING_TEST_REASON)
        {
            pending += 1;
        }
        if mutant.status == MutantStatus::Pruned
            && mutant.prune_reason.as_deref() == Some(fallow_output::IGNORED_STATIC_REASON)
        {
            has_ignored_static = true;
        }
    }
    let tested = counts.killed
        + counts.timeout
        + counts.survived
        + counts.flaky
        + counts.not_killed_by_target;
    if tested > 0
        || pending > 0
        || (has_ignored_static
            && counts.no_coverage == 0
            && counts.runtime_error == 0
            && counts.pending == 0)
    {
        return None;
    }
    let first = report.baseline_failures.first()?;
    let name = first
        .test_id
        .as_deref()
        .or(first.file.as_deref())
        .unwrap_or("a test file");
    let mut message = format!(
        "no mutant has a test result, because the test suite fails with no active mutant: {name}"
    );
    if let Some(line) = first.message.as_deref().and_then(first_message_line) {
        message.push_str(": ");
        message.push_str(line);
    }
    let others = report.baseline_failures.len() - 1;
    if others > 0 {
        let noun = if others == 1 { "failure" } else { "failures" };
        let _ = write!(
            message,
            " ({others} more {noun}, see `baseline_failures` in the JSON report)"
        );
    }
    Some(
        ProgrammaticError::new(message, 2)
            .with_code("FALLOW_MUTATION_BASELINE_FAILED")
            .with_help(
                "read the error of each failed test in `baseline_failures[].message` of the JSON report, make the tests pass with the runner directly, then run fallow mutation again",
            ),
    )
}

/// The values that the mutation gates compare. Score and coverage are `None`
/// for a run with an `unreliable-baseline` error. Such a run has `runtime_error`
/// mutants that are in neither value, so a value over the minimum proves
/// nothing. The score is also `None` in the target-first mode of
/// `--kill-matrix-for`, which has no survivors.
///
/// A mutant with an `unproven-kill` error is not in the score of the report. No
/// test detects it, so it counts as a survivor here. Without this rule, a gate
/// could pass because a test of the project is flaky. A run in which each kill
/// is unproven has no score in the report, and its value here is 0.
#[must_use]
pub fn gate_measurements(report: &MutationReport) -> MutationGateMeasurements {
    if has_unreliable_baseline(report) {
        return MutationGateMeasurements::default();
    }
    if report.kill_matrix.target_mode == Some(MutationKillMatrixTargetMode::TargetFirst) {
        return MutationGateMeasurements {
            coverage: report.summary.coverage,
            ..MutationGateMeasurements::default()
        };
    }
    let unproven: FxHashSet<&str> = report
        .errors
        .iter()
        .filter(|error| error.code == UNPROVEN_KILL_CODE)
        .filter_map(|error| error.mutant_id.as_deref())
        .collect();
    let unproven = report
        .mutants
        .iter()
        .filter(|mutant| {
            unproven.contains(mutant.location.mutant_id.as_str())
                && !fallow_output::is_reverted_change(mutant)
        })
        .count();
    let score = if unproven == 0 {
        report.summary.score
    } else {
        report.summary.counts.score_with_survivors(unproven)
    };
    MutationGateMeasurements {
        score,
        coverage: report.summary.coverage,
        unproven_kills: unproven,
    }
}

/// The error of a run with an enforced gate and an `unreliable-baseline`
/// error. The gate entry is `skipped` (see [`gate_measurements`]), and a
/// `skipped` entry does not fail a run, so this error gives exit code 2.
#[must_use]
pub fn unreliable_gate_error(report: &MutationReport) -> Option<ProgrammaticError> {
    let gates = report.gate_outcomes.as_ref()?;
    let is_enforced = [GateName::MutationMinScore, GateName::MutationMinCoverage]
        .iter()
        .any(|name| gates.get(name).is_some_and(|gate| gate.enforced));
    if !is_enforced || !has_unreliable_baseline(report) {
        return None;
    }
    Some(
        ProgrammaticError::new(
            "the mutation gates have no result, because tests that passed in the dry run failed with no active mutant",
            2,
        )
        .with_code("FALLOW_MUTATION_UNRELIABLE_BASELINE")
        .with_help(
            "read the `unreliable-baseline` entry in `errors[]` of the JSON report, then run fallow mutation again, for example with a lower --concurrency",
        ),
    )
}

fn has_unreliable_baseline(report: &MutationReport) -> bool {
    report
        .errors
        .iter()
        .any(|error| error.code == UNRELIABLE_BASELINE_CODE)
}

/// The first line of a failure message that has text, trimmed.
fn first_message_line(message: &str) -> Option<&str> {
    message.lines().map(str::trim).find(|line| !line.is_empty())
}

/// The public baseline failures of a schedule.
pub fn baseline_failures(outcome: Option<&ScheduleOutcome>) -> Vec<MutationBaselineFailure> {
    outcome
        .map(|outcome| {
            outcome
                .baseline_failures
                .iter()
                .map(|failure| MutationBaselineFailure {
                    file: failure.file.clone(),
                    test_id: failure.test_id.clone(),
                    message: failure.message.clone(),
                    mutant_ids: failure.mutant_ids.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The most skipped tests that the `skipped-tests` entry names.
const MAX_SKIPPED_TESTS_SHOWN: usize = 10;

/// The warning for the skipped and todo tests that the plan found in the test
/// files of the diff. `None` when it found none. Such a test checks nothing,
/// so it cannot kill a mutant. The entry does not change the completion.
pub fn skipped_tests_finding(plan: &MutationPlan) -> Option<MutationRunFinding> {
    let tests = &plan.skipped_tests;
    if tests.is_empty() {
        return None;
    }
    let shown: Vec<String> = tests
        .iter()
        .take(MAX_SKIPPED_TESTS_SHOWN)
        .map(|test| match &test.name {
            Some(name) => format!("{}:{} ({name})", test.file, test.line),
            None => format!("{}:{}", test.file, test.line),
        })
        .collect();
    let tail = match tests.len().saturating_sub(MAX_SKIPPED_TESTS_SHOWN) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let (noun, verb) = if tests.len() == 1 {
        ("test", "is")
    } else {
        ("tests", "are")
    };
    Some(MutationRunFinding {
        code: SKIPPED_TESTS_CODE.to_owned(),
        message: format!(
            "{} {noun} {verb} skipped or todo: {}{tail}. A skipped test checks nothing, so it cannot kill a mutant. Run each test or remove it.",
            tests.len(),
            shown.join(", ")
        ),
        mutant_id: None,
        stderr_tail: None,
    })
}

/// The public findings of a schedule.
pub fn findings(outcome: Option<&ScheduleOutcome>) -> Vec<MutationRunFinding> {
    outcome
        .map(|outcome| {
            outcome
                .findings
                .iter()
                .map(|finding| MutationRunFinding {
                    code: finding.code.to_owned(),
                    message: finding.message.clone(),
                    mutant_id: finding.mutant_id.clone(),
                    stderr_tail: finding.stderr_tail.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "report_tests.rs"]
pub(in crate::mutation) mod tests;
