//! The clock share of the score line (issue #5994).

use fallow_output::MutantTimeoutCause;

use super::*;

fn timeout(id: &str, line: u32, cause: MutantTimeoutCause) -> MutantResult {
    MutantResult {
        timeout_cause: Some(cause),
        ..mutant(id, "src/a.ts", line, MutantStatus::Timeout)
    }
}

#[test]
fn the_score_line_names_the_clock_timeouts_and_their_points() {
    let report = report(
        vec![
            timeout("m1", 1, MutantTimeoutCause::Clock),
            timeout("m2", 2, MutantTimeoutCause::LoopCheck),
            mutant("m3", "src/a.ts", 3, MutantStatus::Killed),
            mutant("m4", "src/a.ts", 4, MutantStatus::Survived),
        ],
        Vec::new(),
    );
    assert_eq!(report.summary.clock_timeouts, 1);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["summary"]["clock_timeouts"], 1);
    assert_eq!(json["mutants"][0]["timeout_cause"], "clock");
    assert_eq!(json["mutants"][1]["timeout_cause"], "loop_check");
    let text = run_text(&report, &OPTIONS);
    assert!(
        text.contains("timeout 2 (1 by the clock, 25.0 points of the score)"),
        "{text}"
    );
}

#[test]
fn a_run_without_a_clock_timeout_keeps_the_plain_timeout_count() {
    let report = report(
        vec![
            timeout("m1", 1, MutantTimeoutCause::LoopCheck),
            mutant("m2", "src/a.ts", 2, MutantStatus::Killed),
        ],
        Vec::new(),
    );
    assert_eq!(report.summary.clock_timeouts, 0);
    let text = run_text(&report, &OPTIONS);
    assert!(text.contains("timeout 1  "), "{text}");
    assert!(!text.contains("by the clock"), "{text}");
}
