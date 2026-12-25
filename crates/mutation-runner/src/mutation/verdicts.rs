//! Joins a mutation report with a separate verdict document.
//!
//! A verdict marks one mutant as equivalent to the original code. This
//! replaces an inline suppression comment: the report stays the evidence, and the verdict is a separate,
//! reviewable judgment. The join key is the `review_key` of the verdict, which
//! is the `mutant_id` of the report. The id hashes the enclosing function
//! text, so a verdict stays valid until that function changes.
//!
//! An authored mutant (`--mutants`) matches its entry `id` or the
//! `mutant_id` of its result. Its status changes in the `authored` section,
//! which does not count in the score.

use std::collections::BTreeSet;

use fallow_output::{
    MutantEquivalenceHint, MutantStatus, MutationFunctionResult, MutationReport,
    MutationStatusCounts, MutationSummary, MutationVerdictInput, MutationVerdictJoin,
};
use rustc_hash::FxHashSet;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::ProgrammaticError;

/// The largest verdict document that the join reads.
pub const MAX_VERDICT_INPUT_BYTES: usize = 16 * 1024 * 1024;

fn verdict_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_VERDICTS_INVALID")
        .with_context("mutation.verdicts")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The effect of one verdict on a mutant with `status`.
enum Effect {
    Applied,
    Contradicted,
    Deferred,
}

const fn effect(status: MutantStatus) -> Effect {
    match status {
        MutantStatus::Survived
        | MutantStatus::NoCoverage
        | MutantStatus::Flaky
        | MutantStatus::Equivalent => Effect::Applied,
        MutantStatus::Killed | MutantStatus::Timeout | MutantStatus::CompileError => {
            Effect::Contradicted
        }
        MutantStatus::Pending
        | MutantStatus::RuntimeError
        | MutantStatus::Pruned
        | MutantStatus::NotKilledByTarget => Effect::Deferred,
    }
}

/// Moves one mutant from `from` to `equivalent` in the function group that
/// holds it.
///
/// Two callbacks on one line can give two groups with the same file, name
/// and first line. A survivor is in the `survived` list of exactly one
/// group, so that list decides. Other statuses have no such list, so the
/// group whose `span` equals the `function_span` of the mutant comes first,
/// then a group whose line range holds the mutant. A report of an older
/// version has no spans, so two callbacks that start and end on one line
/// share the key. Then the first group of the key that holds the count takes
/// the move.
fn move_in_function(report: &mut MutationReport, index: usize, from: MutantStatus) {
    let location = &report.mutants[index].location;
    let key = (
        location.file.as_str(),
        location.function.as_deref(),
        location.function_line,
    );
    let holds = |group: &MutationFunctionResult| {
        if from == MutantStatus::Survived {
            return group.survived.contains(&location.mutant_id);
        }
        (group.file.as_str(), group.name.as_deref(), group.line) == key
            && count_of(&group.counts, from) > 0
    };
    let own = |group: &MutationFunctionResult| {
        location.function_span.is_some() && group.span == location.function_span
    };
    let in_lines =
        |group: &MutationFunctionResult| group.end_line.is_none_or(|end| location.line <= end);
    let position = report
        .functions
        .iter()
        .position(|group| holds(group) && own(group))
        .or_else(|| {
            report
                .functions
                .iter()
                .position(|group| holds(group) && in_lines(group))
        })
        .or_else(|| report.functions.iter().position(holds));
    let Some(group) = position.map(|position| &mut report.functions[position]) else {
        return;
    };
    group.counts.remove(from);
    group.counts.add(MutantStatus::Equivalent);
    group.survived.retain(|id| *id != location.mutant_id);
    group.score = group.counts.score();
}

const fn count_of(counts: &MutationStatusCounts, status: MutantStatus) -> usize {
    match status {
        MutantStatus::Killed => counts.killed,
        MutantStatus::Timeout => counts.timeout,
        MutantStatus::Survived => counts.survived,
        MutantStatus::NoCoverage => counts.no_coverage,
        MutantStatus::RuntimeError => counts.runtime_error,
        MutantStatus::Flaky => counts.flaky,
        MutantStatus::Pruned => counts.pruned,
        MutantStatus::Pending => counts.pending,
        MutantStatus::Equivalent => counts.equivalent,
        MutantStatus::CompileError => counts.compile_error,
        MutantStatus::NotKilledByTarget => counts.not_killed_by_target,
    }
}

