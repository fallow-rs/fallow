//! The type check before the tests, from the scheduler to the report facts.

use std::path::Path;
use std::sync::PoisonError;

use fallow_engine::mutation::MutationPlan;
use fallow_output::{
    MutantEquivalenceHint, MutantResult, MutationCompletion, MutationKillMatrixStatus,
    MutationSummary, MutationTypecheckOutput, MutationTypecheckSkipReason,
};
use fallow_types::mutation_typecheck::TypecheckMode;

use super::matrix_tests::all_failed;
use super::*;
use crate::mutation::kill_matrix;
use crate::mutation::report::mutant_results;
use crate::mutation::scheduler::ScheduleConfigFlags;
use crate::mutation::typecheck::tests::plan_with;
use crate::mutation::typecheck_precheck::{TypecheckPrecheck, typecheck_after_tests};
use crate::type_aware::{TypecheckFile, TypecheckOutcome, Typechecker};

type Answer = dyn Fn(usize, &str) -> Result<TypecheckOutcome, String> + Send + Sync;

/// A checker that answers each mutant id from a closure. The closure gets
/// the number of earlier requests.
struct FakeChecker {
    answer: Box<Answer>,
    /// The mutant ids of each request.
    requests: Mutex<Vec<Vec<String>>>,
}

impl FakeChecker {
    fn new(
        answer: impl Fn(usize, &str) -> Result<TypecheckOutcome, String> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            answer: Box::new(answer),
            requests: Mutex::default(),
        })
    }

    fn requests(&self) -> Vec<Vec<String>> {
        self.requests.lock().unwrap().clone()
    }
}

impl Typechecker for FakeChecker {
    fn discover(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }

    fn check(
        &self,
        _: &Path,
        files: &[TypecheckFile],
    ) -> Result<Vec<(String, TypecheckOutcome)>, String> {
        let ids: Vec<String> = files
            .iter()
            .flat_map(|file| file.mutants.iter().map(|mutant| mutant.id.clone()))
            .collect();
        let earlier = {
            let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
            requests.push(ids.clone());
            requests.len() - 1
        };
        ids.into_iter()
            .map(|id| (self.answer)(earlier, &id).map(|outcome| (id, outcome)))
            .collect()
    }
}

/// `m1` in `src/one.ts` and `m2` in `src/two.ts`. In the standard dry run,
/// `m2` has the longer tests.
fn two_files() -> MutationPlan {
    let mut plan = plan_with(&["src/zero.ts", "src/one.ts", "src/two.ts"]);
    plan.mutants.remove(0);
    plan
}

/// Each mutant survives its tests.
fn surviving() -> FakeSpawner {
    FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ))
}

struct Finished {
    results: Vec<MutantResult>,
    typecheck: MutationTypecheckOutput,
    findings: Vec<String>,
    outcome: ScheduleOutcome,
}

impl Finished {
    fn result(&self, id: &str) -> &MutantResult {
        self.results
            .iter()
            .find(|result| result.location.mutant_id == id)
            .unwrap()
    }
}

/// Runs `m1` and `m2` in `mode`, one mutant in each request before the
/// tests.
fn run_in(
    mode: TypecheckMode,
    spawner: &FakeSpawner,
    checker: &Arc<FakeChecker>,
    base: ScheduleConfig,
) -> Finished {
    let mutation_plan = two_files();
    let root = Path::new("/project");
    let precheck = (mode == TypecheckMode::All).then(|| {
        Arc::new(
            TypecheckPrecheck::new(Arc::clone(checker) as _, root, &mutation_plan)
                .with_request_mutants(1),
        )
    });
    let config = ScheduleConfig {
        precheck: precheck.clone().map(|precheck| precheck as _),
        ..base
    };
    let outcome = run_schedule(spawner, &plan(&["m1", "m2"]), &config).expect("run");
    let mut results = mutant_results(&mutation_plan, Some(&outcome));
    let (step, finding) = typecheck_after_tests(
        mode,
        precheck.as_deref(),
        (checker.as_ref(), root, &mutation_plan),
        &mut results,
    );
    Finished {
        results,
        typecheck: step.output.expect("a type check"),
        findings: finding
            .into_iter()
            .chain(step.finding)
            .map(|finding| finding.code)
            .collect(),
        outcome,
    }
}

fn runs_of(spawner: &FakeSpawner, id: &str) -> usize {
    spawner
        .runs()
        .iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some(id))
        .count()
}

