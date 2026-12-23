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
        group.counts.add(result.status);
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
        } else if is_scheduled(mutant, promoted) {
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
    if has_test_result(&counts)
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
/// could pass because a test of the project is flaky.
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
    let score = match unproven {
        0 => report.summary.score,
        more => report.summary.counts.score_with_survivors(more),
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

/// True when a mutant got a test result: `killed`, `timeout`, `survived`,
/// `flaky` or `not_killed_by_target`.
const fn has_test_result(counts: &MutationStatusCounts) -> bool {
    counts.killed + counts.timeout + counts.survived + counts.flaky + counts.not_killed_by_target
        > 0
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
mod tests {
    use super::super::scheduler::{
        Killers, MutantOutcome, MutantVerdict, ScheduleTimings, SettledVerdict,
    };
    use super::*;
    use crate::mutation::scheduler::MutantOutcomeFlags;
    use fallow_engine::mutation::{
        FunctionFacts, Mutant, MutantChange, MutantId, MutationPlanCounts, Operator, PlannedFile,
        PruneCounts, SkipReason, SkippedFile,
    };
    use fallow_output::MutationCompletionStatus;
    use rustc_hash::FxHashMap;

    fn function(name: &str, line: u32) -> FunctionFacts {
        FunctionFacts {
            name: Some(name.to_owned()),
            span: (line * 100, line * 100 + 50),
            line,
            end_line: line + 3,
            cyclomatic: Some(2),
            in_diff: true,
        }
    }

    fn planned(
        id: &str,
        rank: Option<u32>,
        disposition: MutantDisposition,
        function: Option<FunctionFacts>,
    ) -> PlannedMutant {
        PlannedMutant {
            mutant: Mutant {
                id: MutantId(id.to_owned()),
                operator: Operator::ArithmeticOperator,
                span: (10, 15),
                line: 2,
                column: 9,
                original: "a + b".to_owned(),
                replacement: "a - b".to_owned(),
                enclosing_function: None,
                change: MutantChange::new("+", "-"),
                in_logger_call: false,
            },
            file: "src/a.ts".to_owned(),
            rank,
            disposition,
            function,
            constant_parameter: false,
            in_diff: false,
            test_reach: Some(fallow_engine::mutation::MutantTestReach {
                reach: ExportTestReach::MockedOnly,
                export_name: Some("add".to_owned()),
                tests: vec!["test/a.test.ts".to_owned()],
                mocked_targets: vec!["src/a.ts".to_owned()],
            }),
        }
    }

    #[test]
    fn output_score_filter_agrees_with_operator_policy() {
        // The runner puts authored edits in a separate section before scoring.
        assert_eq!(
            Operator::Authored.policy(),
            fallow_engine::mutation::MutantPolicy::Authored
        );
        let mut entry = planned("m", Some(1), MutantDisposition::Planned, None);
        for operator in Operator::ALL {
            entry.mutant.operator = operator;
            let result = mutant_result(&entry, None);
            assert_eq!(
                !fallow_output::is_reverted_change(&result),
                operator.policy() == fallow_engine::mutation::MutantPolicy::Standard,
                "{operator}"
            );
        }
    }

    fn plan(mutants: Vec<PlannedMutant>, pending: usize) -> MutationPlan {
        MutationPlan {
            id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
            files: vec![PlannedFile {
                path: "src/a.ts".to_owned(),
                source_sha256: "ab".repeat(32),
                instrumented_code: "SECRET SOURCE".to_owned(),
                static_test_files: vec!["test/a.test.ts".to_owned()],
            }],
            counts: MutationPlanCounts {
                total: mutants.len(),
                pending,
                pruned: PruneCounts::default(),
                ..MutationPlanCounts::default()
            },
            mutants,
            test_files: vec!["test/a.test.ts".to_owned()],
            reach_files: Vec::new(),
            test_file_reach: BTreeMap::new(),
            support_files: Vec::new(),
            no_test_files: false,
            framework_config_checked: false,
            probes: None,
            config_support_files: Vec::new(),
            setup_support_files: Vec::new(),
            imports_root_manifest: false,
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            reverts_skipped: Vec::new(),
            skipped_tests: Vec::new(),
            changed_test_files: Vec::new(),
            authored: Vec::new(),
            overlay_sources: BTreeMap::new(),
            overlay_file_test_files: BTreeMap::new(),
        }
    }

    fn outcome(results: &[(&str, MutantStatus)]) -> ScheduleOutcome {
        ScheduleOutcome {
            overlay_results: FxHashMap::default(),
            test_files: FxHashMap::default(),
            duplicate_test_ids: Vec::new(),
            dry_run_reused: 0,
            dry_run_missed: 0,
            dry_run_miss_reasons: BTreeMap::new(),
            dry_run_entries: Vec::new(),
            reach: None,
            reach_audit: None,
            interrupted: false,
            ready: None,
            results: results
                .iter()
                .map(|(id, status)| {
                    (
                        (*id).to_owned(),
                        MutantOutcome {
                            flags: MutantOutcomeFlags::empty().with_value(
                                MutantOutcomeFlags::RETRIED,
                                matches!(*status, MutantStatus::Survived | MutantStatus::Timeout),
                            ),
                            verdict: MutantVerdict::Settled(SettledVerdict::from_store(
                                *status,
                                Killers {
                                    killed_by: (*status == MutantStatus::Killed)
                                        .then(|| "test/a.test.ts::t1".to_owned()),
                                    ..Killers::default()
                                },
                            )),
                            prune_reason: None,
                            covering_tests: vec!["test/a.test.ts::t1".to_owned()],
                            duration_ms: Some(4),
                            attempts: Vec::new(),
                            timeout_cause: None,
                            failure_kind: None,
                        },
                    )
                })
                .collect::<FxHashMap<_, _>>(),
            baseline_failures: Vec::new(),
            lost_coverage: crate::mutation::scheduler::LostCoverage::default(),
            unloaded_paths: Vec::new(),
            undiscovered_test_files: Vec::new(),
            findings: Vec::new(),
            unretried: Vec::new(),
            capped: BTreeMap::new(),
            timings: ScheduleTimings::default(),
            workers: 1,
            cache_keys: FxHashMap::default(),
            promoted: Vec::new(),
            targets: Vec::new(),
            worker_modes: None,
        }
    }

    #[test]
    fn a_pending_mutant_that_the_dry_run_never_hit_is_no_coverage() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Pending, None),
                planned("m3", Some(3), MutantDisposition::Pending, None),
            ],
            2,
        );
        let mut outcome = outcome(&[
            ("m1", MutantStatus::Killed),
            ("m3", MutantStatus::NoCoverage),
        ]);
        if let Some(result) = outcome.results.get_mut("m3") {
            result.covering_tests.clear();
        }
        let results = mutant_results(&plan, Some(&outcome));
        let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
        assert_eq!(
            statuses,
            vec![
                MutantStatus::Killed,
                MutantStatus::Pending,
                MutantStatus::NoCoverage,
            ]
        );
        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.coverage, Some(2.0 / 3.0));
    }

    #[test]
    fn a_mutant_that_no_target_covers_is_pruned_and_leaves_score_and_coverage() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            2,
        );
        let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pruned)]);
        let results = mutant_results(&plan, Some(&outcome));
        assert_eq!(results[0].prune_reason, None);
        assert_eq!(results[1].status, MutantStatus::Pruned);
        assert_eq!(results[1].prune_reason.as_deref(), Some(NO_TARGET_COVERAGE));
        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.score, Some(1.0));
        assert_eq!(summary.coverage, Some(1.0));
    }

    #[test]
    fn a_promoted_pending_mutant_reports_its_run_and_the_limit_cuts_nothing() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Pending, None),
                planned("m3", Some(3), MutantDisposition::Pending, None),
            ],
            2,
        );
        let reasons = |m2: MutantStatus| {
            let mut outcome = outcome(&[
                ("m1", MutantStatus::NoCoverage),
                ("m2", m2),
                ("m3", MutantStatus::NoCoverage),
            ]);
            outcome.promoted = vec!["m2".to_owned()];
            let results = mutant_results(&plan, Some(&outcome));
            let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
            assert_eq!(
                statuses,
                vec![MutantStatus::NoCoverage, m2, MutantStatus::NoCoverage]
            );
            completion(&CompletionFacts {
                plan: &plan,
                results: &results,
                baseline_failures: &[],
                flags: CompletionFactsFlags::empty(),
                unloaded_paths: &[],
                undiscovered_test_files: &[],
                promoted: &outcome.promoted,
            })
            .reasons
        };
        assert_eq!(
            reasons(MutantStatus::Killed),
            Vec::<MutationIncompleteReason>::new(),
            "each covered mutant ran, so the limit cut nothing"
        );
        assert_eq!(
            reasons(MutantStatus::Pending),
            vec![MutationIncompleteReason::TimeBudget],
            "a promoted mutant that did not run before the deadline is a time budget miss"
        );
    }

    #[test]
    fn only_a_confirmed_crash_enters_the_score_after_worker_failures() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
                planned("m3", Some(3), MutantDisposition::Planned, None),
            ],
            0,
        );
        let mut outcome = outcome(&[
            ("m1", MutantStatus::Killed),
            ("m2", MutantStatus::Pending),
            ("m3", MutantStatus::RuntimeError),
        ]);
        let crash = outcome.results.get_mut("m1").expect("crash outcome");
        crash.verdict = MutantVerdict::Settled(SettledVerdict::from_store(
            MutantStatus::Killed,
            Killers::default(),
        ));
        crash.failure_kind = Some(fallow_output::MutantFailureKind::Crash);
        outcome
            .results
            .get_mut("m2")
            .expect("pending outcome")
            .flags = outcome
            .results
            .get_mut("m2")
            .expect("pending outcome")
            .flags
            .with(MutantOutcomeFlags::CLOCK_UNCONFIRMED);
        let results = mutant_results(&plan, Some(&outcome));
        let wire = serde_json::to_value(&results).expect("report JSON");
        assert_eq!(wire[0]["failure_kind"], "crash");
        assert_eq!(wire[1]["pending_reason"], "clock-unconfirmed");
        assert_eq!(
            fallow_output::MutationSummary::from_results(&results).score,
            Some(1.0)
        );
        assert_eq!(
            fallow_output::MutationSummary::from_results(&results[1..]).score,
            None
        );
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(completion.status, MutationCompletionStatus::Partial);
        assert_eq!(completion.reasons, [MutationIncompleteReason::RuntimeError]);
    }

    #[test]
    fn a_mutant_over_the_time_cap_is_pending_with_its_reason_and_makes_the_run_partial() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            0,
        );
        let mut outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pending)]);
        outcome.capped.insert(
            "m2".to_owned(),
            crate::mutation::scheduler::CappedMutant {
                covering_tests: 40,
                tests_run: 12,
                estimated_test_ms: 600_000,
                cap_ms: 180_000,
            },
        );
        let results = mutant_results(&plan, Some(&outcome));
        assert_eq!(
            results[1].pending_reason.as_deref(),
            Some("mutant-time-cap")
        );
        assert_eq!(results[1].tests_run, Some(12));
        assert_eq!(results[1].estimated_test_ms, Some(600_000));
        assert_eq!(results[1].time_cap_ms, Some(180_000));
        assert_eq!(results[0].pending_reason, None);
        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.mutant_time_capped, 1);
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &outcome.promoted,
        });
        assert_eq!(
            completion.reasons,
            vec![MutationIncompleteReason::MutantTimeCap],
            "the cap is no time budget miss"
        );
    }

    #[test]
    fn only_a_no_coverage_mutant_carries_its_test_reach() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Pending, None),
                planned("m3", None, MutantDisposition::NoCoverage, None),
                planned("m4", Some(3), MutantDisposition::Pending, None),
            ],
            2,
        );
        let mut outcome = outcome(&[
            ("m1", MutantStatus::Killed),
            ("m2", MutantStatus::NoCoverage),
        ]);
        if let Some(result) = outcome.results.get_mut("m2") {
            result.covering_tests.clear();
        }
        let reach = |results: &[MutantResult]| -> Vec<(MutantStatus, Option<TestReachClass>)> {
            results
                .iter()
                .map(|result| {
                    (
                        result.status,
                        result.test_reach.as_ref().map(|reach| reach.reach),
                    )
                })
                .collect()
        };
        let results = mutant_results(&plan, Some(&outcome));
        let mocked = Some(TestReachClass::MockedOnly);
        assert_eq!(
            reach(&results),
            vec![
                (MutantStatus::Killed, None),
                (MutantStatus::NoCoverage, mocked),
                (MutantStatus::NoCoverage, mocked),
                (MutantStatus::Pending, None),
            ]
        );
        let entry = results[2].test_reach.as_ref().expect("a test reach");
        assert_eq!(entry.export_name.as_deref(), Some("add"));
        assert_eq!(entry.mocked_targets, vec!["src/a.ts"]);
        let value = serde_json::to_value(&results[2]).expect("serializes");
        assert_eq!(value["test_reach"]["reach"], "mocked-only");
        assert!(serde_json::to_value(&results[0]).expect("serializes")["test_reach"].is_null());

        let entries = plan_mutants(&plan);
        let plan_reach: Vec<Option<TestReachClass>> = entries
            .iter()
            .map(|entry| entry.test_reach.as_ref().map(|reach| reach.reach))
            .collect();
        assert_eq!(plan_reach, vec![None, None, mocked, None]);
    }

    #[test]
    fn a_static_survivor_in_an_export_carries_the_test_files_that_name_it() {
        let direct = |export_name: Option<&str>| {
            Some(fallow_engine::mutation::MutantTestReach {
                reach: ExportTestReach::Direct,
                export_name: export_name.map(str::to_owned),
                tests: vec!["test/label.test.ts".to_owned()],
                mocked_targets: Vec::new(),
            })
        };
        let mut in_export = planned("m1", Some(1), MutantDisposition::Planned, None);
        in_export.test_reach = direct(Some("LABEL"));
        let mut outside = planned("m2", Some(2), MutantDisposition::Planned, None);
        outside.test_reach = direct(None);
        let mut in_function = planned("m3", Some(3), MutantDisposition::Planned, None);
        in_function.test_reach = direct(Some("LABEL"));
        let mut killed = planned("m4", Some(4), MutantDisposition::Planned, None);
        killed.test_reach = direct(Some("LABEL"));
        let plan = plan(vec![in_export, outside, in_function, killed], 0);
        let mut outcome = outcome(&[
            ("m1", MutantStatus::Survived),
            ("m2", MutantStatus::Survived),
            ("m3", MutantStatus::Survived),
            ("m4", MutantStatus::Killed),
        ]);
        for id in ["m1", "m2", "m4"] {
            if let Some(result) = outcome.results.get_mut(id) {
                result.flags = result.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
            }
        }
        let results = mutant_results(&plan, Some(&outcome));
        let value = serde_json::to_value(&results[0]).expect("serializes");
        assert_eq!(value["test_reach"]["reach"], "direct");
        assert_eq!(value["test_reach"]["export_name"], "LABEL");
        assert_eq!(
            value["test_reach"]["tests"],
            serde_json::json!(["test/label.test.ts"])
        );
        assert!(
            results[1..]
                .iter()
                .all(|result| result.test_reach.is_none()),
            "a static survivor outside each export, a survivor that runs in a test and a killed mutant get no test reach"
        );
    }

    #[test]
    fn a_survivor_with_no_retry_carries_the_unretried_mark() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            1,
        );
        let mut budgeted = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
        budgeted.unretried = vec!["m2".to_owned()];
        if let Some(survivor) = budgeted.results.get_mut("m2") {
            survivor.flags = survivor.flags.without(MutantOutcomeFlags::RETRIED);
        }
        let marks: Vec<(bool, bool)> = mutant_results(&plan, Some(&budgeted))
            .iter()
            .map(|result| (result.retried, result.unretried))
            .collect();
        assert_eq!(marks, vec![(false, false), (false, true)]);
    }

    #[test]
    fn plan_dispositions_and_schedule_outcomes_merge_into_one_status_each() {
        let plan = plan(
            vec![
                planned(
                    "m1",
                    Some(1),
                    MutantDisposition::Planned,
                    Some(function("add", 1)),
                ),
                planned(
                    "m2",
                    Some(2),
                    MutantDisposition::Planned,
                    Some(function("add", 1)),
                ),
                planned("m3", Some(3), MutantDisposition::Planned, None),
                planned("m4", Some(4), MutantDisposition::Pending, None),
                planned(
                    "m5",
                    None,
                    MutantDisposition::NoCoverage,
                    Some(function("sub", 9)),
                ),
                planned(
                    "m6",
                    None,
                    MutantDisposition::Pruned(PruneReason::SideEffectSink),
                    Some(function("sub", 9)),
                ),
            ],
            1,
        );
        let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
        let results = mutant_results(&plan, Some(&outcome));
        let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
        assert_eq!(
            statuses,
            vec![
                MutantStatus::Killed,
                MutantStatus::Survived,
                MutantStatus::Pending,
                MutantStatus::Pending,
                MutantStatus::NoCoverage,
                MutantStatus::Pruned,
            ]
        );
        assert_eq!(results[0].killed_by.as_deref(), Some("test/a.test.ts::t1"));
        assert_eq!(results[0].location.column, 10, "the column is 1-based");
        assert_eq!(results[5].prune_reason.as_deref(), Some("side-effect-sink"));
        assert_eq!(
            results
                .iter()
                .map(|result| result.retried)
                .collect::<Vec<_>>(),
            vec![false, true, false, false, false, false],
            "only the retried survivor carries the flag"
        );

        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.counts.total, 6);
        assert_eq!(
            summary.score,
            Some(0.5),
            "killed / (killed + survived); no_coverage stays out"
        );
        assert_eq!(
            summary.coverage,
            Some(0.8),
            "covered / (covered + no_coverage); the pending mutants count as covered"
        );

        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(
            completion.reasons,
            vec![
                MutationIncompleteReason::MutantLimit,
                MutationIncompleteReason::TimeBudget
            ],
            "m3 is planned with no outcome, m4 is after the limit"
        );
    }

    #[test]
    fn skipped_tests_make_one_warning_with_file_line_and_name_and_no_completion_change() {
        use fallow_engine::mutation::{SkipKind, SkippedTest};
        let skipped = |line, kind, name: Option<&str>| SkippedTest {
            file: "src/a.test.ts".to_owned(),
            line,
            kind,
            name: name.map(str::to_owned),
        };
        let mut plan = plan(Vec::new(), 0);
        assert!(skipped_tests_finding(&plan).is_none());
        plan.skipped_tests = vec![skipped(5, SkipKind::Skip, Some("adds negatives"))];
        let finding = skipped_tests_finding(&plan).expect("one warning");
        assert_eq!(finding.code, "skipped-tests");
        assert_eq!(
            finding.message,
            "1 test is skipped or todo: src/a.test.ts:5 (adds negatives). A skipped test checks nothing, so it cannot kill a mutant. Run each test or remove it."
        );
        plan.skipped_tests = (1..=12)
            .map(|line| skipped(line, SkipKind::Todo, None))
            .collect();
        let finding = skipped_tests_finding(&plan).expect("one warning");
        assert!(
            finding
                .message
                .starts_with("12 tests are skipped or todo: src/a.test.ts:1, "),
            "{}",
            finding.message
        );
        assert!(
            finding.message.contains(" and 2 more. "),
            "{}",
            finding.message
        );
    }

    #[test]
    fn a_sampled_out_mutant_is_pending_with_a_reason_and_makes_the_run_partial() {
        let mut plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", None, MutantDisposition::SampledOut, None),
            ],
            0,
        );
        plan.counts.sampled_out = 1;
        let outcome = outcome(&[("m1", MutantStatus::Killed)]);
        let results = mutant_results(&plan, Some(&outcome));
        assert_eq!(results[1].status, MutantStatus::Pending);
        assert_eq!(results[1].pending_reason.as_deref(), Some("sampled-out"));
        assert_eq!(results[0].pending_reason, None);
        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.counts.pending, 1);
        assert_eq!(summary.sampled_out, 1);
        let counts = plan_counts(&plan);
        assert_eq!((counts.pending, counts.sampled_out), (1, 1));
        let entries = plan_mutants(&plan);
        assert_eq!(entries[1].disposition, MutationPlanDisposition::Pending);
        assert_eq!(entries[1].pending_reason.as_deref(), Some("sampled-out"));
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(
            completion.reasons,
            vec![MutationIncompleteReason::SampledOut]
        );
    }

    #[test]
    fn a_sampled_out_mutant_that_no_test_covers_is_no_coverage_without_a_reason() {
        let plan = plan(
            vec![planned("m1", None, MutantDisposition::SampledOut, None)],
            0,
        );
        let outcome = outcome(&[("m1", MutantStatus::NoCoverage)]);
        let results = mutant_results(&plan, Some(&outcome));
        assert_eq!(results[0].status, MutantStatus::NoCoverage);
        assert_eq!(results[0].pending_reason, None);
    }

    #[test]
    fn functions_roll_up_by_file_and_span_with_their_survivors() {
        let plan = plan(
            vec![
                planned(
                    "m1",
                    Some(1),
                    MutantDisposition::Planned,
                    Some(function("add", 1)),
                ),
                planned(
                    "m2",
                    Some(2),
                    MutantDisposition::Planned,
                    Some(function("add", 1)),
                ),
                planned("m3", Some(3), MutantDisposition::Planned, None),
                planned(
                    "m4",
                    Some(4),
                    MutantDisposition::Planned,
                    Some(function("sub", 9)),
                ),
            ],
            0,
        );
        let outcome = outcome(&[
            ("m1", MutantStatus::Killed),
            ("m2", MutantStatus::Survived),
            ("m3", MutantStatus::Timeout),
            ("m4", MutantStatus::Survived),
        ]);
        let results = mutant_results(&plan, Some(&outcome));
        let functions = function_results(&plan, &results);
        type Shape<'a> = (
            Option<&'a str>,
            Option<u32>,
            usize,
            Option<f64>,
            Vec<&'a str>,
        );
        let shape: Vec<Shape<'_>> = functions
            .iter()
            .map(|function| {
                (
                    function.name.as_deref(),
                    function.line,
                    function.counts.total,
                    function.score,
                    function.survived.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (None, None, 1, Some(1.0), vec![]),
                (Some("add"), Some(1), 2, Some(0.5), vec!["m2"]),
                (Some("sub"), Some(9), 1, Some(0.0), vec!["m4"]),
            ]
        );
        assert!(functions[1].in_diff);
        assert_eq!(functions[1].end_line, Some(4));
        assert_eq!(
            completion(&CompletionFacts {
                plan: &plan,
                flags: CompletionFactsFlags::empty(),
                results: &results,
                baseline_failures: &[],
                unloaded_paths: &[],
                undiscovered_test_files: &[],
                promoted: &[],
            })
            .reasons,
            Vec::<MutationIncompleteReason>::new()
        );
    }

    #[test]
    fn runtime_errors_skipped_files_baseline_failures_and_worktree_changes_make_a_run_partial() {
        let mut plan = plan(
            vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
            0,
        );
        plan.skipped_files.push(SkippedFile {
            path: "src/big.ts".to_owned(),
            reason: SkipReason::NotAnalyzed,
        });
        let outcome = outcome(&[("m1", MutantStatus::RuntimeError)]);
        let results = mutant_results(&plan, Some(&outcome));
        let failure = MutationBaselineFailure {
            file: Some("test/a.test.ts".to_owned()),
            test_id: None,
            message: Some("boom".to_owned()),
            mutant_ids: Vec::new(),
        };
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[failure],
            flags: CompletionFactsFlags::WORKTREE_CHANGED,
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(
            completion.reasons,
            vec![
                MutationIncompleteReason::RuntimeError,
                MutationIncompleteReason::SkippedFiles,
                MutationIncompleteReason::BaselineFailure,
                MutationIncompleteReason::WorktreeChanged,
            ]
        );
        assert_eq!(skipped_files(&plan)[0].reason, "not-analyzed");
    }

    #[test]
    fn an_unretried_mutant_and_an_unchecked_worktree_make_a_run_partial() {
        let plan = plan(
            vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
            0,
        );
        let outcome = outcome(&[("m1", MutantStatus::Survived)]);
        let results = mutant_results(&plan, Some(&outcome));
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::WORKTREE_UNCHECKED.with(CompletionFactsFlags::UNRETRIED),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(
            completion.reasons,
            vec![
                MutationIncompleteReason::TimeBudget,
                MutationIncompleteReason::WorktreeUnchecked,
            ]
        );
    }

    /// Issue #6110: a signal leaves the same pending mutants as the time
    /// budget, and the reason names the signal.
    #[test]
    fn a_signal_gives_the_reason_interrupted_and_not_the_time_budget() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            0,
        );
        let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pending)]);
        let results = mutant_results(&plan, Some(&outcome));
        let completion = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::UNRETRIED.with(CompletionFactsFlags::INTERRUPTED),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(completion.status, MutationCompletionStatus::Partial);
        assert_eq!(
            completion.reasons,
            vec![MutationIncompleteReason::Interrupted]
        );
    }

    #[test]
    fn an_unloaded_file_that_a_dry_run_test_reaches_makes_a_run_partial() {
        let mut plan = plan(
            vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
            0,
        );
        plan.files.push(PlannedFile {
            path: "src/b.ts".to_owned(),
            source_sha256: "cd".repeat(32),
            instrumented_code: String::new(),
            static_test_files: Vec::new(),
        });
        let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::NoCoverage)])));
        let reasons = |unloaded: &[String]| {
            completion(&CompletionFacts {
                plan: &plan,
                results: &results,
                baseline_failures: &[],
                flags: CompletionFactsFlags::empty(),
                unloaded_paths: unloaded,
                undiscovered_test_files: &[],
                promoted: &[],
            })
            .reasons
        };
        assert_eq!(
            reasons(&["src/a.ts".to_owned()]),
            vec![MutationIncompleteReason::UnloadedFiles],
            "a static test reaches src/a.ts, so the runner had to load it"
        );
        assert_eq!(
            reasons(&["src/b.ts".to_owned()]),
            Vec::new(),
            "no static test reaches src/b.ts, so it is a fact, not a fault"
        );
    }

    #[test]
    fn a_static_test_file_that_the_runner_does_not_list_makes_a_run_partial() {
        let plan = plan(
            vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
            0,
        );
        let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::Survived)])));
        let completion_with = |undiscovered: &[String]| {
            completion(&CompletionFacts {
                plan: &plan,
                results: &results,
                baseline_failures: &[],
                flags: CompletionFactsFlags::empty(),
                unloaded_paths: &[],
                undiscovered_test_files: undiscovered,
                promoted: &[],
            })
        };
        let partial = completion_with(&["test/integration.test.ts".to_owned()]);
        assert_eq!(partial.status, MutationCompletionStatus::Partial);
        assert_eq!(
            partial.reasons,
            vec![MutationIncompleteReason::TestFilesNotDiscovered],
            "a test that never ran can kill the survivor, so the survivor list is not conclusive"
        );
        assert_eq!(
            completion_with(&[]).status,
            MutationCompletionStatus::Complete
        );
    }

    #[test]
    fn a_static_map_miss_takes_the_schedule_outcome() {
        let plan = plan(
            vec![
                planned("m1", None, MutantDisposition::NoCoverage, None),
                planned("m2", None, MutantDisposition::NoCoverage, None),
            ],
            0,
        );
        let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::Killed)])));
        assert_eq!(results[0].status, MutantStatus::Killed);
        assert_eq!(results[0].killed_by.as_deref(), Some("test/a.test.ts::t1"));
        assert_eq!(results[1].status, MutantStatus::NoCoverage);
    }

    #[test]
    fn a_cached_result_is_marked_in_the_report_and_counts_like_a_run() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            0,
        );
        let mut outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
        if let Some(result) = outcome.results.get_mut("m1") {
            result.flags = result.flags.with(MutantOutcomeFlags::CACHED);
        }
        let results = mutant_results(&plan, Some(&outcome));
        assert!(results[0].cached);
        assert!(!results[1].cached);
        assert_eq!(
            fallow_output::MutationSummary::from_results(&results).score,
            Some(0.5)
        );
    }

    #[test]
    fn plan_output_parts_carry_no_source_text() {
        let plan = plan(
            vec![planned(
                "m1",
                Some(1),
                MutantDisposition::Pruned(PruneReason::FrameworkConfig),
                None,
            )],
            0,
        );
        let files = serde_json::to_string(&plan_files(&plan)).expect("json");
        let mutants = serde_json::to_string(&plan_mutants(&plan)).expect("json");
        assert!(
            mutants.contains(r#""change":{"from":"+","to":"-"}"#),
            "{mutants}"
        );
        for text in [&files, &mutants] {
            assert!(!text.contains("SECRET SOURCE"));
            assert!(!text.contains("a + b"));
            assert!(!text.contains("a - b"));
        }
        assert!(mutants.contains(r#""disposition":"pruned""#), "{mutants}");
        assert!(
            mutants.contains(r#""prune_reason":"framework-config""#),
            "{mutants}"
        );
        assert!(files.contains("test/a.test.ts"), "{files}");
    }

    #[test]
    fn the_build_tool_only_count_is_absent_when_zero() {
        let mut plan = plan(
            vec![planned(
                "m1",
                Some(1),
                MutantDisposition::Pruned(PruneReason::BuildToolOnly),
                None,
            )],
            0,
        );
        let mutants = serde_json::to_string(&plan_mutants(&plan)).expect("json");
        assert!(
            mutants.contains(r#""prune_reason":"build-tool-only""#),
            "{mutants}"
        );
        let without = serde_json::to_string(&plan_counts(&plan)).expect("json");
        assert!(!without.contains("pruned_build_tool_only"), "{without}");
        plan.counts.pruned.build_tool_only = 1;
        let with = serde_json::to_string(&plan_counts(&plan)).expect("json");
        assert!(with.contains(r#""pruned_build_tool_only":1"#), "{with}");
    }

    #[test]
    fn results_carry_the_change_without_project_text() {
        let mut logical = planned("m1", Some(1), MutantDisposition::Planned, None);
        logical.mutant.operator = Operator::LogicalOperator;
        logical.mutant.original = "??".to_owned();
        logical.mutant.replacement = "&&".to_owned();
        logical.mutant.change = MutantChange::new("??", "&&");
        let mut string = planned("m2", Some(2), MutantDisposition::Planned, None);
        string.mutant.operator = Operator::StringLiteral;
        string.mutant.original = "\"SECRET SOURCE\"".to_owned();
        string.mutant.replacement = "\"\"".to_owned();
        string.mutant.change = MutantChange::new(MutantChange::STRING, "\"\"");
        let plan = plan(vec![logical, string], 2);
        let value = serde_json::to_value(mutant_results(&plan, None)).expect("json");
        assert_eq!(
            value[0]["change"],
            serde_json::json!({"from": "??", "to": "&&"})
        );
        assert_eq!(
            value[1]["change"],
            serde_json::json!({"from": "<string>", "to": "\"\""})
        );
        assert!(!value.to_string().contains("SECRET SOURCE"), "{value}");
    }

    #[test]
    fn ignored_static_keeps_its_own_prune_reason_and_leaves_the_run_complete() {
        let plan = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
                planned("m3", Some(3), MutantDisposition::Planned, None),
            ],
            0,
        );
        let mut sched = outcome(&[
            ("m1", MutantStatus::Killed),
            ("m2", MutantStatus::Pruned),
            ("m3", MutantStatus::Pruned),
        ]);
        let m2 = sched.results.get_mut("m2").expect("m2");
        m2.flags = m2.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
        m2.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
        let m3 = sched.results.get_mut("m3").expect("m3");
        m3.prune_reason = Some(NO_TARGET_COVERAGE);

        let results = mutant_results(&plan, Some(&sched));
        assert_eq!(results[1].status, MutantStatus::Pruned);
        assert_eq!(
            results[1].prune_reason.as_deref(),
            Some(fallow_output::IGNORED_STATIC_REASON)
        );
        assert!(results[1].static_mutant);
        assert_eq!(results[2].prune_reason.as_deref(), Some(NO_TARGET_COVERAGE));

        let summary = fallow_output::MutationSummary::from_results(&results);
        assert_eq!(summary.ignored_static, 1);
        assert_eq!(summary.counts.pruned, 2);
        assert_eq!(summary.score, Some(1.0));
        assert_eq!(summary.coverage, Some(1.0));

        let done = completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        });
        assert_eq!(done.status, MutationCompletionStatus::Complete);
        assert!(done.reasons.is_empty());
    }

    #[test]
    fn baseline_blocked_run_allows_all_ignored_static_but_still_blocks_uncovered_mutants() {
        let make_report = |mutants: Vec<MutantResult>| MutationReport {
            id_epoch: fallow_output::MUTATION_ID_EPOCH,
            schema_version: fallow_output::MutationSchemaVersion::V1,
            reach_audit: None,
            version: tool_version(),
            elapsed_ms: fallow_types::envelope::ElapsedMs(1),
            completion: MutationCompletion::from_reasons(vec![
                MutationIncompleteReason::BaselineFailure,
            ]),
            kill_matrix: fallow_output::MutationKillMatrix::default(),
            scope: fallow_output::MutationScopeOutput {
                kind: fallow_output::MutationScopeKind::All,
                base_ref: None,
            },
            runner: None,
            cache: None,
            resume: None,
            retry_scope: None,
            summary: fallow_output::MutationSummary::from_results(&mutants),
            functions: Vec::new(),
            mutants,
            no_test_files: false,
            baseline_failures: vec![MutationBaselineFailure {
                file: Some("test/unrelated.test.ts".to_owned()),
                test_id: Some("test/unrelated.test.ts::breaks".to_owned()),
                message: Some("boom".to_owned()),
                mutant_ids: Vec::new(),
            }],
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            unmatched_path_reasons: Vec::new(),
            unloaded_paths: Vec::new(),
            worktree: fallow_output::MutationWorktreeCheck {
                checked: true,
                allow_dirty: false,
                dirty_at_start: Vec::new(),
                changed_paths: Vec::new(),
            },
            errors: Vec::new(),
            timings: fallow_output::MutationTimings::default(),
            files: Vec::new(),
            verdicts: None,
            typecheck: None,
            recheck: None,
            compare: None,
            gate_outcomes: None,
            recording: None,
            reverted_changes: None,
            survivor_causes: None,
            authored: None,
            journal_run_id: None,
        };

        let one = plan(
            vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
            0,
        );
        let mut sched = outcome(&[("m1", MutantStatus::Pruned)]);
        let m1 = sched.results.get_mut("m1").expect("m1");
        m1.flags = m1.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
        m1.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
        let only_ignored = make_report(mutant_results(&one, Some(&sched)));
        assert!(
            baseline_blocked_run_error(&only_ignored).is_none(),
            "intentional ignored-static skips preserve the partial report instead of failing exit 2"
        );

        let two = plan(
            vec![
                planned("m1", Some(1), MutantDisposition::Planned, None),
                planned("m2", Some(2), MutantDisposition::Planned, None),
            ],
            0,
        );
        let mut sched_two = outcome(&[
            ("m1", MutantStatus::Pruned),
            ("m2", MutantStatus::NoCoverage),
        ]);
        let m1 = sched_two.results.get_mut("m1").expect("m1");
        m1.flags = m1.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
        m1.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
        let with_blocked = make_report(mutant_results(&two, Some(&sched_two)));
        let err = baseline_blocked_run_error(&with_blocked)
            .expect("a non-ignored uncovered mutant with baseline failures still triggers exit 2");
        assert_eq!(err.code.as_deref(), Some("FALLOW_MUTATION_BASELINE_FAILED"));
    }
}