/// The verdict lists of a join.
struct Lists<'l> {
    applied: &'l mut BTreeSet<String>,
    contradicted: &'l mut BTreeSet<String>,
    deferred: &'l mut BTreeSet<String>,
    matched: &'l mut FxHashSet<String>,
}

/// Applies the verdicts of `keys` to the authored mutants, and recounts
/// them. A verdict for a `does_not_apply` entry is deferred: the edit has
/// no test result.
fn join_authored(
    authored: &mut fallow_output::MutationAuthoredOutput,
    keys: &FxHashSet<&str>,
    lists: &mut Lists<'_>,
) {
    use fallow_output::AuthoredMutantStatus as Status;
    for entry in &mut authored.mutants {
        let mutant_id = entry.result.as_ref().map(|result| result.mutant_id.clone());
        let hits: Vec<String> = std::iter::once(entry.id.clone())
            .chain(mutant_id)
            .filter(|key| keys.contains(key.as_str()))
            .collect();
        if hits.is_empty() {
            continue;
        }
        let list = match entry.status {
            Status::Survived | Status::NoCoverage | Status::Flaky | Status::Equivalent => {
                entry.status = Status::Equivalent;
                &mut *lists.applied
            }
            Status::Killed | Status::Timeout => &mut *lists.contradicted,
            Status::DoesNotApply
            | Status::Pending
            | Status::RuntimeError
            | Status::Pruned
            | Status::NotKilledByTarget => &mut *lists.deferred,
        };
        list.extend(hits.iter().cloned());
        lists.matched.extend(hits);
    }
    *authored = fallow_output::MutationAuthoredOutput::new(std::mem::take(&mut authored.mutants));
}

/// Parses a verdict document and checks its keys.
fn parse_verdicts(verdict_json: &[u8]) -> Result<MutationVerdictInput, ProgrammaticError> {
    if verdict_json.len() > MAX_VERDICT_INPUT_BYTES {
        return Err(verdict_error(
            "the mutation verdict document is larger than 16 MiB",
        ));
    }
    let input: MutationVerdictInput = serde_json::from_slice(verdict_json)
        .map_err(|error| verdict_error(format!("invalid mutation verdict document: {error}")))?;
    super::id_epoch::require_current(input.id_epoch, "verdict document")?;
    let mut keys = FxHashSet::default();
    for verdict in &input.verdicts {
        if verdict.review_key.trim().is_empty() {
            return Err(verdict_error("a mutation verdict has an empty review_key"));
        }
        if !keys.insert(verdict.review_key.as_str()) {
            return Err(verdict_error(format!(
                "the review_key `{}` occurs more than one time",
                verdict.review_key
            )));
        }
    }
    Ok(input)
}

/// Checks a verdict document without a report.
///
/// A caller runs this check before a mutation run, so an invalid document
/// stops the command before any test runs.
///
/// # Errors
///
/// Returns the same errors as [`apply_mutation_verdicts`].
pub fn validate_mutation_verdicts(verdict_json: &[u8]) -> Result<(), ProgrammaticError> {
    parse_verdicts(verdict_json).map(|_| ())
}

