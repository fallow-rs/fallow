#![expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]

use fallow_output::{MutantAttempt, MutationCompareVerdict as Verdict};
use serde_json::{Value, json};

use super::super::tests::current;
use super::*;

const FILE: &str = "src/add.js";

fn saved(id: &str, status: &str, killers: &[&str]) -> Value {
    json!({
        "mutant_id": id, "file": FILE, "line": 1, "column": 1, "span": [0, 1],
        "operator": "x", "status": status, "killed_by": killers.first(),
        "killing_tests": killers,
    })
}

/// The compare of a saved report with a run, both with one file. The digest
/// is `None` when a report has no digest for the file.
fn compare(
    before: &[Value],
    before_digest: Option<&str>,
    now: &[MutantResult],
    now_digest: Option<&str>,
) -> MutationCompare {
    let files: Vec<Value> = before_digest
        .map(|digest| json!({ "path": FILE, "source_sha256": digest }))
        .into_iter()
        .collect();
    let report = json!({ "mutants": before, "files": files }).to_string();
    let report = crate::mutation_inspect::parse_saved_report(report.as_bytes()).unwrap();
    let baseline = Baseline {
        report_sha256: String::new(),
        mutants: report.mutants,
        files: report.files,
        narrow: false,
    };
    let files: Vec<MutationPlanFile> = now_digest
        .map(|digest| MutationPlanFile {
            path: FILE.to_owned(),
            source_sha256: digest.to_owned(),
            static_test_files: Vec::new(),
        })
        .into_iter()
        .collect();
    let mut compare = baseline.compare(now).unwrap();
    compare.gate = Some(baseline.gate(now, &files, compare.regressed));
    compare
}

/// The verdict and the reasons for the results of one mutant `a`, with the
/// killing test `t` in the saved report and an unchanged file. The detected
/// mutant `ok` keeps the saved report from being empty.
fn one(before: &str, now: Option<MutantStatus>) -> (Verdict, Vec<Reason>) {
    let mut current_mutants = vec![current("ok", 1, MutantStatus::Killed)];
    current_mutants.extend(now.map(|status| current("a", 1, status)));
    let compare = compare(
        &[saved("ok", "killed", &["ok"]), saved("a", before, &["t"])],
        Some("d"),
        &current_mutants,
        Some("d"),
    );
    verdict(&compare)
}

fn verdict(compare: &MutationCompare) -> (Verdict, Vec<Reason>) {
    let gate = compare.gate.as_ref().unwrap();
    let reasons = gate.reasons.iter().map(|issue| issue.reason).collect();
    (gate.verdict, reasons)
}

