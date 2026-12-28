//! The type check of the mutants after their tests
//! (`fallow mutation --typecheck`).
//!
//! The check runs after the tests and reads the survivors and the authored
//! mutants of `--mutants`. An authored mutant that does not type-check gets
//! `compile_error` whatever its test status, and the report lists it as one
//! that does not apply. A survivor
//! whose mutated file does not type-check becomes `compile_error`, which the
//! score does not count. A survivor that removes an optional-chaining link
//! or a nullish fallback (`a ?? b` to `a`) from a receiver whose declared
//! type excludes nullish values keeps the
//! status `survived` and gets an advisory `equivalence_hint`. A survivor that
//! the checker cannot check keeps the status `survived`.
//!
//! With `--typecheck=all`, `typecheck_precheck` checks the mutants before
//! their tests. This check then reads only the survivors without a result.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use fallow_engine::mutation::{AuthoredBinding, MutationPlan, is_component_file};
use fallow_output::{
    MutantResult, MutantStatus, MutationRunFinding, MutationTypecheckOutput, MutationTypecheckSkip,
    MutationTypecheckSkipReason,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::typecheck_precheck::PrecheckRecord;
use crate::type_aware::{TypecheckFile, TypecheckMutant, TypecheckOutcome};

/// The survivors of one run, split by what the checker can read.
pub struct SurvivorRequest {
    /// The request files: the survivors in files that the checker can read,
    /// grouped by file in plan order.
    pub files: Vec<TypecheckFile>,
    /// The outcomes of the survivors in component files. The checker cannot
    /// read a Vue, Svelte or Astro file, so these survivors are not sent.
    pub unsupported: Vec<(String, TypecheckOutcome)>,
}

impl SurvivorRequest {
    /// The number of survivors, sent or not.
    pub fn survivors(&self) -> usize {
        self.files
            .iter()
            .map(|file| file.mutants.len())
            .sum::<usize>()
            + self.unsupported.len()
    }

    /// Leaves out each mutant that the check before the tests decided.
    fn leave_out(&mut self, before: &PrecheckRecord) {
        for file in &mut self.files {
            file.mutants.retain(|mutant| !before.decided(&mutant.id));
        }
        self.files.retain(|file| !file.mutants.is_empty());
    }
}

/// True for a mutant that the check reads: a survivor, or an authored mutant
/// of any status. An authored edit that does not type-check does not apply,
/// also when a test killed it, so the report of the edit does not depend on
/// the tests.
pub(super) fn is_checked(result: &MutantResult) -> bool {
    result.status == MutantStatus::Survived || result.location.operator == "authored"
}

fn push_mutant<'a>(
    files: &mut Vec<TypecheckFile>,
    index_of: &mut FxHashMap<&'a str, usize>,
    file: &'a str,
    digest: &str,
    mutant: TypecheckMutant,
) {
    if let Some(&index) = index_of.get(file) {
        files[index].mutants.push(mutant);
        return;
    }
    index_of.insert(file, files.len());
    files.push(TypecheckFile {
        path: file.to_owned(),
        source_sha256: digest.to_owned(),
        mutants: vec![mutant],
    });
}

/// Splits the survivors of `results` into the request files and the
/// component survivors. `results` is in plan order.
pub fn survivor_request(plan: &MutationPlan, results: &[MutantResult]) -> SurvivorRequest {
    let digests: FxHashMap<&str, &str> = plan
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.source_sha256.as_str()))
        .collect();
    let mut request = SurvivorRequest {
        files: Vec::new(),
        unsupported: Vec::new(),
    };
    let mut index_of: FxHashMap<&str, usize> = FxHashMap::default();
    for (planned, result) in plan.mutants.iter().zip(results) {
        if !is_checked(result) {
            continue;
        }
        let Some(digest) = digests.get(planned.file.as_str()) else {
            continue;
        };
        if is_component_file(&planned.file) {
            request.unsupported.push((
                planned.mutant.id.as_str().to_owned(),
                TypecheckOutcome::Unchecked(MutationTypecheckSkipReason::UnsupportedFile),
            ));
            continue;
        }
        let mutant = TypecheckMutant {
            id: planned.mutant.id.as_str().to_owned(),
            start: planned.mutant.span.0,
            end: planned.mutant.span.1,
            replacement: planned.mutant.replacement.clone(),
        };
        push_mutant(
            &mut request.files,
            &mut index_of,
            planned.file.as_str(),
            digest,
            mutant,
        );
    }
    request
}

