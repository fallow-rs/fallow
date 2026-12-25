//! Generate bounded histories of companion replies. The model predicts which
//! requests the scheduler must make and which verdict can leave the run.

use super::*;
use crate::mutation::protocol::{Adopted, RunWorkerMode, WorkersChecked};
use MutantStatus::{Flaky, Killed, Pending, RuntimeError, Survived, Timeout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Pass,
    Kill,
    Error,
    TimedOut,
    Silent,
    Host,
}

use Reply::*;

impl Reply {
    fn send(self, run: &RunRequest) -> Result<Response, LinkFault> {
        Ok(match self {
            Pass => passing_control(run),
            Kill => run_result(run, RunStatus::Killed, Some(run.test_ids.last().unwrap())),
            Error => load_resilience_tests::error_kill(run, &run.test_ids[0], 10_000.0),
            TimedOut => run_result(run, RunStatus::Timeout, None),
            Silent => return Err(LinkFault::Timeout),
            Host => run_result(run, RunStatus::HostFailure, None),
        })
    }
}

/// A script may include a worker restart, a doubled retry and a confirmation.
/// The initial self-check always passes. Each later control consumes a reply.
#[derive(Debug, Clone, Copy)]
enum Event {
    Mutant(Reply),
    Control(Reply),
    SlowControl,
}

use Event::{Control, Mutant, SlowControl};

fn replay(history: &[Event], dry: fn() -> DryRunResult) -> FakeSpawner {
    let events = Arc::new(Mutex::new(VecDeque::from(
        [&[Control(Pass)], history].concat(),
    )));
    let replies = Arc::clone(&events);
    FakeSpawner::new(script(
        move |_| dry(),
        move |_, run| {
            let event = replies.lock().unwrap().pop_front();
            let Some(Mutant(reply)) = event else {
                panic!("unexpected mutant request {run:?}, expected {event:?}");
            };
            reply.send(run)
        },
    ))
    .with_control(move |_, run| {
        let next = events.lock().unwrap().pop_front();
        match next {
            Some(Control(reply)) => reply.send(run),
            Some(SlowControl) => Ok(default_control(run)),
            event => panic!("unexpected control {run:?}, expected {event:?}"),
        }
    })
}

