use super::*;
use crate::mutation::protocol::{ErrorOrigin, RunWorkerMode};
use crate::mutation::scheduler::MutantOutcomeFlags;

#[derive(Clone, Copy)]
enum Control {
    Pass,
    Fail,
    Host,
    Silent,
}

fn after_two_runs(spawner: FakeSpawner, runs: Arc<AtomicUsize>, control: Control) -> FakeSpawner {
    spawner.with_control(move |_, run| {
        if runs.load(Ordering::SeqCst) < 2 {
            return Ok(passing_control(run));
        }
        match control {
            Control::Pass => Ok(passing_control(run)),
            Control::Fail => Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
            Control::Host => Ok(run_result(run, RunStatus::HostFailure, None)),
            Control::Silent => Err(LinkFault::Timeout),
        }
    })
}

#[test]
fn two_silent_watchdogs_require_a_passing_control_after_the_retry() {
    for control in [Control::Pass, Control::Fail, Control::Host, Control::Silent] {
        let runs = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&runs);
        let spawner = FakeSpawner::new(script(
            |_| standard_dry(),
            move |_, _| {
                count.fetch_add(1, Ordering::SeqCst);
                Err(LinkFault::Timeout)
            },
        ));
        let spawner = after_two_runs(spawner, runs, control);
        let dir = tempfile::tempdir().unwrap();
        let cache = timeout_cause_tests::open_real_cache(dir.path());
        let mut config = config(1);
        config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
        let result = &outcome.results["m1"];
        assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
        assert_eq!(result.attempts.len(), 2);
        assert!(result.attempts.iter().all(|attempt| attempt.watchdog));
        if matches!(control, Control::Pass) {
            assert_eq!(result.status(), MutantStatus::Timeout);
            assert!(!result.flags.contains(MutantOutcomeFlags::CLOCK_UNCONFIRMED));
        } else {
            assert_eq!(result.status(), MutantStatus::Pending);
            assert!(result.flags.contains(MutantOutcomeFlags::CLOCK_UNCONFIRMED));
            assert_eq!(cache.record(&outcome).stored, 0);
            assert_eq!(result.timeout_cause, None);
        }
    }
}

#[test]
fn a_worker_failure_needs_an_isolated_retry_and_only_a_repeat_needs_a_control() {
    use MutantStatus::{Killed, RuntimeError, Survived, Timeout};
    for (retry, control, status, kind) in [
        (RunStatus::Survived, Control::Fail, Survived, None),
        (
            RunStatus::Killed,
            Control::Fail,
            Killed,
            Some(MutantFailureKind::Assertion),
        ),
        (RunStatus::Timeout, Control::Pass, Timeout, None),
        (
            RunStatus::HostFailure,
            Control::Pass,
            Killed,
            Some(MutantFailureKind::Crash),
        ),
        (RunStatus::HostFailure, Control::Fail, RuntimeError, None),
        (RunStatus::HostFailure, Control::Host, RuntimeError, None),
        (RunStatus::HostFailure, Control::Silent, RuntimeError, None),
    ] {
        let runs = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&runs);
        let spawner = FakeSpawner::new(script(
            |_| standard_dry(),
            move |_, run| {
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Ok(run_result(run, RunStatus::HostFailure, None));
                }
                assert_eq!(run.worker_mode, Some(RunWorkerMode::Isolated));
                let killer = (retry == RunStatus::Killed).then(|| tid("t1"));
                Ok(run_result(run, retry, killer.as_deref()))
            },
        ));
        let spawner = after_two_runs(spawner, runs, control);
        let journal = Arc::new(FakeJournal::default());
        let mut config = config(1);
        let dir = tempfile::tempdir().unwrap();
        let cache = timeout_cause_tests::open_real_cache(dir.path());
        config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
        config.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
        let result = &outcome.results["m1"];
        assert_eq!(spawner.runs().len(), 2);
        assert_eq!((result.status(), result.failure_kind), (status, kind));
        assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
        assert_eq!(result.attempts.len(), 2);
        assert_eq!(result.attempts[0].status, RuntimeError);
        if retry == RunStatus::HostFailure {
            assert!(journal.ids().is_empty());
            assert_eq!(cache.record(&outcome).stored, 0);
            assert_eq!(
                outcome
                    .findings
                    .iter()
                    .any(|finding| finding.code == "runner-host-failure"),
                status == RuntimeError
            );
            if status == Killed {
                assert!(!outcome.cache_keys.contains_key("m1"));
            }
        }
    }
}

#[test]
fn a_kill_without_a_test_requires_an_error_of_known_origin() {
    for (origin, message, expected) in [
        (
            None,
            "Worker exited unexpectedly",
            Some(MutantFailureKind::Crash),
        ),
        (
            Some(ErrorOrigin::Host),
            "pool",
            Some(MutantFailureKind::Crash),
        ),
        (
            Some(ErrorOrigin::Module),
            "load",
            Some(MutantFailureKind::Error),
        ),
        (None, "unknown", None),
    ] {
        let spawner = FakeSpawner::new(script(
            |_| standard_dry(),
            move |_, run| {
                let Response::Run(mut result) = run_result(run, RunStatus::Killed, None) else {
                    unreachable!()
                };
                result.unhandled_errors.push(UnhandledError {
                    origin: origin.clone(),
                    message: message.to_owned(),
                    file: None,
                });
                Ok(Response::Run(result))
            },
        ));
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
        assert_eq!(outcome.results["m1"].failure_kind, expected);
        assert_eq!(
            status(&outcome, "m1") == MutantStatus::Killed,
            expected.is_some()
        );
    }
}