/// `m1` does not type-check, and `m2` does.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the answer of a FakeChecker can be an error"
)]
fn m1_breaks(_: usize, id: &str) -> Result<TypecheckOutcome, String> {
    Ok(if id == "m1" {
        TypecheckOutcome::CompileError(vec![2322])
    } else {
        TypecheckOutcome::Compiles
    })
}

#[test]
fn a_mutant_that_does_not_type_check_runs_no_test_in_the_all_mode_only() {
    let (all_spawner, all_checker) = (surviving(), FakeChecker::new(m1_breaks));
    let all = run_in(TypecheckMode::All, &all_spawner, &all_checker, config(1));
    let broken = all.result("m1");
    assert_eq!(broken.status, MutantStatus::CompileError);
    assert_eq!(broken.type_error_codes, vec![2322]);
    assert_eq!(broken.covering_tests, vec![tid("t1")]);
    assert_eq!(broken.duration_ms, None);
    assert_eq!(runs_of(&all_spawner, "m1"), 0);
    assert_eq!(all.typecheck.mode, Some(TypecheckMode::All));
    assert_eq!(all.typecheck.prechecked, Some(2));
    assert_eq!(all.typecheck.compile_errors_before_tests, Some(1));
    assert_eq!(all.typecheck.unchecked_before_tests, Some(0));
    assert_eq!(all.typecheck.compile_errors, 0);

    let (spawner, checker) = (surviving(), FakeChecker::new(m1_breaks));
    let survivors = run_in(TypecheckMode::Survivors, &spawner, &checker, config(1));
    assert_eq!(survivors.result("m1").status, MutantStatus::CompileError);
    assert_eq!(runs_of(&spawner, "m1"), 2, "the first run and its retry");
    assert_eq!(survivors.typecheck.compile_errors, 1);
    assert_eq!(survivors.typecheck.prechecked, None);
    assert_eq!(checker.requests(), [["m1", "m2"]]);
}

/// The report must not count a mutant without a test run as a mutant that
/// ran. In the `Survivors` mode, the same mutant ran its tests.
#[test]
fn a_mutant_that_is_rejected_before_its_tests_is_not_an_executed_mutant() {
    for (mode, executed) in [(TypecheckMode::All, 1), (TypecheckMode::Survivors, 2)] {
        let run = run_in(mode, &surviving(), &FakeChecker::new(m1_breaks), config(1));
        let counts = MutationSummary::from_results(&run.results).counts;
        assert_eq!(counts.compile_error, 1, "{mode:?}");
        assert_eq!(counts.executed(), executed, "{mode:?}");
    }
}

/// `t1` and `t2` both kill `m2`, so each looks redundant. `t1` also covers
/// `m1`, which runs no test, so no run shows whether `t1` alone kills it.
/// The matrix is then incomplete and names no redundant test.
#[test]
fn a_mutant_that_is_rejected_before_its_tests_gives_no_complete_kill_evidence() {
    let matrix = |checker: &Arc<FakeChecker>| {
        let spawner = FakeSpawner::new(script(|_| standard_dry(), |_, run| Ok(all_failed(run))));
        let mut config = config(1);
        config.flags = config.flags.with(ScheduleConfigFlags::KILL_MATRIX);
        let run = run_in(TypecheckMode::All, &spawner, checker, config);
        let matrix = kill_matrix::build(
            &kill_matrix::Mode::Full { duplicate_ids: &[] },
            &run.results,
            &[],
            &MutationCompletion::from_reasons(Vec::new()),
            &[],
            Some(&run.outcome.test_files),
        );
        (run, matrix)
    };
    let (rejected, incomplete) = matrix(&FakeChecker::new(m1_breaks));
    assert!(!rejected.result("m1").kill_matrix_complete);
    assert!(rejected.result("m2").kill_matrix_complete);
    assert_eq!(incomplete.status, MutationKillMatrixStatus::Incomplete);
    assert_eq!(incomplete.reasons, ["incomplete-mutant-results"]);
    assert!(incomplete.candidates.is_empty(), "{incomplete:?}");

    let (_, complete) = matrix(&FakeChecker::new(|_, _| Ok(TypecheckOutcome::Compiles)));
    assert_eq!(complete.status, MutationKillMatrixStatus::Complete);
    assert_eq!(complete.candidates, [tid("t2")]);
}