#[test]
fn each_pair_of_results_gives_its_verdict() {
    use MutantStatus as S;
    use Verdict::{Fail, Incomplete, Pass};
    let cases: [(&str, Option<S>, Verdict, &[Reason]); 22] = [
        ("killed", Some(S::Killed), Pass, &[]),
        ("killed", Some(S::Timeout), Pass, &[]),
        ("killed", Some(S::Survived), Fail, &[]),
        ("killed", Some(S::NoCoverage), Fail, &[]),
        ("timeout", Some(S::Survived), Fail, &[]),
        ("killed", None, Incomplete, &[Reason::MutantNotInRun]),
        ("killed", Some(S::Flaky), Incomplete, &[Reason::Flaky]),
        (
            "killed",
            Some(S::Equivalent),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        (
            "killed",
            Some(S::CompileError),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        (
            "killed",
            Some(S::Pruned),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        (
            "killed",
            Some(S::NotKilledByTarget),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        ("flaky", Some(S::Survived), Incomplete, &[Reason::Flaky]),
        ("flaky", Some(S::Flaky), Pass, &[]),
        ("flaky", Some(S::Killed), Pass, &[]),
        (
            "not_killed_by_target",
            Some(S::Survived),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        // A `--recheck` report can be complete with a `pending` mutant.
        (
            "pending",
            Some(S::Survived),
            Incomplete,
            &[Reason::NoTestResult],
        ),
        ("pending", Some(S::Killed), Pass, &[]),
        ("pruned", Some(S::Pruned), Pass, &[]),
        ("survived", Some(S::Survived), Pass, &[]),
        ("survived", Some(S::Flaky), Pass, &[]),
        ("survived", None, Pass, &[]),
        ("equivalent", Some(S::Survived), Pass, &[]),
    ];
    for (before, now, expected, reasons) in cases {
        assert_eq!(
            one(before, now),
            (expected, reasons.to_vec()),
            "{before} -> {now:?}"
        );
    }
}

#[test]
fn a_changed_file_is_the_only_reason_for_its_mutants() {
    let compare = compare(
        &[saved("a", "killed", &["t"]), saved("b", "killed", &["t"])],
        Some("old"),
        &[
            current("a", 1, MutantStatus::Survived),
            current("new", 1, MutantStatus::Killed),
        ],
        Some("new"),
    );
    assert_eq!(
        verdict(&compare),
        (Verdict::Incomplete, vec![Reason::ProductionChanged])
    );
    let gate = compare.gate.as_ref().unwrap();
    assert_eq!(gate.reasons[0].files, [FILE]);
    assert!(gate.reasons[0].mutants.is_empty());

    let error = incomplete_error(&compare).unwrap();
    assert_eq!(error.exit_code, 2);
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_COMPARE_INCOMPLETE")
    );
    assert!(error.message.contains(FILE), "{}", error.message);
    let human = super::super::render(&compare);
    assert!(!human.contains("No mutant lost"), "{human}");
    assert!(
        error.message.contains("1 mutant also lost detection"),
        "{}",
        error.message
    );
}

#[test]
fn a_file_without_an_equal_digest_in_both_reports_gives_no_verdict() {
    let before = [saved("a", "killed", &["t"])];
    let now = [current("a", 1, MutantStatus::Killed)];
    for (before_digest, now_digest) in [(None, Some("d")), (Some("d"), None)] {
        assert_eq!(
            verdict(&compare(&before, before_digest, &now, now_digest)),
            (Verdict::Incomplete, vec![Reason::NoDigest])
        );
    }
    assert_eq!(
        verdict(&compare(&before, Some("d"), &[], None)),
        (Verdict::Incomplete, vec![Reason::FileNotInRun])
    );
}

#[test]
fn a_saved_report_without_a_detected_mutant_gives_no_verdict() {
    for before in [vec![], vec![saved("a", "survived", &[])]] {
        let compare = compare(
            &before,
            Some("d"),
            &[current("a", 1, MutantStatus::Survived)],
            Some("d"),
        );
        assert_eq!(
            verdict(&compare),
            (Verdict::Incomplete, vec![Reason::NoDetectedMutant])
        );
    }
}

/// One attempt of a retried mutant. No killers mean that the tests passed.
fn attempt(killers: &[&str]) -> MutantAttempt {
    MutantAttempt {
        status: if killers.is_empty() {
            MutantStatus::Survived
        } else {
            MutantStatus::Killed
        },
        duration_ms: None,
        killed_by: killers.first().map(ToString::to_string),
        killing_tests: killers.iter().map(ToString::to_string).collect(),
        kill_matrix_complete: false,
        failure_kind: None,
        detail: None,
        watchdog: false,
    }
}

/// The mutant `f`, which `t` kills in one of its two attempts and `stable`
/// kills in both.
fn retried(status: MutantStatus) -> MutantResult {
    let mut mutant = current("f", 1, status);
    mutant.attempts = vec![attempt(&["t", "stable"]), attempt(&["stable"])];
    mutant
}

/// A kill that did not repeat proves no other kill of the same test, so the
/// loss of its mutants is not proven. Another named killer proves it.
#[test]
fn a_loss_needs_a_killing_test_that_is_not_flaky() {
    let lost_with = |status: MutantStatus, killers: &[&str]| {
        let now = [retried(status), current("a", 1, MutantStatus::Survived)];
        let before = [saved("f", "survived", &[]), saved("a", "killed", killers)];
        verdict(&compare(&before, Some("d"), &now, Some("d")))
    };
    // A verdict document makes a flaky mutant `equivalent`.
    for status in [MutantStatus::Flaky, MutantStatus::Equivalent] {
        assert_eq!(
            lost_with(status, &["t"]),
            (Verdict::Incomplete, vec![Reason::Flaky])
        );
        for killers in [&["t", "u"][..], &["stable"], &[]] {
            assert_eq!(
                lost_with(status, killers),
                (Verdict::Fail, vec![]),
                "{killers:?}"
            );
        }
    }

    let mut saved_flaky = saved("f", "flaky", &[]);
    saved_flaky["attempts"] = json!([
        { "status": "killed", "killed_by": "t" },
        { "status": "survived" },
    ]);
    let compare = compare(
        &[saved_flaky, saved("a", "killed", &["t"])],
        Some("d"),
        &[
            current("f", 1, MutantStatus::Killed),
            current("a", 1, MutantStatus::Survived),
        ],
        Some("d"),
    );
    assert_eq!(
        verdict(&compare),
        (Verdict::Incomplete, vec![Reason::Flaky])
    );
}

/// A mutant that only a flaky test still kills can have lost its protection.
#[test]
fn a_pass_needs_a_killing_test_that_is_not_flaky() {
    let kept_by = |killers: &[&str]| {
        let mut kept = current("a", 1, MutantStatus::Killed);
        kept.killing_tests = killers.iter().map(ToString::to_string).collect();
        let before = [saved("f", "survived", &[]), saved("a", "killed", &["u"])];
        let now = [retried(MutantStatus::Flaky), kept];
        verdict(&compare(&before, Some("d"), &now, Some("d")))
    };
    assert_eq!(kept_by(&["t"]), (Verdict::Incomplete, vec![Reason::Flaky]));
    assert_eq!(kept_by(&["t", "u"]), (Verdict::Pass, vec![]));
    assert_eq!(kept_by(&["stable"]), (Verdict::Pass, vec![]));
}

/// Host load can cause a clock timeout, so its loss proves nothing.
#[test]
fn a_lost_clock_timeout_gives_no_verdict() {
    for (cause, now, expected) in [
        ("clock", MutantStatus::Survived, Verdict::Incomplete),
        ("clock", MutantStatus::Timeout, Verdict::Pass),
        ("loop_check", MutantStatus::Survived, Verdict::Fail),
    ] {
        let mut before = saved("a", "timeout", &[]);
        before["timeout_cause"] = json!(cause);
        let compare = compare(&[before], Some("d"), &[current("a", 1, now)], Some("d"));
        assert_eq!(verdict(&compare).0, expected, "{cause} -> {now:?}");
    }
}

#[test]
fn the_gate_entry_has_the_lost_mutants_and_is_skipped_without_a_verdict() {
    let before = [saved("a", "killed", &["t"])];
    let entry = |status: MutantStatus, digest: &str| {
        let now = [current("a", 1, status)];
        outcome(Some(&compare(&before, Some("d"), &now, Some(digest))))
    };
    assert_eq!(
        entry(MutantStatus::Survived, "d"),
        GateOutcome::measured(GateStatus::Fail, true, 1.0, 0.0)
    );
    assert_eq!(
        entry(MutantStatus::Killed, "d"),
        GateOutcome::measured(GateStatus::Pass, true, 0.0, 0.0)
    );
    let skipped = GateOutcome::new(GateStatus::Skipped, true);
    assert_eq!(entry(MutantStatus::Killed, "changed"), skipped);
    assert_eq!(outcome(None), skipped, "a partial run has no compare");
}
