//! The note of a run with a `timeout` mutant that the watchdog stopped in
//! each run (issue #5561).

use fallow_output::MutantAttempt;

use super::*;

fn attempt(watchdog: bool) -> MutantAttempt {
    MutantAttempt {
        status: MutantStatus::Timeout,
        duration_ms: Some(9000),
        killed_by: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        failure_kind: Some(fallow_output::MutantFailureKind::Timeout),
        detail: None,
        watchdog,
    }
}

fn timeout_report(last_watchdog: bool) -> MutationReport {
    timeout_report_of(true, last_watchdog)
}

fn timeout_report_of(first_watchdog: bool, last_watchdog: bool) -> MutationReport {
    let mut timeout = mutant("m1", "src/a.ts", 1, MutantStatus::Timeout);
    timeout.retried = true;
    timeout.attempts = vec![attempt(first_watchdog), attempt(last_watchdog)];
    report(
        vec![timeout, mutant("m2", "src/a.ts", 2, MutantStatus::Killed)],
        Vec::new(),
    )
}

fn with_workers(mut report: MutationReport, concurrency: usize) -> MutationReport {
    report.runner = Some(fallow_output::MutationRunnerOutput {
        name: "vitest".to_owned(),
        version: "5.0.4".to_owned(),
        protocol_version: 1,
        runtime: fallow_output::MutationRuntimeOutput {
            name: "node".to_owned(),
            version: "v24.0.0".to_owned(),
        },
        concurrency,
        notes: Vec::new(),
        worker_modes: None,
    });
    report
}

#[test]
fn a_timeout_from_the_watchdog_in_each_run_names_the_host_load() {
    let report = with_workers(timeout_report(true), 4);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["mutants"][0]["attempts"][1]["watchdog"], true);
    let text = run_text(&report, &OPTIONS);
    assert!(
        text.contains(
            "Watchdog: 1 timeout got no result before the watchdog in each run. High host load can cause this. Run again with a lower --concurrency to confirm it.\n"
        ),
        "{text}"
    );
}

#[test]
fn a_run_with_one_worker_does_not_suggest_a_lower_concurrency() {
    let text = run_text(&with_workers(timeout_report(true), 1), &OPTIONS);
    assert!(
        text.contains(
            "Watchdog: 1 timeout got no result before the watchdog in each run. High host load can cause this. Run again on a host with less load to confirm it.\n"
        ),
        "{text}"
    );
}

#[test]
fn a_retry_that_ended_in_a_test_timeout_gives_no_note() {
    let report = timeout_report(false);
    let json = serde_json::to_value(&report).unwrap();
    assert!(json["mutants"][0]["attempts"][1].get("watchdog").is_none());
    assert!(!run_text(&report, &OPTIONS).contains("Watchdog:"));
}

#[test]
fn a_first_run_that_ended_in_a_test_timeout_gives_no_note() {
    let report = with_workers(timeout_report_of(false, true), 4);
    assert!(!run_text(&report, &OPTIONS).contains("Watchdog:"));
}