#[test]
fn a_survivor_that_type_checks_before_its_tests_is_not_checked_again() {
    let checker = FakeChecker::new(|_, id| {
        Ok(if id == "m1" {
            TypecheckOutcome::Hinted(MutantEquivalenceHint::TypeNonNullish)
        } else {
            TypecheckOutcome::Compiles
        })
    });
    let spawner = surviving();
    let all = run_in(TypecheckMode::All, &spawner, &checker, config(1));
    assert_eq!(
        checker.requests(),
        [["m2"], ["m1"]],
        "each mutant one time, the file with the longer tests first"
    );
    assert_eq!(all.result("m1").status, MutantStatus::Survived);
    assert_eq!(
        all.result("m1").equivalence_hint,
        Some(MutantEquivalenceHint::TypeNonNullish)
    );
    assert_eq!(all.result("m2").status, MutantStatus::Survived);
    assert!(runs_of(&spawner, "m1") > 0 && runs_of(&spawner, "m2") > 0);
    assert_eq!(all.typecheck.survivors, 0);
    assert_eq!(all.typecheck.hinted, 1);
    assert!(all.typecheck.completed);
}

#[test]
fn a_mutant_that_the_checker_cannot_check_runs_its_tests() {
    let checker = FakeChecker::new(|_, id| {
        Ok(if id == "m1" {
            TypecheckOutcome::Unchecked(MutationTypecheckSkipReason::NoProject)
        } else {
            TypecheckOutcome::Compiles
        })
    });
    let spawner = surviving();
    let all = run_in(TypecheckMode::All, &spawner, &checker, config(1));
    assert_eq!(all.result("m1").status, MutantStatus::Survived);
    assert_eq!(runs_of(&spawner, "m1"), 2);
    assert_eq!(all.typecheck.prechecked, Some(1));
    assert_eq!(all.typecheck.unchecked_before_tests, Some(1));
    assert_eq!(all.typecheck.survivors, 1);
    assert_eq!(all.typecheck.skipped.len(), 1);
    assert!(all.findings.is_empty(), "{:?}", all.findings);
}

/// The request of `m2` works. The companion exits in the request of `m1`,
/// so `m1` gets the status of a run that checks only the survivors.
#[test]
fn a_companion_that_exits_before_the_tests_leaves_the_check_of_the_survivors() {
    let checker = FakeChecker::new(|earlier, id| {
        if earlier == 1 {
            return Err("the companion exited with code 1".to_owned());
        }
        m1_breaks(earlier, id)
    });
    let spawner = surviving();
    let all = run_in(TypecheckMode::All, &spawner, &checker, config(1));
    assert_eq!(checker.requests(), [["m2"], ["m1"], ["m1"]]);
    assert_eq!(runs_of(&spawner, "m1"), 2);
    let survivors = run_in(
        TypecheckMode::Survivors,
        &surviving(),
        &FakeChecker::new(m1_breaks),
        config(1),
    );
    for id in ["m1", "m2"] {
        assert_eq!(all.result(id).status, survivors.result(id).status, "{id}");
    }
    assert_eq!(all.findings, ["typecheck-before-tests-failed"]);
    assert!(all.typecheck.completed);
    assert_eq!(all.typecheck.unchecked_before_tests, Some(1));
}

#[test]
fn the_check_before_the_tests_stops_at_the_end_of_the_time_budget() {
    let clock = FakeClock::new();
    let ticking = Arc::clone(&clock);
    let checker = FakeChecker::new(move |earlier, id| {
        ticking.advance(Duration::from_secs(60));
        m1_breaks(earlier, id)
    });
    let spawner = surviving();
    let all = run_in(
        TypecheckMode::All,
        &spawner,
        &checker,
        budgeted_config(&clock, Duration::from_secs(30)),
    );
    assert_eq!(checker.requests(), [["m2"]]);
    assert_eq!(all.result("m1").status, MutantStatus::Pending);
    assert_eq!(all.typecheck.unchecked_before_tests, Some(1));
}

/// `FakeCache` holds a result for `m1`. A `compile_error` gets no cache key,
/// so a later run checks the mutant again.
#[test]
fn a_stored_result_is_not_checked_and_a_compile_error_is_not_stored() {
    let checker = FakeChecker::new(|_, _| Ok(TypecheckOutcome::CompileError(vec![2322])));
    let spawner = surviving();
    let cached = ScheduleConfig {
        cache: Some(Arc::new(FakeCache::default()) as Arc<dyn ResultLookup>),
        ..config(1)
    };
    let all = run_in(TypecheckMode::All, &spawner, &checker, cached);
    assert_eq!(checker.requests(), [["m2"]]);
    assert!(all.result("m1").cached);
    assert_eq!(all.result("m2").status, MutantStatus::CompileError);
    assert!(all.outcome.cache_keys.is_empty());
    assert!(spawner.runs().is_empty());
}
