use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;
use Run::{ErrorKill, Kill, Pass, Timeout};
use fallow_output::MutantStatus::{self, Flaky, Killed, Survived};

use super::load_resilience_tests::error_kill;

/// The result of one run of a mutant, with its killing test.
#[derive(Clone, Copy)]
enum Run {
    Pass,
    Kill(&'static str),
    /// A kill with an error that is not an assertion, in a slow run. It must
    /// repeat before it counts.
    ErrorKill(&'static str),
    Timeout,
}

/// The runs of one mutant, in order. The last entry repeats.
type Runs = (&'static str, &'static [Run]);

struct Case {
    outcome: ScheduleOutcome,
    /// The count of runs of each mutant.
    runs: BTreeMap<String, usize>,
    /// The mutants in the journal after the run.
    journaled: Vec<String>,
    /// The mutants that ran again while the journal had them.
    reran_from_journal: Vec<String>,
}

const T1: &str = "test/a.test.ts::t1";
const T2: &str = "test/a.test.ts::t2";
/// The test of the second file, which covers only m3.
const OTHER_FILE: &str = "test/b.test.ts::t3";

/// Runs `mutants` with `workers` workers. In the first file, t1 covers m1 and m2,
/// and t2 covers only m2, so a kill of m1 by t2 comes from the wide retry.
fn run_case(workers: usize, mutants: &'static [Runs]) -> Case {
    run_configured(config(workers), mutants, |_, _| {})
}

/// [`run_case`] with a config. Each run calls `on_run` with `true` for a control
/// run, and with the count of runs of each mutant.
fn run_configured(
    cfg: ScheduleConfig,
    mutants: &'static [Runs],
    on_run: impl Fn(bool, &BTreeMap<String, usize>) + Send + Sync + 'static,
) -> Case {
    let counts: Arc<Mutex<BTreeMap<String, usize>>> = Arc::default();
    let (seen, before_control) = (Arc::clone(&counts), Arc::clone(&counts));
    let on_run = Arc::new(on_run);
    let on_control = Arc::clone(&on_run);
    // Only t2 covers m4.
    let t2_needs_t1 = mutants.iter().any(|(id, _)| *id == "m4");
    let journal = Arc::new(FakeJournal::default());
    let journal_now = Arc::clone(&journal);
    let reran: Arc<Mutex<Vec<String>>> = Arc::default();
    let reran_now = Arc::clone(&reran);
    let spawner = FakeSpawner::new(script(
        move |_| {
            let mut dry = standard_dry();
            dry.tests.push(DryTest {
                test_id: OTHER_FILE.to_owned(),
                file: "test/b.test.ts".to_owned(),
                ..test("t3", 1.0, TestStatus::Pass)
            });
            dry.hits
                .insert(OTHER_FILE.to_owned(), vec!["m3".to_owned()]);
            if t2_needs_t1 {
                dry.hits
                    .insert(T2.to_owned(), vec!["m2".to_owned(), "m4".to_owned()]);
            }
            dry
        },
        move |_, run| {
            let id = run.mutant_id.clone().unwrap();
            let runs = count_run(&seen, &id);
            on_run(false, &runs);
            let index = runs[&id] - 1;
            if journal_now.ids().contains(&id) {
                reran_now.lock().unwrap().push(id.clone());
            }
            let (_, history) = mutants.iter().find(|(name, _)| *name == id).unwrap();
            Ok(match history[index.min(history.len() - 1)] {
                Pass => run_result(run, RunStatus::Survived, None),
                Kill(killer) => run_result(run, RunStatus::Killed, Some(killer)),
                ErrorKill(killer) => error_kill(run, killer, 1_000_000.0),
                Timeout => return Err(LinkFault::Timeout),
            })
        },
    ))
    .with_control(move |_, run| {
        on_control(true, &before_control.lock().unwrap());
        Ok(if t2_needs_t1 && run.test_ids == [T2] {
            t2_fails_in_control(run)
        } else {
            default_control(run)
        })
    });
    let cfg = ScheduleConfig {
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..cfg
    };
    let ids: Vec<&str> = mutants.iter().map(|(id, _)| *id).collect();
    let outcome = run_schedule(&spawner, &plan(&ids), &cfg).unwrap();
    let mut journaled = journal.ids();
    journaled.sort();
    journaled.dedup();
    let runs = counts.lock().unwrap().clone();
    Case {
        outcome,
        runs,
        journaled,
        reran_from_journal: reran.lock().unwrap().clone(),
    }
}

/// Counts one run of the mutant `id`, and gives the counts of each mutant.
fn count_run(counts: &Mutex<BTreeMap<String, usize>>, id: &str) -> BTreeMap<String, usize> {
    let mut counts = counts.lock().unwrap();
    *counts.entry(id.to_owned()).or_insert(0) += 1;
    counts.clone()
}

impl Case {
    fn check(&self, id: &str, status: MutantStatus, runs: usize) {
        assert!(self.reran_from_journal.is_empty());
        let result = &self.outcome.results[id];
        assert_eq!(result.status(), status, "{id}");
        assert_eq!(self.runs[id], runs, "{id}");
        let kept = matches!(status, Killed | Survived) && {
            // A survivor that lost a late kill is no stored result.
            status == Killed || runs < 3
        };
        assert_eq!(self.journaled.iter().any(|entry| entry == id), kept, "{id}");
        assert_eq!(self.outcome.cache_keys.contains_key(id), kept, "{id}");
        if status == Killed {
            assert!(result.killed_by().is_some(), "{id}");
        }
    }
}

/// m1 survives its first run, and t2 kills it in the retry. In the first run, m2
/// has a kill by t1 of the same file, and m3 a kill by a test of another file.
const LATE_KILL_IS_WRONG: &[Runs] = &[
    ("m1", &[Pass, Kill(T2), Pass]),
    ("m2", &[Kill(T1), Pass]),
    ("m3", &[Kill(OTHER_FILE), Pass]),
];

#[test]
fn a_late_kill_that_does_not_repeat_makes_the_other_kills_of_its_file_doubtful() {
    let case = run_case(2, LATE_KILL_IS_WRONG);
    case.check("m1", Survived, 3);
    case.check("m2", Flaky, 2);
    case.check("m3", Killed, 1);
    let statuses = |id: &str| -> Vec<MutantStatus> {
        let attempts = &case.outcome.results[id].attempts;
        attempts.iter().map(|attempt| attempt.status).collect()
    };
    assert_eq!(statuses("m1"), [Survived, Killed, Survived]);
    assert_eq!(statuses("m2"), [Killed, Survived]);
}

#[test]
fn a_late_kill_that_repeats_stays_and_needs_no_other_repeat() {
    let case = run_case(
        2,
        &[
            ("m1", &[Pass, Kill(T2)]),
            ("m2", &[Kill(T1), Pass]),
            ("m3", &[Kill(OTHER_FILE), Pass]),
        ],
    );
    case.check("m1", Killed, 3);
    case.check("m2", Killed, 1);
    case.check("m3", Killed, 1);
}

#[test]
fn a_run_with_one_worker_repeats_no_kill() {
    let case = run_case(1, LATE_KILL_IS_WRONG);
    case.check("m1", Killed, 2);
    case.check("m2", Killed, 1);
}

#[test]
fn a_late_kill_with_no_time_for_its_repeat_is_flaky_and_the_run_is_not_complete() {
    let clock = FakeClock::new();
    let budget = Duration::from_secs(600);
    let cfg = ScheduleConfig {
        concurrency: 2,
        ..budgeted_config(&clock, budget)
    };
    let case = run_configured(cfg, LATE_KILL_IS_WRONG, move |control, runs| {
        // The control run of the late kill of m1.
        if control && runs.get("m1") == Some(&2) {
            clock.advance(budget);
        }
    });
    case.check("m1", Flaky, 2);
    assert_eq!(case.outcome.unretried, ["m1"]);
}

#[test]
fn a_kill_after_a_pass_of_a_retry_is_late() {
    const RUNS: &[Run] = &[Timeout, Pass, ErrorKill(T2), Kill(T1), Pass];
    let case = run_case(2, &[("m1", RUNS), ("m2", &[Pass])]);
    case.check("m1", Survived, 5);
}

#[test]
fn an_error_kill_that_does_not_repeat_makes_the_other_kills_of_its_file_doubtful() {
    let case = run_case(
        2,
        &[("m1", &[ErrorKill(T1), Pass]), ("m2", &[Kill(T1), Pass])],
    );
    assert_eq!(case.outcome.results["m1"].status(), Flaky);
    case.check("m2", Flaky, 2);
}

#[test]
fn a_doubtful_kill_of_a_retry_with_no_time_for_its_repeat_is_unretried() {
    const MUTANTS: &[Runs] = &[
        ("m1", &[Pass, Kill(T2), Pass]),
        ("m2", &[Timeout, Kill(T1)]),
    ];
    let clock = FakeClock::new();
    let budget = Duration::from_secs(600);
    let cfg = ScheduleConfig {
        concurrency: 2,
        ..budgeted_config(&clock, budget)
    };
    let case = run_configured(cfg, MUTANTS, move |_, runs| {
        if runs.get("m1") == Some(&3) {
            clock.advance(budget);
        }
    });
    let m2 = &case.outcome.results["m2"];
    assert_eq!(m2.status(), Killed);
    assert!(!m2.flags.contains(MutantOutcomeFlags::RETRIED));
    assert_eq!(case.outcome.unretried, ["m2"]);
    assert!(!case.journaled.contains(&"m2".to_owned()));
}

/// Only t2 covers m4, and t2 fails when it runs alone. The first run of m4 thus
/// starts again with t1, and t1 gives the kill. No run of m4 passed before that
/// kill, so the pass of the repeat does not prove a survivor.
#[test]
fn a_kill_by_a_test_that_does_not_cover_the_mutant_is_flaky_after_a_pass() {
    let case = run_case(2, &[("m4", &[Kill(T2), Kill(T1), Pass]), ("m3", &[Pass])]);
    case.check("m4", Flaky, 3);
}