/// Builds a separate type-check request for the selected whole-file overlay
/// edits of `plan`. Isolating overlay edits from [`survivor_request`] keeps
/// scored survivor results, `typecheck` counts, and run `completion` unchanged
/// if an overlay type-check fails.
pub fn overlay_request(
    plan: &MutationPlan,
    selected_ids: &[String],
    kill_matrix_targets: bool,
) -> Vec<TypecheckFile> {
    if kill_matrix_targets {
        return Vec::new();
    }
    let selected: FxHashSet<&str> = selected_ids.iter().map(String::as_str).collect();
    let mut files = Vec::new();
    let mut index_of: FxHashMap<&str, usize> = FxHashMap::default();
    for outcome in &plan.authored {
        let AuthoredBinding::Overlay(overlay) = &outcome.binding else {
            continue;
        };
        if !selected.is_empty() && !selected.contains(overlay.id.as_str()) {
            continue;
        }
        let Some(digest) = outcome.source_sha256.as_deref() else {
            continue;
        };
        if is_component_file(&outcome.file) {
            continue;
        }
        let mutant = TypecheckMutant {
            id: overlay.id.as_str().to_owned(),
            start: overlay.region.0,
            end: overlay.region.1,
            replacement: overlay.replacement.clone(),
        };
        push_mutant(
            &mut files,
            &mut index_of,
            outcome.file.as_str(),
            digest,
            mutant,
        );
    }
    files
}

/// Applies the checker outcomes to `results` and returns the summary. Only a
/// `survived` or switch-authored mutant can change: a compile error sets
/// `compile_error` and the diagnostic codes, and a type hint sets
/// `equivalence_hint` without a change of the status.
pub fn apply_outcomes(
    results: &mut [MutantResult],
    outcomes: Vec<(String, TypecheckOutcome)>,
) -> MutationTypecheckOutput {
    let mut by_id: FxHashMap<String, TypecheckOutcome> = outcomes.into_iter().collect();
    let mut output = MutationTypecheckOutput {
        completed: true,
        survivors: by_id.len(),
        ..MutationTypecheckOutput::default()
    };
    let mut skipped = BTreeMap::new();
    for result in results.iter_mut() {
        if !is_checked(result) {
            continue;
        }
        let Some(outcome) = by_id.remove(&result.location.mutant_id) else {
            continue;
        };
        match outcome {
            TypecheckOutcome::Compiles => output.checked += 1,
            TypecheckOutcome::CompileError(codes) => {
                output.checked += 1;
                output.compile_errors += 1;
                result.status = MutantStatus::CompileError;
                result.type_error_codes = codes;
                result.equivalence_hint = None;
            }
            TypecheckOutcome::Hinted(hint) => {
                output.checked += 1;
                output.hinted += 1;
                result.equivalence_hint = Some(hint);
            }
            TypecheckOutcome::Unchecked(reason) => *skipped.entry(reason).or_insert(0) += 1,
        }
    }
    output.skipped = skipped
        .into_iter()
        .map(|(reason, count)| MutationTypecheckSkip { reason, count })
        .collect();
    output
}

/// The summary and the finding of a type check that failed. The survivors keep
/// the status `survived`. The `unsupported` component survivors did not
/// depend on the companion, so the summary still counts them.
pub fn failed_output(
    survivors: usize,
    unsupported: usize,
    message: &str,
) -> (MutationTypecheckOutput, MutationRunFinding) {
    let skipped = if unsupported == 0 {
        Vec::new()
    } else {
        vec![MutationTypecheckSkip {
            reason: MutationTypecheckSkipReason::UnsupportedFile,
            count: unsupported,
        }]
    };
    (
        MutationTypecheckOutput {
            completed: false,
            survivors,
            skipped,
            ..MutationTypecheckOutput::default()
        },
        MutationRunFinding {
            code: "typecheck-failed".to_owned(),
            message: format!(
                "the type check of the survivors failed, so the survivors keep the status survived: {message}"
            ),
            mutant_id: None,
            stderr_tail: None,
        },
    )
}

/// The result of the survivor type check of one run.
pub struct TypecheckStep {
    /// The summary, `None` when the run did not check the survivors.
    pub output: Option<MutationTypecheckOutput>,
    /// The finding of a failed check.
    pub finding: Option<MutationRunFinding>,
    /// The wall time of the check.
    pub elapsed: Duration,
}