/// Check writes as well as the final map. A second write to the same id
/// would be invisible in the map, as would a provisional journal entry.
fn check_schedule(
    spawner: &FakeSpawner,
    mut cfg: ScheduleConfig,
    expected: &[(&str, MutantStatus)],
    case: &dyn std::fmt::Debug,
) -> ScheduleOutcome {
    let dir = tempfile::tempdir().unwrap();
    let cache = timeout_cause_tests::open_real_cache(dir.path());
    let journal = Arc::new(FakeJournal::default());
    cfg.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let ids: Vec<_> = expected.iter().map(|(id, _)| *id).collect();
    let finished = AtomicUsize::new(0);
    let outcome = run_schedule_with_progress(spawner, &plan(&ids), &cfg, &|event| {
        if let MutationProgress::Mutants { done, .. } = event
            && done != 0
        {
            finished.fetch_add(1, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert_eq!(finished.load(Ordering::SeqCst), ids.len());
    assert_eq!(outcome.results.len(), ids.len());
    let writes = journal.appended.lock().unwrap().clone();
    assert!(writes.iter().all(|(id, _, _)| ids.contains(&id.as_str())));
    let stored = cache.record(&outcome).stored;
    let mut hits = 0;
    for &(id, verdict) in expected {
        let result = &outcome.results[id];
        assert_eq!(result.status(), verdict, "{id} in {case:?}");
        let complete = result.is_matrix_complete();
        let retried = result.flags.contains(MutantOutcomeFlags::RETRIED);
        let lost_test = outcome
            .baseline_failures
            .iter()
            .any(|failure| failure.mutant_ids.iter().any(|mutant| mutant == id));
        let reusable = !outcome.unretried.iter().any(|skipped| skipped == id)
            && (verdict != Survived || !lost_test)
            && result.failure_kind != Some(MutantFailureKind::Crash)
            && (!cfg.flags.contains(ScheduleConfigFlags::KILL_MATRIX) || complete);
        let report = CachedResult {
            verdict: SettledVerdict::from_store(verdict, result.verdict.killers().clone()),
            duration_ms: result.duration_ms,
            retried,
            timeout_cause: result.timeout_cause,
        };
        let entries: Vec<_> = writes.iter().filter(|(key, _, _)| key == id).collect();
        let journaled = reusable && matches!(verdict, Killed | Survived);
        assert_eq!(entries.len(), usize::from(journaled), "{id} in {case:?}");
        if let Some((_, key, entry)) = entries.first() {
            assert_eq!(key, &outcome.cache_keys[id]);
            assert_eq!(entry, &report, "{id} in {case:?}");
        }
        let cached = outcome
            .cache_keys
            .get(id)
            .and_then(|key| cache.get(id, key));
        let cacheable = journaled || (reusable && verdict == Timeout);
        assert_eq!(cached, cacheable.then_some(report), "{id} in {case:?}");
        hits += usize::from(cacheable);
    }
    assert_eq!(stored, hits);
    outcome
}

fn one_test() -> DryRunResult {
    let mut dry = standard_dry();
    dry.tests.truncate(1);
    dry.hits.remove(&tid("t2"));
    dry
}

fn check_history(history: &[Event], expected: MutantStatus) {
    for matrix in [false, true] {
        let spawner = replay(history, one_test);
        let mut cfg = config(1);
        cfg.flags = cfg
            .flags
            .with_value(ScheduleConfigFlags::KILL_MATRIX, matrix);
        let outcome = check_schedule(&spawner, cfg, &[("m1", expected)], &(history, matrix));
        let runs = spawner.runs();
        let requested = history.iter().filter(|e| matches!(e, Mutant(_))).count();
        assert_eq!(runs.len(), requested, "{history:?}");
        assert_eq!(
            spawner.controls().len(),
            history.len() - requested + 1,
            "{history:?}"
        );
        assert!(outcome.unretried.is_empty());
        let result = &outcome.results["m1"];
        if expected == Timeout {
            let timeouts = history
                .iter()
                .filter(|event| matches!(event, Mutant(TimedOut | Silent)))
                .count();
            assert!(timeouts == 2 || matches!(history.last(), Some(Control(Pass))));
        }
        if matches!(expected, Killed | Survived)
            && matches!(history.last(), Some(Mutant(Kill | Pass)))
        {
            assert_eq!(result.is_matrix_complete(), matrix);
        }
        if let Some(position) = history
            .iter()
            .position(|event| matches!(event, Mutant(TimedOut)))
            && matches!(
                history.get(position + 1),
                Some(SlowControl | Control(Kill | Silent))
            )
        {
            let first = usize::from(matches!(history.first(), Some(Mutant(Host))));
            assert_eq!(runs[first + 1].1.timeout_ms, 2 * runs[first].1.timeout_ms);
        }
        if matches!(history.first(), Some(Mutant(Host))) {
            assert_eq!(runs[1].1.worker_mode, Some(RunWorkerMode::Isolated));
        }
    }
}

/// Each edge specifies the next request and its answer. The model tracks
/// obligations, independent of the scheduler's job flags and phase queues.
#[derive(Clone, Copy)]
enum State {
    First,
    Isolated,
    CheckCrash,
    CheckLoad,
    Probe,
    Double,
    CheckWatchdogs,
    WatchdogProof,
    CheckError,
    RepeatError,
    ProveRepeat,
    RepeatPass,
    ConfirmPass,
    Alone,
    Prefix,
    Widened,
    Done(MutantStatus),
}

impl State {
    fn edges(self) -> Vec<(Event, Self)> {
        use State::*;
        match self {
            First | Isolated => vec![
                (Mutant(Kill), Done(Killed)),
                (
                    Mutant(Host),
                    if matches!(self, First) {
                        Isolated
                    } else {
                        CheckCrash
                    },
                ),
                (Mutant(TimedOut), CheckLoad),
                (Mutant(Silent), Probe),
                (Mutant(Error), CheckError),
                (
                    Mutant(Pass),
                    if matches!(self, First) {
                        RepeatPass
                    } else {
                        Done(Survived)
                    },
                ),
            ],
            CheckCrash => vec![
                (Control(Pass), Done(Killed)),
                (Control(Kill), Done(RuntimeError)),
                (Control(Silent), Done(RuntimeError)),
            ],
            CheckLoad => vec![
                (Control(Pass), Done(Timeout)),
                (SlowControl, Double),
                (Control(Kill), Double),
                (Control(Silent), Double),
            ],
            Probe => vec![(Control(Pass), CheckWatchdogs)],
            CheckWatchdogs => vec![(Mutant(Silent), WatchdogProof)],
            WatchdogProof => vec![
                (Control(Pass), Done(Timeout)),
                (Control(Kill), Done(Pending)),
                (Control(Silent), Done(Pending)),
            ],
            Double => vec![
                (Mutant(Kill), Done(Killed)),
                (Mutant(TimedOut), Done(Timeout)),
                (Mutant(Pass), ConfirmPass),
                (Mutant(Error), CheckError),
            ],
            CheckError => vec![
                (Control(Pass), RepeatError),
                (Control(Kill), Done(RuntimeError)),
                (Control(Silent), Done(RuntimeError)),
            ],
            RepeatError => vec![
                (Mutant(Kill), Done(Killed)),
                (Mutant(Pass), Done(Flaky)),
                (Mutant(TimedOut), Done(Flaky)),
                (Mutant(Error), ProveRepeat),
            ],
            ProveRepeat => vec![
                (Control(Pass), Done(Killed)),
                (Control(Kill), Done(RuntimeError)),
            ],
            RepeatPass | ConfirmPass => vec![
                (Mutant(Pass), Done(Survived)),
                (Mutant(Kill), Done(Flaky)),
                (
                    Mutant(TimedOut),
                    Done(if matches!(self, RepeatPass) {
                        Survived
                    } else {
                        Flaky
                    }),
                ),
            ],
            Alone => vec![(Control(Pass), Done(Killed)), (Control(Kill), Prefix)],
            Prefix => vec![
                (Control(Kill), Done(RuntimeError)),
                (Control(Pass), Widened),
            ],
            Widened => vec![(Mutant(Kill), Done(Killed)), (Mutant(Pass), RepeatPass)],
            Done(_) => Vec::new(),
        }
    }

    fn explore(self, history: &mut Vec<Event>, check: &impl Fn(&[Event], MutantStatus)) {
        if let Self::Done(status) = self {
            check(history, status);
        }
        for (event, next) in self.edges() {
            history.push(event);
            next.explore(history, check);
            history.pop();
        }
    }
}

#[test]
fn verdicts_follow_the_evidence_of_generated_retries() {
    State::First.explore(&mut Vec::new(), &check_history);
}

#[test]
fn checked_workers_prove_adopted_tests_once_per_companion() {
    use RunWorkerMode::{Isolated, Reused, Shared};
    for check in [Some(Shared), Some(Reused), Some(Isolated), None] {
        for proof in [Pass, Kill] {
            let spawner = FakeSpawner::new(move |index, request| match request {
                Request::Init(_) => Ok(ready(
                    Capabilities {
                        worker_check: true,
                        adopt: true,
                        ..VITEST_CAPS
                    },
                    "5.0.4",
                )),
                Request::DryRun { .. } => {
                    let mut dry = one_test();
                    dry.tests[0].index = Some(serde_json::json!({"task": tid("t1")}));
                    dry.hits
                        .insert(tid("t1"), ["m1", "m2", "m3"].map(String::from).to_vec());
                    Ok(Response::DryRun(dry))
                }
                Request::CheckWorkers(_) => check.map_or(Err(LinkFault::Timeout), |worker_mode| {
                    Ok(Response::WorkersChecked(WorkersChecked { worker_mode }))
                }),
                Request::Adopt(body) => Ok(Response::Adopted(Adopted {
                    tests: body.tests.len(),
                })),
                Request::Run(run) => {
                    let first_worker = usize::from(check.is_none());
                    if index == first_worker {
                        Pass.send(run)
                    } else {
                        Kill.send(run)
                    }
                }
                _ => panic!("unexpected {request:?}"),
            })
            .with_control(move |index, run| {
                if index == 0 {
                    Pass.send(run)
                } else {
                    proof.send(run)
                }
            });
            // A proven kill contradicts the three survivors. A failed proof
            // leaves the companion with no runnable covering test: the kill of
            // `m1` is no evidence, and the other two do not run again.
            let (first, others) = if proof == Pass {
                (Flaky, Flaky)
            } else {
                (RuntimeError, Survived)
            };
            check_schedule(
                &spawner,
                config(1),
                &[("m1", first), ("m2", others), ("m3", others)],
                &(check, proof),
            );
            let expected = check.filter(|mode| *mode != Isolated);
            let log = spawner.log.lock().unwrap();
            assert_eq!(
                log.iter()
                    .filter(|(_, req)| matches!(req, Request::CheckWorkers(_)))
                    .count(),
                1
            );
            assert!(log.iter().any(|(_, req)| matches!(req, Request::Adopt(_))));
            drop(log);
            assert_eq!(spawner.controls().len(), 2);
            let runs = spawner.runs();
            assert_eq!(runs.len(), if proof == Pass { 6 } else { 4 });
            assert!(runs.iter().all(|(_, run)| run.worker_mode == expected));
        }
    }
}

#[test]
fn a_partial_kill_requires_the_missing_prefix_when_the_killer_fails_alone() {
    State::Alone.explore(&mut vec![Mutant(Kill)], &|history, expected| {
        let spawner = replay(history, || {
            let mut dry = standard_dry();
            dry.hits.remove(&tid("t1"));
            dry
        });
        check_schedule(&spawner, config(1), &[("m2", expected)], &history);
        if matches!(history[1], Control(Kill)) {
            assert_eq!(spawner.controls()[2].1.test_ids, [tid("t1"), tid("t2")]);
        }
    });
}

#[test]
fn a_partial_stage_never_completes_the_kill_matrix() {
    for retry in [Pass, Kill, TimedOut] {
        let spawner = replay(&[Mutant(TimedOut), SlowControl, Mutant(retry)], || {
            let mut dry = two_file_dry();
            dry.static_hits.clear();
            dry.hits
                .insert(dry.tests[1].test_id.clone(), vec!["m1".to_owned()]);
            dry
        });
        let mut cfg = config(1);
        cfg.mutant_time_cap = Some(Duration::from_millis(4));
        cfg.flags = ScheduleConfigFlags::KILL_MATRIX;
        let expected = match retry {
            Pass => Flaky,
            Kill => Killed,
            _ => Timeout,
        };
        let outcome = check_schedule(&spawner, cfg, &[("m1", expected)], &retry);
        assert_eq!(spawner.runs().len(), 2);
        assert!(
            spawner
                .runs()
                .iter()
                .all(|(_, run)| run.test_ids == [tid("t1")])
        );
        let result = &outcome.results["m1"];
        assert!(!result.is_matrix_complete());
        assert_eq!(result.attempts.len(), 2);
        assert!(
            result
                .attempts
                .iter()
                .all(|attempt| !attempt.kill_matrix_complete)
        );
    }
}

#[test]
fn the_reserve_leaves_time_for_retries_before_admitting_another_job() {
    // Each run takes 10 ms. The next job needs 20 ms plus the outstanding
    // retries with a quarter margin. Equality with the deadline stops it.
    for budget in [0, 10, 11, 42, 43, 44, 64, 65, 66] {
        let clock = FakeClock::new();
        let cfg = budgeted_config(&clock, Duration::from_millis(budget));
        let spawner = FakeSpawner::new(script(
            |_| {
                let mut dry = one_test();
                dry.hits
                    .insert(tid("t1"), ["m1", "m2", "m3"].map(String::from).to_vec());
                dry
            },
            move |_, run| {
                clock.advance(Duration::from_millis(10));
                Pass.send(run)
            },
        ));
        let admitted = [0, 43, 65]
            .into_iter()
            .filter(|cutoff| budget > *cutoff)
            .count();
        let mut expected = ["m1", "m2", "m3"].map(|id| (id, Pending));
        for (_, verdict) in &mut expected[..admitted] {
            *verdict = Survived;
        }
        let outcome = check_schedule(&spawner, cfg, &expected, &budget);
        let retries = if budget <= 10 { 0 } else { admitted };
        assert_eq!(outcome.unretried.len(), admitted - retries);
        assert_eq!(spawner.runs().len(), admitted + retries);
    }
}
