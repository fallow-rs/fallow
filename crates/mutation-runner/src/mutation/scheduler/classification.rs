//! Classification and exact matrix evidence for companion results.

use super::super::protocol::{ErrorOrigin, SwitchVisit, UnhandledError};
use super::*;
use crate::mutation::scheduler::AttemptFlags;

#[derive(Debug)]
pub(super) enum AttemptEvidence {
    TestFailed {
        killer: String,
        kind: Option<MutantFailureKind>,
    },
    LoadError,
    AllPassed {
        switch: SwitchVisit,
    },
    LoopTimeout,
    ClockTimeout {
        /// The actual wait if the companion did not answer.
        watchdog_ms: Option<u64>,
    },
    HostFailure,
    Fault(String),
}

pub(super) fn host_error(error: &UnhandledError) -> bool {
    if let Some(origin) = &error.origin {
        return *origin == ErrorOrigin::Host;
    }
    let message = error.message.to_ascii_lowercase();
    [
        "[birpc] timeout on calling",
        "[birpc] rpc is closed",
        "[vitest-pool]",
        "[vitest-pool-runner]",
        "worker exited",
        "channel closed",
        "channel is closed",
        "closed channel",
        "worker out of memory",
        "worker terminated due to reaching memory limit",
        "err_worker_out_of_memory",
        "err_ipc_channel_closed",
        "err_worker_not_running",
    ]
    .iter()
    .any(|prefix| message.starts_with(prefix))
        || (message
            .strip_prefix("[vitest] ")
            .unwrap_or(&message)
            .starts_with("rpc timeout")
            && message.contains("worker"))
}

fn outside_test(errors: &[UnhandledError]) -> AttemptEvidence {
    if errors.iter().any(host_error) {
        AttemptEvidence::HostFailure
    } else if errors.iter().any(|error| {
        matches!(
            error.origin,
            Some(ErrorOrigin::Module | ErrorOrigin::Unhandled)
        )
    }) {
        AttemptEvidence::LoadError
    } else {
        AttemptEvidence::Fault(
            "the run result is `killed` with no failed test and no error of known origin"
                .to_owned(),
        )
    }
}

/// Formats the reason for a companion `runtime_error`, keeping the first
/// non-empty line of its first unhandled error when present.
pub(super) fn runtime_error_reason(result: &RunResult) -> String {
    let detail = result
        .unhandled_errors
        .first()
        .map(|error| first_line(&error.message).trim())
        .filter(|line| !line.is_empty());
    detail.map_or_else(
        || "the companion reported a runtime error".to_owned(),
        |line| format!("the companion reported a runtime error: {line}"),
    )
}

/// Validate the reported evidence against the request before the scheduler uses it.
pub(super) fn classify(job: &Job, tests: &[String], result: &RunResult) -> AttemptEvidence {
    checked_evidence(job, tests, result).unwrap_or_else(AttemptEvidence::Fault)
}

fn checked_evidence(
    job: &Job,
    tests: &[String],
    result: &RunResult,
) -> Result<AttemptEvidence, String> {
    if result.mutant_id.as_deref() != Some(job.id.as_str()) {
        return Err(format!(
            "the run result names mutant `{}`, expected `{}`",
            result.mutant_id.as_deref().unwrap_or("null"),
            job.id
        ));
    }
    let requested: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
    match result.status {
        RunStatus::Killed => match &result.killed_by {
            Some(test) if requested.contains(test.as_str()) => {
                let kind = kill_kind(result, MutantStatus::Killed, Some(test));
                Ok(AttemptEvidence::TestFailed {
                    killer: test.clone(),
                    kind,
                })
            }
            Some(test) => Err(format!(
                "the run result names killer `{test}`, which was not requested"
            )),
            None => Ok(outside_test(&result.unhandled_errors)),
        },
        RunStatus::HostFailure => Ok(AttemptEvidence::HostFailure),
        RunStatus::Timeout if result.loop_timeout => Ok(AttemptEvidence::LoopTimeout),
        RunStatus::Timeout => Ok(AttemptEvidence::ClockTimeout { watchdog_ms: None }),
        RunStatus::RuntimeError => Err(runtime_error_reason(result)),
        RunStatus::Survived => {
            if result.tests_executed == 0 {
                return Err("zero tests ran".to_owned());
            }
            if result.tests_executed != tests.len() {
                return Err(format!(
                    "{} of {} requested tests ran",
                    result.tests_executed,
                    tests.len()
                ));
            }
            if !result.unhandled_errors.is_empty() {
                return Err("the run result is `survived` with an unhandled error".to_owned());
            }
            let passed: FxHashSet<&str> = result
                .tests
                .iter()
                .filter(|test| test.status == TestStatus::Pass)
                .map(|test| test.test_id.as_str())
                .collect();
            let all_pass = result.tests.iter().all(|test| {
                test.status == TestStatus::Pass && requested.contains(test.test_id.as_str())
            });
            if !all_pass || requested.iter().any(|test| !passed.contains(test)) {
                return Err(
                    "the run result is `survived` but a requested test did not pass".to_owned(),
                );
            }
            Ok(AttemptEvidence::AllPassed {
                switch: result.switch_visit.unwrap_or(SwitchVisit::Unknown),
            })
        }
    }
}