/// The result of the isolated type check of whole-file overlay edits.
pub struct OverlayTypecheckStep {
    /// The mutant ids of the whole-file overlay edits that failed the check.
    pub compile_errors: FxHashSet<String>,
    /// The finding when the overlay type check failed. Recorded in `errors`
    /// without changing scored `typecheck` counts or `completion`.
    pub finding: Option<MutationRunFinding>,
    /// The wall time of the check.
    pub elapsed: Duration,
}

/// Type-checks the survivors of `results` when there is a `checker`, and
/// applies the outcomes. A mutant that the check `before` the tests decided
/// is not checked again. After a failed check, `results` is unchanged and the
/// step has a finding.
pub fn typecheck_survivors(
    checker: Option<&dyn crate::type_aware::Typechecker>,
    root: &Path,
    plan: &MutationPlan,
    before: Option<&PrecheckRecord>,
    results: &mut [MutantResult],
) -> TypecheckStep {
    let started = Instant::now();
    let Some(checker) = checker else {
        return TypecheckStep {
            output: None,
            finding: None,
            elapsed: Duration::ZERO,
        };
    };
    let mut request = survivor_request(plan, results);
    if let Some(before) = before {
        request.leave_out(before);
    }
    let survivors = request.survivors();
    let (output, finding) = match if request.files.is_empty() {
        Ok(Vec::new())
    } else {
        checker.check(root, &request.files)
    } {
        Ok(mut outcomes) => {
            outcomes.extend(request.unsupported);
            (apply_outcomes(results, outcomes), None)
        }
        Err(error) => {
            let (output, finding) = failed_output(survivors, request.unsupported.len(), &error);
            (output, Some(finding))
        }
    };
    TypecheckStep {
        output: Some(output),
        finding,
        elapsed: started.elapsed(),
    }
}

/// Collects the mutant ids of the overlay edits whose checker outcome is
/// `CompileError`.
pub fn overlay_compile_errors(outcomes: Vec<(String, TypecheckOutcome)>) -> FxHashSet<String> {
    outcomes
        .into_iter()
        .filter_map(|(id, outcome)| {
            matches!(outcome, TypecheckOutcome::CompileError(_)).then_some(id)
        })
        .collect()
}

/// Type-checks the selected whole-file overlay edits of `plan` in a separate
/// sidecar call so a failure never discards scored survivor checks or marks
/// `completion` as `partial`.
pub fn typecheck_overlays(
    checker: Option<&dyn crate::type_aware::Typechecker>,
    root: &Path,
    plan: &MutationPlan,
    selected_ids: &[String],
    kill_matrix_targets: bool,
) -> OverlayTypecheckStep {
    let started = Instant::now();
    let Some(checker) = checker else {
        return OverlayTypecheckStep {
            compile_errors: FxHashSet::default(),
            finding: None,
            elapsed: Duration::ZERO,
        };
    };
    let files = overlay_request(plan, selected_ids, kill_matrix_targets);
    if files.is_empty() {
        return OverlayTypecheckStep {
            compile_errors: FxHashSet::default(),
            finding: None,
            elapsed: Duration::ZERO,
        };
    }
    let (compile_errors, finding) = match checker.check(root, &files) {
        Ok(outcomes) => (overlay_compile_errors(outcomes), None),
        Err(_) => (
            FxHashSet::default(),
            Some(MutationRunFinding {
                code: "overlay-typecheck-failed".to_owned(),
                message: "the type check of the whole-file overlay edits failed, so the overlay edits keep their test status".to_owned(),
                mutant_id: None,
                stderr_tail: None,
            }),
        ),
    };
    OverlayTypecheckStep {
        compile_errors,
        finding,
        elapsed: started.elapsed(),
    }
}

#[cfg(test)]
pub mod tests {
    use fallow_engine::mutation::{
        Mutant, MutantDisposition, MutantId, MutationPlanCounts, Operator, PlannedFile,
        PlannedMutant,
    };
    use fallow_output::{MutantEquivalenceHint, MutantLocation, MutationSummary};

    use super::*;