/// Applies a verdict document to `report`.
///
/// Each verdict for a `survived`, `no_coverage` or `flaky` mutant sets the
/// status `equivalent`, which does not count in the score. The mutant loses
/// its `equivalence_hint`, and `typecheck.hinted` counts the hints that stay
/// in the report. A verdict for a
/// killed or timed-out mutant is contradicted by a test, so the status stays.
/// A verdict for a mutant with no tested result (`pending`, `runtime_error`,
/// `pruned`) is deferred. A verdict that matches no mutant is unmatched; it
/// is not an error, because one verdict document serves many scoped runs.
/// The summary and the function results are recomputed. A verdict for an
/// authored mutant matches its entry `id` or its `mutant_id`, with the same
/// effects, and changes only the `authored` section. A key that matches an
/// operator mutant matches no authored mutant.
///
/// # Errors
///
/// Returns a fail-closed error for a document over 16 MiB, a malformed
/// document, an empty `review_key`, or a `review_key` that occurs twice.
pub fn apply_mutation_verdicts(
    report: &mut MutationReport,
    verdict_json: &[u8],
) -> Result<(), ProgrammaticError> {
    super::id_epoch::require_current(Some(report.id_epoch), "mutation report")?;
    let input = parse_verdicts(verdict_json)?;
    let keys: FxHashSet<&str> = input
        .verdicts
        .iter()
        .map(|verdict| verdict.review_key.as_str())
        .collect();

    let mut applied = BTreeSet::new();
    let mut contradicted = BTreeSet::new();
    let mut deferred = BTreeSet::new();
    let mut matched = FxHashSet::default();
    for index in 0..report.mutants.len() {
        let id = report.mutants[index].location.mutant_id.clone();
        if !keys.contains(id.as_str()) {
            continue;
        }
        matched.insert(id.clone());
        let status = report.mutants[index].status;
        match effect(status) {
            Effect::Applied => {
                if status != MutantStatus::Equivalent {
                    report.mutants[index].status = MutantStatus::Equivalent;
                    report.mutants[index].equivalence_hint = None;
                    report.mutants[index].cause = None;
                    if !fallow_output::is_reverted_change(&report.mutants[index]) {
                        move_in_function(report, index, status);
                    }
                }
                applied.insert(id);
            }
            Effect::Contradicted => {
                contradicted.insert(id);
            }
            Effect::Deferred => {
                deferred.insert(id);
            }
        }
    }
    // An operator mutant id wins over an authored id of the same text, as in
    // `inspect` and `--recheck`, so one verdict never changes two mutants.
    let authored_keys: FxHashSet<&str> = keys
        .iter()
        .copied()
        .filter(|key| !matched.contains(*key))
        .collect();
    if let Some(authored) = report.authored.as_mut() {
        join_authored(
            authored,
            &authored_keys,
            &mut Lists {
                applied: &mut applied,
                contradicted: &mut contradicted,
                deferred: &mut deferred,
                matched: &mut matched,
            },
        );
    }
    let unmatched: BTreeSet<String> = input
        .verdicts
        .iter()
        .filter(|verdict| !matched.contains(&verdict.review_key))
        .map(|verdict| verdict.review_key.clone())
        .collect();

    report.summary = MutationSummary::from_results(&report.mutants);
    if let Some(section) = report.reverted_changes.take() {
        let replays = section.replays();
        report.reverted_changes = Some(
            fallow_output::MutationRevertedChanges::from_results(
                &report.mutants,
                section.skipped,
                section.note,
            )
            .with_replays(replays),
        );
    }
    fallow_output::MutationSurvivorCausesOutput::recount(
        &mut report.survivor_causes,
        &report.mutants,
    );
    report.withhold_target_first_scores();
    if let Some(typecheck) = report.typecheck.as_mut() {
        typecheck.hinted = report
            .mutants
            .iter()
            .filter(|mutant| mutant.equivalence_hint == Some(MutantEquivalenceHint::TypeNonNullish))
            .count();
    }
    report.verdicts = Some(MutationVerdictJoin {
        verdicts_sha256: sha256_hex(verdict_json),
        applied: applied.into_iter().collect(),
        contradicted: contradicted.into_iter().collect(),
        deferred: deferred.into_iter().collect(),
        unmatched: unmatched.into_iter().collect(),
    });
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
pub(in crate::mutation) mod tests {
    use fallow_output::{
        AuthoredMutantResult, MutantEquivalenceHint, MutantLocation, MutantResult,
        MutationCompletion, MutationFunctionResult, MutationSchemaVersion, MutationScopeKind,
        MutationScopeOutput, MutationSummary, MutationTimings, MutationTypecheckOutput,
        MutationWorktreeCheck,
    };
    use fallow_types::envelope::{ElapsedMs, ToolVersion};

    use super::*;

    fn mutant(id: &str, status: MutantStatus) -> MutantResult {
        MutantResult {
            location: MutantLocation {
                mutant_id: id.to_owned(),
                file: "src/a.ts".to_owned(),
                line: 2,
                column: 3,
                span: (10, 15),
                operator: "arithmetic-operator".to_owned(),
                function: Some("add".to_owned()),
                function_line: Some(1),
                function_span: None,
                rank: Some(1),
                change: None,
                in_logger_call: false,
            },
            status,
            prune_reason: None,
            pending_reason: None,
            tests_run: None,
            estimated_test_ms: None,
            time_cap_ms: None,
            killing_tests: Vec::new(),
            kill_matrix_complete: false,
            killed_by: None,
            covering_tests: match status {
                MutantStatus::NoCoverage | MutantStatus::Pending | MutantStatus::Pruned => {
                    Vec::new()
                }
                _ => vec!["test/a.test.ts::t1".to_owned()],
            },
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
        }
    }

    pub(in crate::mutation) fn report(mutants: Vec<MutantResult>) -> MutationReport {
        let mut counts = MutationStatusCounts::default();
        let mut survived = Vec::new();
        for result in &mutants {
            counts.add(result.status);
            if result.status == MutantStatus::Survived {
                survived.push(result.location.mutant_id.clone());
            }
        }
        MutationReport {
            id_epoch: fallow_output::MUTATION_ID_EPOCH,
            schema_version: MutationSchemaVersion::V1,
            reach_audit: None,
            version: ToolVersion("0.0.0".to_owned()),
            elapsed_ms: ElapsedMs(0),
            completion: MutationCompletion::from_reasons(Vec::new()),
            kill_matrix: fallow_output::MutationKillMatrix::default(),
            scope: MutationScopeOutput {
                kind: MutationScopeKind::All,
                base_ref: None,
            },
            runner: None,
            cache: None,
            resume: None,
            retry_scope: None,
            summary: MutationSummary::from_results(&mutants),
            functions: vec![MutationFunctionResult {
                file: "src/a.ts".to_owned(),
                name: Some("add".to_owned()),
                line: Some(1),
                end_line: Some(4),
                span: None,
                in_diff: true,
                cyclomatic: Some(1),
                counts,
                score: counts.score(),
                survived,
            }],
            mutants,
            no_test_files: false,
            baseline_failures: Vec::new(),
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            unmatched_path_reasons: Vec::new(),
            unloaded_paths: Vec::new(),
            worktree: MutationWorktreeCheck {
                checked: true,
                allow_dirty: false,
                dirty_at_start: Vec::new(),
                changed_paths: Vec::new(),
            },
            errors: Vec::new(),
            timings: MutationTimings::default(),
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
        }
    }

    #[test]
    fn normal_report_explains_unavailable_kill_matrix() {
        let value = serde_json::to_value(report(Vec::new())).expect("report");
        assert_eq!(value["kill_matrix"]["status"], "unavailable");
        assert_eq!(
            value["kill_matrix"]["reasons"],
            serde_json::json!(["kill-matrix-disabled"])
        );
    }

    fn document(keys: &[&str]) -> Vec<u8> {
        let verdicts: Vec<serde_json::Value> = keys
            .iter()
            .map(|key| serde_json::json!({ "review_key": key, "verdict": "equivalent" }))
            .collect();
        serde_json::to_vec(&serde_json::json!({ "schema_version": "1", "id_epoch": fallow_output::MUTATION_ID_EPOCH, "verdicts": verdicts }))
            .unwrap()
    }

    /// A verdict for a hinted survivor makes the hint redundant. The final
    /// report keeps the hint only on a mutant that is still `survived`, and
    /// `typecheck.hinted` counts the hints of the final report.
    #[test]
    fn a_verdict_clears_the_hint_and_the_hinted_count() {
        let mut judged = mutant("m2", MutantStatus::Survived);
        judged.equivalence_hint = Some(MutantEquivalenceHint::TypeNonNullish);
        let mut open = mutant("m3", MutantStatus::Survived);
        open.equivalence_hint = Some(MutantEquivalenceHint::TypeNonNullish);
        let mut report = report(vec![mutant("m1", MutantStatus::Killed), judged, open]);
        report.typecheck = Some(MutationTypecheckOutput {
            completed: true,
            survivors: 2,
            checked: 2,
            compile_errors: 0,
            hinted: 2,
            ..MutationTypecheckOutput::default()
        });

        apply_mutation_verdicts(&mut report, &document(&["m2"])).unwrap();

        assert_eq!(report.mutants[1].status, MutantStatus::Equivalent);
        assert_eq!(report.mutants[1].equivalence_hint, None);
        assert_eq!(report.mutants[2].status, MutantStatus::Survived);
        assert_eq!(
            report.mutants[2].equivalence_hint,
            Some(MutantEquivalenceHint::TypeNonNullish)
        );
        let typecheck = report.typecheck.as_ref().unwrap();
        assert_eq!(typecheck.hinted, 1);
        assert_eq!(typecheck.checked, 2);
        let value = serde_json::to_value(&report.mutants[1]).unwrap();
        assert!(value.get("equivalence_hint").is_none(), "{value}");
    }

    /// `typecheck.hinted` counts the type hints only. A `constant-parameter`
    /// hint does not come from the type check.
    #[test]
    fn the_hinted_count_leaves_out_the_constant_parameter_hint() {
        let mut typed = mutant("m1", MutantStatus::Survived);
        typed.equivalence_hint = Some(MutantEquivalenceHint::TypeNonNullish);
        let mut constant = mutant("m2", MutantStatus::Survived);
        constant.equivalence_hint = Some(MutantEquivalenceHint::ConstantParameter);
        let mut report = report(vec![typed, constant]);
        report.typecheck = Some(MutationTypecheckOutput {
            completed: true,
            survivors: 2,
            checked: 2,
            compile_errors: 0,
            hinted: 1,
            ..MutationTypecheckOutput::default()
        });

        apply_mutation_verdicts(&mut report, &document(&["unmatched"])).unwrap();

        assert_eq!(report.typecheck.as_ref().unwrap().hinted, 1);
        assert_eq!(
            report.mutants[1].equivalence_hint,
            Some(MutantEquivalenceHint::ConstantParameter)
        );
    }

    #[test]
    fn a_verdict_gives_a_target_first_report_no_score() {
        let mut report = report(vec![
            mutant("m1", MutantStatus::Killed),
            mutant("m2", MutantStatus::NotKilledByTarget),
            mutant("m3", MutantStatus::NoCoverage),
        ]);
        report.kill_matrix.target_mode =
            Some(fallow_output::MutationKillMatrixTargetMode::TargetFirst);
        report.withhold_target_first_scores();

        apply_mutation_verdicts(&mut report, &document(&["m3"])).unwrap();

        assert_eq!(report.summary.counts.equivalent, 1);
        assert_eq!(report.summary.score, None);
        assert!(
            report
                .functions
                .iter()
                .all(|function| function.score.is_none())
        );
    }

    #[test]
    fn equivalent_verdicts_leave_the_score_and_the_survivor_list() {
        let mut report = report(vec![
            mutant("m1", MutantStatus::Killed),
            mutant("m2", MutantStatus::Survived),
            mutant("m3", MutantStatus::Survived),
            mutant("m4", MutantStatus::NoCoverage),
        ]);
        assert_eq!(report.summary.score, Some(1.0 / 3.0));
        assert_eq!(report.summary.coverage, Some(0.75));

        apply_mutation_verdicts(&mut report, &document(&["m2", "m4"])).unwrap();

        let statuses: Vec<MutantStatus> = report.mutants.iter().map(|m| m.status).collect();
        assert_eq!(
            statuses,
            vec![
                MutantStatus::Killed,
                MutantStatus::Equivalent,
                MutantStatus::Survived,
                MutantStatus::Equivalent
            ]
        );
        assert_eq!(report.summary.counts.equivalent, 2);
        assert_eq!(report.summary.counts.survived, 1);
        assert_eq!(report.summary.counts.no_coverage, 0);
        assert_eq!(report.summary.counts.total, 4);
        assert_eq!(report.summary.score, Some(0.5));
        assert_eq!(report.summary.coverage, Some(1.0));
        let function = &report.functions[0];
        assert_eq!(function.counts.equivalent, 2);
        assert_eq!(function.counts.no_coverage, 0);
        assert_eq!(function.survived, vec!["m3".to_owned()]);
        assert_eq!(function.score, Some(0.5));
        let join = report.verdicts.unwrap();
        assert_eq!(join.applied, vec!["m2".to_owned(), "m4".to_owned()]);
        assert!(join.unmatched.is_empty());
        assert_eq!(join.verdicts_sha256.len(), 64);
    }

    /// Two anonymous callbacks on one line: one function group each, with the
    /// same file, name and first line.
    fn two_callbacks_on_one_line(
        first: MutantResult,
        second: MutantResult,
        second_end_line: u32,
    ) -> MutationReport {
        let mut first = first;
        let mut second = second;
        for result in [&mut first, &mut second] {
            result.location.function = None;
            result.location.function_line = Some(1);
        }
        first.location.line = 1;
        second.location.line = second_end_line;
        let group = |result: &MutantResult, end_line: u32| {
            let mut counts = MutationStatusCounts::default();
            counts.add(result.status);
            MutationFunctionResult {
                file: "src/a.ts".to_owned(),
                name: None,
                line: Some(1),
                end_line: Some(end_line),
                span: None,
                in_diff: true,
                cyclomatic: Some(1),
                counts,
                score: counts.score(),
                survived: (result.status == MutantStatus::Survived)
                    .then(|| result.location.mutant_id.clone())
                    .into_iter()
                    .collect(),
            }
        };
        let functions = vec![group(&first, 1), group(&second, second_end_line)];
        let mut report = report(vec![first, second]);
        report.functions = functions;
        report
    }

    #[test]
    fn a_verdict_moves_the_survivor_in_its_own_callback_group() {
        let mut report = two_callbacks_on_one_line(
            mutant("m1", MutantStatus::Survived),
            mutant("m2", MutantStatus::Survived),
            1,
        );

        apply_mutation_verdicts(&mut report, &document(&["m2"])).unwrap();

        let [first, second] = report.functions.as_slice() else {
            panic!("two groups");
        };
        assert_eq!(first.survived, ["m1"]);
        assert_eq!(first.counts.survived, 1);
        assert_eq!(first.counts.equivalent, 0);
        assert!(second.survived.is_empty());
        assert_eq!(second.counts.survived, 0);
        assert_eq!(second.counts.equivalent, 1);
    }

    #[test]
    fn a_verdict_moves_an_uncovered_mutant_in_the_group_that_spans_its_line() {
        let mut report = two_callbacks_on_one_line(
            mutant("m1", MutantStatus::NoCoverage),
            mutant("m2", MutantStatus::NoCoverage),
            3,
        );

        apply_mutation_verdicts(&mut report, &document(&["m2"])).unwrap();

        let [first, second] = report.functions.as_slice() else {
            panic!("two groups");
        };
        assert_eq!(first.counts.no_coverage, 1);
        assert_eq!(first.counts.equivalent, 0);
        assert_eq!(second.counts.no_coverage, 0);
        assert_eq!(second.counts.equivalent, 1);
    }

    #[test]
    fn a_verdict_moves_an_uncovered_mutant_in_the_group_of_its_function_span() {
        // `xs.map((x) => (y) => y + x)`: the `return-value` mutant of the
        // outer callback has the span of the whole inner callback, and both
        // callbacks end on line 1.
        let outer = (7, 26);
        let inner = (14, 26);
        let nested = || {
            let mut report = two_callbacks_on_one_line(
                mutant("m1", MutantStatus::NoCoverage),
                mutant("m2", MutantStatus::NoCoverage),
                1,
            );
            report.mutants[0].location.span = inner;
            report.mutants[0].location.function_span = Some(outer);
            report.mutants[1].location.span = (23, 24);
            report.mutants[1].location.function_span = Some(inner);
            report.functions[0].span = Some(outer);
            report.functions[1].span = Some(inner);
            report
        };
        for (id, moved) in [("m1", 0), ("m2", 1)] {
            let mut report = nested();
            apply_mutation_verdicts(&mut report, &document(&[id])).unwrap();
            for (index, group) in report.functions.iter().enumerate() {
                let equivalent = usize::from(index == moved);
                assert_eq!(group.counts.equivalent, equivalent, "{id} group {index}");
                assert_eq!(
                    group.counts.no_coverage,
                    1 - equivalent,
                    "{id} group {index}"
                );
            }
        }
    }

    /// A report without group spans can count a mutant under the first group
    /// of its key, also when the mutant sits past the end of that group.
    #[test]
    fn a_verdict_moves_a_mutant_that_only_the_first_group_of_its_key_counts() {
        let mut report = two_callbacks_on_one_line(
            mutant("m1", MutantStatus::NoCoverage),
            mutant("m2", MutantStatus::NoCoverage),
            3,
        );
        report.functions[0].counts.add(MutantStatus::NoCoverage);
        report.functions[1].counts.remove(MutantStatus::NoCoverage);

        apply_mutation_verdicts(&mut report, &document(&["m2"])).unwrap();

        let [first, second] = report.functions.as_slice() else {
            panic!("two groups");
        };
        assert_eq!(first.counts.no_coverage, 1);
        assert_eq!(first.counts.equivalent, 1);
        assert_eq!(second.counts.no_coverage, 0);
        assert_eq!(second.counts.equivalent, 0);
    }

    #[test]
    fn a_kill_contradicts_a_verdict_and_unknown_keys_stay_unmatched() {
        let mut report = report(vec![
            mutant("m1", MutantStatus::Killed),
            mutant("m2", MutantStatus::Pending),
            mutant("m3", MutantStatus::Survived),
        ]);

        apply_mutation_verdicts(&mut report, &document(&["gone", "m1", "m2"])).unwrap();

        assert_eq!(report.mutants[0].status, MutantStatus::Killed);
        assert_eq!(report.mutants[1].status, MutantStatus::Pending);
        assert_eq!(report.mutants[2].status, MutantStatus::Survived);
        assert_eq!(report.summary.score, Some(0.5));
        let join = report.verdicts.unwrap();
        assert!(join.applied.is_empty());
        assert_eq!(join.contradicted, vec!["m1".to_owned()]);
        assert_eq!(join.deferred, vec!["m2".to_owned()]);
        assert_eq!(join.unmatched, vec!["gone".to_owned()]);
    }

    #[test]
    fn malformed_and_duplicate_verdicts_fail_closed() {
        let cases: [(&[u8], &str); 4] = [
            (b"{", "invalid mutation verdict document"),
            (
                br#"{"schema_version":"1","id_epoch":2,"verdicts":[{"review_key":"m1","verdict":"survived"}]}"#,
                "invalid mutation verdict document",
            ),
            (
                br#"{"schema_version":"1","id_epoch":2,"verdicts":[{"review_key":" ","verdict":"equivalent"}]}"#,
                "empty review_key",
            ),
            (&document(&["m1", "m1"]), "more than one time"),
        ];
        for (json, needle) in cases {
            let checked = validate_mutation_verdicts(json).unwrap_err();
            assert_eq!(checked.exit_code, 2);
            assert!(checked.message.contains(needle), "{}", checked.message);
            let mut report = report(vec![mutant("m1", MutantStatus::Survived)]);
            let error = apply_mutation_verdicts(&mut report, json).unwrap_err();
            assert_eq!(
                error.code.as_deref(),
                Some("FALLOW_MUTATION_VERDICTS_INVALID")
            );
            assert_eq!(error.exit_code, 2);
            assert!(error.message.contains(needle), "{}", error.message);
            assert_eq!(report.mutants[0].status, MutantStatus::Survived);
            assert!(report.verdicts.is_none());
        }
        assert!(validate_mutation_verdicts(&document(&["m1", "m2"])).is_ok());
    }

    fn authored(id: &str, status: fallow_output::AuthoredMutantStatus) -> AuthoredMutantResult {
        AuthoredMutantResult {
            id: id.to_owned(),
            author: "reviewer".to_owned(),
            intent: "i".to_owned(),
            file: "src/a.ts".to_owned(),
            patch_sha256: "0".repeat(64),
            source_sha256: None,
            status,
            reason: None,
            result: (status != fallow_output::AuthoredMutantStatus::DoesNotApply).then(|| {
                fallow_output::AuthoredMutantRun {
                    mutant_id: format!("{id}-mutant"),
                    line: 1,
                    column: 0,
                    span: None,
                    function: None,
                    mode: None,
                    killed_by: None,
                    covering_tests: Vec::new(),
                }
            }),
        }
    }

    #[test]
    fn a_verdict_matches_an_authored_id_or_its_mutant_id() {
        use fallow_output::AuthoredMutantStatus as Status;
        let mut report = report(vec![mutant("m1", MutantStatus::Survived)]);
        report.authored = Some(fallow_output::MutationAuthoredOutput::new(vec![
            authored("a-survived", Status::Survived),
            authored("b-killed", Status::Killed),
            authored("c-not-applied", Status::DoesNotApply),
            authored("d-by-mutant-id", Status::NoCoverage),
        ]));
        let summary = report.summary;

        apply_mutation_verdicts(
            &mut report,
            &document(&[
                "a-survived",
                "b-killed",
                "c-not-applied",
                "d-by-mutant-id-mutant",
            ]),
        )
        .unwrap();

        let authored = report.authored.as_ref().unwrap();
        let statuses: Vec<_> = authored.mutants.iter().map(|entry| entry.status).collect();
        assert_eq!(
            statuses,
            [
                Status::Equivalent,
                Status::Killed,
                Status::DoesNotApply,
                Status::Equivalent
            ]
        );
        assert_eq!(authored.counts.survived, 0);
        assert_eq!(authored.counts.other, 2);
        assert_eq!(report.summary, summary);
        let join = report.verdicts.as_ref().unwrap();
        assert_eq!(join.applied, ["a-survived", "d-by-mutant-id-mutant"]);
        assert_eq!(join.contradicted, ["b-killed"]);
        assert_eq!(join.deferred, ["c-not-applied"]);
        assert!(join.unmatched.is_empty());
    }

    #[test]
    fn an_operator_id_wins_over_an_authored_id_of_the_same_text() {
        use fallow_output::AuthoredMutantStatus as Status;
        let mut report = report(vec![mutant("m1", MutantStatus::Survived)]);
        report.authored = Some(fallow_output::MutationAuthoredOutput::new(vec![authored(
            "m1",
            Status::Survived,
        )]));

        apply_mutation_verdicts(&mut report, &document(&["m1"])).unwrap();

        assert_eq!(report.mutants[0].status, MutantStatus::Equivalent);
        let authored = report.authored.as_ref().unwrap();
        assert_eq!(authored.mutants[0].status, Status::Survived);
        assert_eq!(report.verdicts.as_ref().unwrap().applied, ["m1"]);
    }

    #[test]
    fn a_verdict_matches_an_overlay_survivor_and_defers_no_runtime_change() {
        use fallow_output::{
            AuthoredMutantMode, AuthoredMutantStatus as Status, AuthoredNotAppliedReason,
        };
        let mut by_id = authored("ov-by-id", Status::Survived);
        by_id.result.as_mut().unwrap().mode = Some(AuthoredMutantMode::Overlay);
        let mut by_mutant_id = authored("ov-by-mutant", Status::Survived);
        by_mutant_id.result.as_mut().unwrap().mode = Some(AuthoredMutantMode::Overlay);
        let mut no_runtime = authored("type-only", Status::DoesNotApply);
        no_runtime.reason = Some(AuthoredNotAppliedReason::NoRuntimeChange);

        let mut report = report(vec![mutant("m1", MutantStatus::Survived)]);
        report.authored = Some(fallow_output::MutationAuthoredOutput::new(vec![
            by_id,
            by_mutant_id,
            no_runtime,
        ]));
        let summary = report.summary;

        apply_mutation_verdicts(
            &mut report,
            &document(&["ov-by-id", "ov-by-mutant-mutant", "type-only"]),
        )
        .unwrap();

        let authored = report.authored.as_ref().unwrap();
        assert_eq!(authored.mutants[0].status, Status::Equivalent);
        assert_eq!(
            authored.mutants[0].result.as_ref().and_then(|r| r.mode),
            Some(AuthoredMutantMode::Overlay)
        );
        assert_eq!(authored.mutants[1].status, Status::Equivalent);
        assert_eq!(authored.mutants[2].status, Status::DoesNotApply);
        assert_eq!(
            authored.mutants[2].reason,
            Some(AuthoredNotAppliedReason::NoRuntimeChange)
        );
        assert_eq!(report.summary, summary);
        let join = report.verdicts.as_ref().unwrap();
        assert_eq!(join.applied, ["ov-by-id", "ov-by-mutant-mutant"]);
        assert_eq!(join.deferred, ["type-only"]);
    }
}