/// The evidence of one run, for the attempt history of a retried mutant.
pub(super) fn attempt_record(attempt: &Attempt) -> MutantAttempt {
    let detail = (attempt.status == MutantStatus::RuntimeError)
        .then_some(attempt.finding.as_ref())
        .flatten()
        .map(|finding| first_line(&finding.message).to_owned());
    MutantAttempt {
        status: attempt.status,
        duration_ms: attempt.duration_ms,
        killing_tests: attempt.killing_tests.clone(),
        kill_matrix_complete: attempt.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
        killed_by: attempt.killed_by.clone(),
        failure_kind: attempt.failure_kind,
        detail,
        watchdog: attempt.flags.contains(AttemptFlags::NO_RESULT),
    }
}

/// Keep observed failures, but require an exact terminal result set for candidate evidence.
fn terminal(test: &super::super::protocol::RunTest) -> bool {
    matches!(test.status, TestStatus::Pass | TestStatus::Fail)
        && test.failure_kind.as_deref() != Some("timeout")
}

pub(super) fn matrix_evidence(tests: &[String], result: &RunResult) -> (Vec<String>, bool) {
    let requested: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
    let mut seen = FxHashSet::default();
    let membership = result.tests.iter().all(|test| {
        requested.contains(test.test_id.as_str())
            && seen.insert(test.test_id.as_str())
            && terminal(test)
    });
    let mut killers: Vec<String> = if matches!(result.status, RunStatus::Killed) {
        result
            .tests
            .iter()
            .filter(|test| {
                test.status == TestStatus::Fail
                    && terminal(test)
                    && requested.contains(test.test_id.as_str())
            })
            .map(|test| test.test_id.clone())
            .collect()
    } else {
        Vec::new()
    };
    killers.sort();
    killers.dedup();
    let consistent = match result.status {
        RunStatus::Killed => result
            .killed_by
            .as_ref()
            .is_some_and(|test| killers.contains(test)),
        RunStatus::Survived => result
            .tests
            .iter()
            .all(|test| test.status == TestStatus::Pass),
        _ => false,
    };
    let complete = membership
        && consistent
        && result.unhandled_errors.is_empty()
        && result.tests_executed == tests.len()
        && result.tests.len() == tests.len()
        && requested.len() == tests.len();
    (killers, complete)
}

/// How a `killed` run detected the mutant: the failure kind of the killing
/// test, or `error` for a kill by an error outside each test.
pub(super) fn kill_kind(
    result: &RunResult,
    status: MutantStatus,
    killed_by: Option<&str>,
) -> Option<MutantFailureKind> {
    if status != MutantStatus::Killed {
        return None;
    }
    let Some(killer) = killed_by else {
        return Some(MutantFailureKind::Error);
    };
    result
        .tests
        .iter()
        .find(|test| test.test_id == killer)
        .and_then(|test| test.failure_kind.as_deref())
        .and_then(MutantFailureKind::from_wire)
}