    pub fn plan_with(paths: &[&str]) -> MutationPlan {
        MutationPlan {
            id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
            equivalents: Vec::new(),
            files: paths
                .iter()
                .map(|path| PlannedFile {
                    path: (*path).to_owned(),
                    source_sha256: "ab".repeat(32),
                    instrumented_code: String::new(),
                    static_test_files: Vec::new(),
                })
                .collect(),
            mutants: paths
                .iter()
                .enumerate()
                .map(|(index, path)| PlannedMutant {
                    mutant: Mutant {
                        id: MutantId(format!("m{index}")),
                        operator: Operator::StringLiteral,
                        span: (0, 1),
                        line: 1,
                        column: 0,
                        original: "\"a\"".to_owned(),
                        replacement: "\"\"".to_owned(),
                        enclosing_function: None,
                        change: fallow_mutation::MutantChange::new("<string>", "\"\""),
                        in_logger_call: false,
                    },
                    file: (*path).to_owned(),
                    rank: None,
                    disposition: MutantDisposition::Planned,
                    function: None,
                    test_reach: None,
                    constant_parameter: false,
                    in_diff: false,
                })
                .collect(),
            test_files: Vec::new(),
            reach_files: Vec::new(),
            test_file_reach: BTreeMap::new(),
            support_files: Vec::new(),
            counts: MutationPlanCounts::default(),
            no_test_files: false,
            framework_config_checked: false,
            probes: None,
            config_support_files: Vec::new(),
            setup_support_files: Vec::new(),
            imports_root_manifest: false,
            content_files: Vec::new(),
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            reverts_skipped: Vec::new(),
            skipped_tests: Vec::new(),
            changed_test_files: Vec::new(),
            authored: Vec::new(),
            overlay_sources: BTreeMap::new(),
            overlay_file_test_files: BTreeMap::new(),
            server_fn_imports: BTreeMap::new(),
        }
    }

