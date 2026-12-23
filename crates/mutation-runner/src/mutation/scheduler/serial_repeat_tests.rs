use super::*;
use fallow_output::MutantStatus::{self, Flaky, Killed, Survived};

/// The killing test of each run of one mutant, in order. `None` is a pass. The
/// last entry repeats.
type Runs = (&'static str, &'static [Option<&'static str>]);

struct Case {
    outcome: ScheduleOutcome,
    /// The count of runs of each mutant.
    runs: BTreeMap<String, usize>,
    /// The mutants in the journal after the run.
    journaled: Vec<String>,
}

/// Runs `mutants` with `workers` workers. t1 covers each mutant, and t2 covers
/// only m2, so a kill of another mutant by t2 comes from the wide retry.
fn run_case(workers: usize, mutants: &'static [Runs]) -> Case {
    run_configured(config(workers), mutants, |_, _| {})
}

/// [`run_case`] with a config. `on_run` gets the mutant and the number of its
/// run before each mutant run.
fn run_configured(
    cfg: ScheduleConfig,
    mutants: &'static [Runs],
    on_run: impl Fn(&str, usize) + Send + Sync + 'static,
) -> Case {
    let counts: Arc<Mutex<BTreeMap<String, usize>>> = Arc::default();
    let seen = Arc::clone(&counts);
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            dry.hits
                .insert(tid("t1"), ["m1", "m2", "m3"].map(str::to_owned).to_vec());
            dry
        },
        move |_, run| {
            let id = run.mutant_id.clone().unwrap();
            let index = {
                let mut seen = seen.lock().unwrap();
                let count = seen.entry(id.clone()).or_insert(0);
                *count += 1;
                *count - 1
            };
            on_run(&id, index + 1);
            let (_, history) = mutants.iter().find(|(name, _)| *name == id).unwrap();
            Ok(match history[index.min(history.len() - 1)] {
                Some(killer) => run_result(run, RunStatus::Killed, Some(&tid(killer))),
                None => run_result(run, RunStatus::Survived, None),
            })
        },
    ));
    let journal = Arc::new(FakeJournal::default());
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
    }
}

impl Case {
    fn check(&self, id: &str, status: MutantStatus, runs: usize) {
        let result = &self.outcome.results[id];
        assert_eq!(result.status, status, "{id}");
        assert_eq!(self.runs[id], runs, "{id}");
        let kept = matches!(status, Killed | Survived) && {
            // A survivor that lost a late kill is no stored result.
            status == Killed || runs < 3
        };
        assert_eq!(self.journaled.iter().any(|entry| entry == id), kept, "{id}");
        assert_eq!(self.outcome.cache_keys.contains_key(id), kept, "{id}");
        if status == Killed {
            assert!(result.killed_by.is_some(), "{id}");
        }
    }
}

/// m1 survives its first run, and t2 kills it in the retry. m2 has a kill by t2
/// in its first run, m3 a kill by t1.
const LATE_KILL_IS_WRONG: &[Runs] = &[
    ("m1", &[None, Some("t2"), None]),
    ("m2", &[Some("t2"), None]),
    ("m3", &[Some("t1"), None]),
];

#[test]
fn a_late_kill_that_does_not_repeat_makes_the_other_kills_of_its_test_doubtful() {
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
            ("m1", &[None, Some("t2")]),
            ("m2", &[Some("t2"), None]),
            ("m3", &[Some("t1"), None]),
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
    let case = run_configured(cfg, LATE_KILL_IS_WRONG, move |id, run| {
        if (id, run) == ("m1", 2) {
            clock.advance(budget);
        }
    });
    case.check("m1", Flaky, 2);
    assert_eq!(case.outcome.unretried, ["m1"]);
}