    pub fn result(id: &str, status: MutantStatus) -> MutantResult {
        MutantResult {
            location: MutantLocation {
                mutant_id: id.to_owned(),
                file: "src/a.ts".to_owned(),
                line: 1,
                column: 1,
                span: (0, 1),
                operator: "string-literal".to_owned(),
                function: None,
                function_line: None,
                function_span: None,
                rank: None,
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
            covering_tests: vec!["src/a.test.ts > a".to_owned()],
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

    #[test]
    fn a_hinted_survivor_stays_survived_and_keeps_its_score() {
        let mut results = vec![
            result("killed", MutantStatus::Killed),
            result("hinted", MutantStatus::Survived),
            result("compiles", MutantStatus::Survived),
        ];
        let before = MutationSummary::from_results(&results);
        let output = apply_outcomes(
            &mut results,
            vec![
                (
                    "hinted".to_owned(),
                    TypecheckOutcome::Hinted(MutantEquivalenceHint::TypeNonNullish),
                ),
                ("compiles".to_owned(), TypecheckOutcome::Compiles),
            ],
        );
        assert_eq!(output.survivors, 2);
        assert_eq!(output.checked, 2);
        assert_eq!(output.hinted, 1);
        assert_eq!(output.compile_errors, 0);
        assert_eq!(results[1].status, MutantStatus::Survived);
        assert_eq!(
            results[1].equivalence_hint,
            Some(MutantEquivalenceHint::TypeNonNullish)
        );
        assert_eq!(results[2].equivalence_hint, None);
        let after = MutationSummary::from_results(&results);
        assert_eq!(after.counts.equivalent, 0);
        assert_eq!(after.counts.survived, before.counts.survived);
        assert_eq!(after.score, before.score);
    }

    /// A mutant that does not type-check is not a survivor, so it loses a
    /// hint that the plan gave it.
    #[test]
    fn a_killed_authored_mutant_that_does_not_type_check_gets_a_compile_error() {
        let mut killed = result("authored", MutantStatus::Killed);
        killed.location.operator = "authored".to_owned();
        let operator = result("operator", MutantStatus::Killed);
        let mut results = vec![killed, operator];
        apply_outcomes(
            &mut results,
            vec![
                (
                    "authored".to_owned(),
                    TypecheckOutcome::CompileError(vec![2322]),
                ),
                (
                    "operator".to_owned(),
                    TypecheckOutcome::CompileError(vec![2322]),
                ),
            ],
        );
        assert_eq!(results[0].status, MutantStatus::CompileError);
        assert_eq!(
            results[1].status,
            MutantStatus::Killed,
            "a killed operator mutant stays"
        );
    }

    #[test]
    fn a_compile_error_removes_the_hint_of_the_survivor() {
        let mut broken = result("broken", MutantStatus::Survived);
        broken.equivalence_hint = Some(MutantEquivalenceHint::ConstantParameter);
        let mut results = vec![broken];
        apply_outcomes(
            &mut results,
            vec![(
                "broken".to_owned(),
                TypecheckOutcome::CompileError(vec![2322]),
            )],
        );
        assert_eq!(results[0].status, MutantStatus::CompileError);
        assert_eq!(results[0].equivalence_hint, None);
    }

    #[test]
    fn a_survivor_that_does_not_type_check_leaves_the_score() {
        let mut results = vec![
            result("killed", MutantStatus::Killed),
            result("compiles", MutantStatus::Survived),
            result("broken", MutantStatus::Survived),
            result("loose", MutantStatus::Survived),
        ];
        assert_eq!(MutationSummary::from_results(&results).score, Some(0.25));
        let output = apply_outcomes(
            &mut results,
            vec![
                ("compiles".to_owned(), TypecheckOutcome::Compiles),
                (
                    "broken".to_owned(),
                    TypecheckOutcome::CompileError(vec![2322]),
                ),
                (
                    "loose".to_owned(),
                    TypecheckOutcome::Unchecked(MutationTypecheckSkipReason::NoProject),
                ),
            ],
        );
        assert_eq!(
            output,
            MutationTypecheckOutput {
                completed: true,
                survivors: 3,
                checked: 2,
                compile_errors: 1,
                hinted: 0,
                skipped: vec![MutationTypecheckSkip {
                    reason: MutationTypecheckSkipReason::NoProject,
                    count: 1,
                }],
                ..MutationTypecheckOutput::default()
            }
        );
        assert_eq!(results[2].status, MutantStatus::CompileError);
        assert_eq!(results[2].type_error_codes, vec![2322]);
        assert_eq!(results[1].status, MutantStatus::Survived);
        assert_eq!(results[3].status, MutantStatus::Survived);
        let summary = MutationSummary::from_results(&results);
        assert_eq!(summary.counts.compile_error, 1);
        assert_eq!(summary.score, Some(1.0 / 3.0));
        assert_eq!(summary.coverage, Some(1.0));
    }

    #[test]
    fn an_outcome_for_a_mutant_that_did_not_survive_changes_nothing() {
        let mut results = vec![result("killed", MutantStatus::Killed)];
        apply_outcomes(
            &mut results,
            vec![(
                "killed".to_owned(),
                TypecheckOutcome::CompileError(vec![2322]),
            )],
        );
        assert_eq!(results[0].status, MutantStatus::Killed);
        assert!(results[0].type_error_codes.is_empty());
    }

    #[test]
    fn a_component_survivor_is_not_sent_and_gets_its_own_reason() {
        let plan = plan_with(&[
            "src/a.ts",
            "src/store.svelte.ts",
            "src/Button.vue",
            "src/Card.svelte",
            "src/Page.astro",
        ]);
        let results: Vec<MutantResult> = plan
            .mutants
            .iter()
            .map(|planned| {
                let mut survivor = result(planned.mutant.id.as_str(), MutantStatus::Survived);
                survivor.location.file.clone_from(&planned.file);
                survivor
            })
            .collect();
        let request = survivor_request(&plan, &results);
        let sent: Vec<&str> = request
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(sent, vec!["src/a.ts", "src/store.svelte.ts"]);
        let mut results = results;
        let mut outcomes = request.unsupported;
        for planned in &plan.mutants[..2] {
            outcomes.push((
                planned.mutant.id.as_str().to_owned(),
                TypecheckOutcome::Compiles,
            ));
        }
        let output = apply_outcomes(&mut results, outcomes);
        assert_eq!(output.survivors, 5);
        assert_eq!(output.checked, 2);
        assert_eq!(
            output.skipped,
            vec![MutationTypecheckSkip {
                reason: MutationTypecheckSkipReason::UnsupportedFile,
                count: 3,
            }]
        );
    }

    #[test]
    fn only_component_survivors_complete_without_the_companion() {
        let plan = plan_with(&["src/Button.vue"]);
        let mut results = vec![result("m0", MutantStatus::Survived)];
        results[0].location.file = "src/Button.vue".to_owned();
        let step = typecheck_survivors(
            Some(&crate::type_aware::Unavailable),
            Path::new("/nonexistent"),
            &plan,
            None,
            &mut results,
        );
        assert!(step.finding.is_none());
        let output = step.output.expect("a summary");
        assert!(output.completed);
        assert_eq!(output.survivors, 1);
        assert_eq!(output.checked, 0);
        assert_eq!(
            output.skipped,
            vec![MutationTypecheckSkip {
                reason: MutationTypecheckSkipReason::UnsupportedFile,
                count: 1,
            }]
        );
        assert_eq!(results[0].status, MutantStatus::Survived);
    }

    #[test]
    fn a_failed_check_reports_an_finding() {
        let (output, finding) = failed_output(3, 1, "the companion exited with code 1");
        assert!(!output.completed);
        assert_eq!(output.survivors, 3);
        assert_eq!(
            output.skipped,
            vec![MutationTypecheckSkip {
                reason: MutationTypecheckSkipReason::UnsupportedFile,
                count: 1,
            }]
        );
        assert_eq!(finding.code, "typecheck-failed");
        assert!(
            finding
                .message
                .ends_with("the companion exited with code 1")
        );
    }

    #[test]
    fn overlay_typecheck_is_isolated_from_scored_survivor_requests() {
        use fallow_engine::mutation::{AuthoredOutcome, AuthoredOverlay};
        let mut plan = plan_with(&["src/a.ts"]);
        let overlay = |key: &str, file: &str, id: &str| AuthoredOutcome {
            key: key.to_owned(),
            file: file.to_owned(),
            source_sha256: Some("cd".repeat(32)),
            binding: AuthoredBinding::Overlay(AuthoredOverlay {
                id: MutantId(id.to_owned()),
                region: (0, 5),
                replacement: "wrong".to_owned(),
                line: 1,
                column: 0,
                changes_imports: false,
            }),
        };
        plan.authored = vec![
            overlay("same-file", "src/a.ts", "ov-same"),
            overlay("overlay-only", "src/limit.ts", "ov-only"),
        ];
        let results = vec![result("m0", MutantStatus::Survived)];

        let scored = survivor_request(&plan, &results);
        assert_eq!(scored.files.len(), 1);
        assert_eq!(scored.files[0].mutants.len(), 1);
        assert_eq!(scored.files[0].mutants[0].id, "m0");

        let overlays = overlay_request(&plan, &[], false);
        assert_eq!(overlays.len(), 2);
        assert_eq!(overlays[0].path, "src/a.ts");
        assert_eq!(overlays[0].mutants[0].id, "ov-same");
        assert_eq!(overlays[1].path, "src/limit.ts");
        assert_eq!(overlays[1].mutants[0].id, "ov-only");

        let filtered = overlay_request(&plan, &["ov-only".to_owned()], false);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].mutants[0].id, "ov-only");
        assert!(overlay_request(&plan, &[], true).is_empty());

        let errors = overlay_compile_errors(vec![
            (
                "ov-same".to_owned(),
                TypecheckOutcome::CompileError(vec![2322]),
            ),
            (
                "ov-only".to_owned(),
                TypecheckOutcome::Hinted(MutantEquivalenceHint::TypeNonNullish),
            ),
        ]);
        assert!(errors.contains("ov-same"));
        assert!(!errors.contains("ov-only"));
    }

    #[test]
    fn overlay_typecheck_failure_does_not_fail_scored_typecheck() {
        use fallow_engine::mutation::{AuthoredOutcome, AuthoredOverlay};
        let mut plan = plan_with(&["src/Button.vue"]);
        plan.authored = vec![AuthoredOutcome {
            key: "ov".to_owned(),
            file: "src/limit.ts".to_owned(),
            source_sha256: Some("cd".repeat(32)),
            binding: AuthoredBinding::Overlay(AuthoredOverlay {
                id: MutantId("ov-1".to_owned()),
                region: (0, 5),
                replacement: "wrong".to_owned(),
                line: 1,
                column: 0,
                changes_imports: false,
            }),
        }];
        let mut results = vec![result("m0", MutantStatus::Survived)];
        results[0].location.file = "src/Button.vue".to_owned();

        let scored = typecheck_survivors(
            Some(&crate::type_aware::Unavailable),
            Path::new("/nonexistent"),
            &plan,
            None,
            &mut results,
        );
        assert!(scored.finding.is_none());
        let output = scored.output.expect("a summary");
        assert!(output.completed);
        assert_eq!(output.survivors, 1);

        let overlay = typecheck_overlays(
            Some(&crate::type_aware::Unavailable),
            Path::new("/nonexistent"),
            &plan,
            &[],
            false,
        );
        assert!(overlay.compile_errors.is_empty());
        assert_eq!(
            overlay
                .finding
                .as_ref()
                .map(|finding| finding.code.as_str()),
            Some("overlay-typecheck-failed")
        );
    }
}
