//! Tests of the limits on `safe_to_delete` in `coverage analyze --cloud`: a
//! function with a same-file use, or with positive or unknown runtime evidence
//! near it, never gets that verdict.

use fallow_output::{RuntimeCoverageConfidence, RuntimeCoverageReport, RuntimeCoverageVerdict};
use serde_json::json;

use crate::coverage::analyze::tests::{
    cloud_context, cloud_function, fixture_static_index_at, static_index_with, static_info,
};
use crate::coverage::analyze::{StaticFunctionInfo, StaticIndex, merge_cloud_snapshot};
use crate::coverage::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeFunction, CloudTrackingState,
};

const PEERS: [&str; 8] = ["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8"];

/// An index with `functions` plus called peers, so that the share of matched
/// cloud functions stays above the join limit.
fn index_with_peers(mut functions: Vec<StaticFunctionInfo>) -> StaticIndex {
    for (line, name) in (1..).step_by(10).zip(PEERS) {
        functions.push(static_info("src/peers.ts", name, line, line + 5));
    }
    static_index_with(functions)
}

fn cold(path: &str, name: &str, start: u32, end: u32) -> CloudRuntimeFunction {
    let mut row = cloud_function(path, name, Some(start), Some(start), Some(end));
    row.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    row
}

fn called(path: &str, name: &str, start: u32, end: u32, hits: u64) -> CloudRuntimeFunction {
    let mut row = cold(path, name, start, end);
    row.tracking_state = CloudTrackingState::Called;
    row.hit_count = Some(hits);
    row
}

fn with_peers(mut rows: Vec<CloudRuntimeFunction>) -> Vec<CloudRuntimeFunction> {
    for (line, name) in (1..).step_by(10).zip(PEERS) {
        rows.push(called("src/peers.ts", name, line, line + 5, 1));
    }
    rows
}

fn report(index: &StaticIndex, rows: Vec<CloudRuntimeFunction>) -> RuntimeCoverageReport {
    let rows = with_peers(rows);
    let mut snapshot = cloud_context(rows.len(), 0);
    snapshot.functions = rows;
    merge_cloud_snapshot(&snapshot, index, 100).report
}

fn verdict(
    report: &RuntimeCoverageReport,
    function: &str,
    line: u32,
) -> (RuntimeCoverageVerdict, RuntimeCoverageConfidence) {
    report
        .findings
        .iter()
        .find(|finding| finding.function == function && finding.line == line)
        .map_or_else(
            || panic!("no finding for {function}:{line}: {:?}", report.findings),
            |finding| (finding.verdict, finding.confidence),
        )
}

const LOW_REVIEW: (RuntimeCoverageVerdict, RuntimeCoverageConfidence) = (
    RuntimeCoverageVerdict::ReviewRequired,
    RuntimeCoverageConfidence::Low,
);
const MEDIUM_REVIEW: (RuntimeCoverageVerdict, RuntimeCoverageConfidence) = (
    RuntimeCoverageVerdict::ReviewRequired,
    RuntimeCoverageConfidence::Medium,
);
const SAFE: (RuntimeCoverageVerdict, RuntimeCoverageConfidence) = (
    RuntimeCoverageVerdict::SafeToDelete,
    RuntimeCoverageConfidence::High,
);

/// Findings of a project where `src/index.ts` imports only `used1` and
/// `Store` of `src/lib.ts`. Every row is a clean runtime-observed zero.
fn lib_report(
    source: &str,
    rows: &[(&str, u32, u32)],
) -> (tempfile::TempDir, RuntimeCoverageReport) {
    let (dir, index) = fixture_static_index_at(
        &[
            (
                "src/index.ts",
                "import { used1, Store } from './lib';\nused1();\nnew Store().boot(true);\n",
            ),
            ("src/lib.ts", source),
        ],
        r#"{"name":"fixture","version":"0.0.0","type":"module","main":"src/index.ts"}"#,
    );
    let rows = rows
        .iter()
        .map(|(name, start, end)| cold("src/lib.ts", name, *start, *end))
        .collect::<Vec<_>>();
    let mut snapshot = cloud_context(rows.len(), 0);
    snapshot.functions = rows;
    (dir, merge_cloud_snapshot(&snapshot, &index, 100).report)
}

#[test]
fn unused_export_with_a_same_file_caller_is_not_safe_to_delete() {
    let source = "\
export function used1(x?: number) {
  return x === 99 ? cold(1) : 1;
}
export function cold(a: number) {
  return a;
}
export const arrow = () => {
  return 3;
};
export const table = { arrow };
export function dead() {
  return dead.name;
}
export class Store { boot(_: boolean) {} }
";
    let (_dir, report) = lib_report(source, &[("cold", 4, 6), ("arrow", 7, 9), ("dead", 11, 13)]);

    assert_eq!(
        verdict(&report, "cold", 4).0,
        RuntimeCoverageVerdict::ReviewRequired
    );
    assert_eq!(
        verdict(&report, "arrow", 7).0,
        RuntimeCoverageVerdict::ReviewRequired
    );
    // A reference inside the function itself does not keep it alive.
    assert_eq!(verdict(&report, "dead", 11), SAFE);
}

#[test]
fn method_does_not_take_the_status_of_a_same_name_export() {
    let source = "\
export function used1() {}
export const reset = 1;
export class Store {
  reset() {
    return 1;
  }
  boot(flag: boolean) {
    if (flag) this.reset();
  }
}
";
    let (_dir, report) = lib_report(source, &[("reset", 4, 6)]);

    assert_eq!(
        verdict(&report, "reset", 4).0,
        RuntimeCoverageVerdict::ReviewRequired
    );
}

#[test]
fn unmatched_call_evidence_caps_the_function_that_shares_its_name_or_line() {
    let index = index_with_peers(vec![static_info("src/a.ts", "cold", 8, 12)]);
    let mut no_line = called("src/a.ts", "cold", 8, 12, 9);
    no_line.line_number = None;
    no_line.start_line = None;
    let mut other_id = called("src/a.ts", "cold", 999, 1003, 9);
    other_id.stable_id = Some("fallow:fn:ffffffffffffffff".to_owned());
    let mut earlier = cold("src/a.ts", "cold", 40, 44);
    earlier.extra.insert(
        "previous_deployment_history".to_owned(),
        json!({ "deployments_called": 3, "deployments_observed": 4 }),
    );
    let mut unknown = cold("src/a.ts", "cold", 40, 44);
    unknown.tracking_state = CloudTrackingState::Unknown;

    for (case, row) in [
        ("moved", called("src/a.ts", "cold", 20, 24, 7000)),
        (
            "member name",
            called("src/a.ts", "Store.cold", 20, 24, 7000),
        ),
        ("anonymous", called("src/a.ts", "(anonymous)", 8, 12, 999)),
        ("no line", no_line),
        ("other stable id", other_id),
        ("earlier deployment", earlier),
        ("unknown state", unknown),
    ] {
        for rows in [
            vec![cold("src/a.ts", "cold", 8, 12), row.clone()],
            vec![row, cold("src/a.ts", "cold", 8, 12)],
        ] {
            let report = report(&index, rows);
            assert_eq!(verdict(&report, "cold", 8), LOW_REVIEW, "{case}");
            assert!(report.hot_paths.is_empty(), "{case}");
        }
    }
}

#[test]
fn unmatched_call_evidence_of_a_tied_path_caps_each_candidate_file() {
    let index = index_with_peers(vec![
        static_info("packages/api/src/lib.ts", "cold", 8, 12),
        static_info("packages/web/src/lib.ts", "cold", 8, 12),
    ]);
    let report = report(
        &index,
        vec![
            cold("packages/api/src/lib.ts", "cold", 8, 12),
            called("src/lib.ts", "cold", 8, 12, 7000),
        ],
    );
    assert_eq!(verdict(&report, "cold", 8), LOW_REVIEW);
}

/// `/app` can stand for any folder of the repository, so a called row below it
/// can come from each local file that has the same file name.
#[test]
fn call_evidence_of_an_unproven_path_caps_each_file_that_can_have_sent_it() {
    let shared = "packages/shared/src/index.ts";
    let web = "packages/web/src/index.ts";
    let repo_path = |mut row: CloudRuntimeFunction, path: &str| {
        row.repo_path = Some(path.to_owned());
        row
    };
    let runtime = |path: &str| called(path, "init", 8, 12, 7000);
    let anonymous = called("/app/src/index.ts", "(anonymous)", 8, 12, 7000);
    let proven_prefix = repo_path(runtime("/app/src/index.ts"), "src/index.ts");

    for (case, locals, row) in [
        ("absolute", vec![shared, web], runtime("/app/src/index.ts")),
        ("one candidate", vec![shared], runtime("/app/src/index.ts")),
        (
            "prefix without a slash",
            vec![shared, web],
            runtime("app/src/index.ts"),
        ),
        (
            "prefix that looks like a local folder",
            vec!["packages/api/index.ts", "packages/app/index.ts"],
            runtime("/usr/src/app/index.ts"),
        ),
        ("anonymous", vec![shared, web], anonymous),
        ("short repo_path", vec![shared, web], proven_prefix),
        (
            "row that joins the root file",
            vec![shared, web, "src/index.ts"],
            runtime("/app/src/index.ts"),
        ),
    ] {
        let index = index_with_peers(
            locals
                .iter()
                .map(|path| static_info(path, "init", 8, 12))
                .collect(),
        );
        let mut rows: Vec<_> = locals
            .iter()
            .filter(|path| **path != "src/index.ts")
            .map(|path| cold(path, "init", 8, 12))
            .collect();
        let expected = rows.len();
        rows.push(row);
        let report = report(&index, rows);
        assert_eq!(report.findings.len(), expected, "{case}");
        for finding in &report.findings {
            assert_eq!(
                (finding.verdict, finding.confidence),
                LOW_REVIEW,
                "{case}: {}",
                finding.path.display()
            );
        }
    }

    // A proven path names its file, so it says nothing about another file.
    let index = index_with_peers(vec![
        static_info(shared, "init", 8, 12),
        static_info(web, "init", 8, 12),
    ]);
    for (case, row) in [
        ("relative", runtime(web)),
        ("repo_path", repo_path(runtime("/app/src/index.ts"), web)),
        (
            "deleted file",
            repo_path(runtime("/app/src/index.ts"), "packages/old/src/index.ts"),
        ),
    ] {
        let report = report(&index, vec![cold(shared, "init", 8, 12), row]);
        assert_eq!(verdict(&report, "init", 8), SAFE, "{case}");
    }
}

/// The checkout is six lines ahead of the deployment, so each row of one
/// method sits on the start line of another method with the same name.
#[test]
fn shifted_row_of_a_duplicate_name_is_not_safe_to_delete() {
    let ahead = index_with_peers(vec![
        static_info("src/a.ts", "render", 10, 14),
        static_info("src/a.ts", "render", 16, 20),
    ]);
    let hot_then_cold = vec![
        called("src/a.ts", "render", 4, 8, 7000),
        cold("src/a.ts", "render", 10, 14),
    ];
    assert_eq!(
        verdict(&report(&ahead, hot_then_cold.clone()), "render", 10),
        LOW_REVIEW
    );

    // Without the called row, only the layout of the name shows the shift.
    let cold_only = vec![cold("src/a.ts", "render", 10, 14)];
    assert_eq!(
        verdict(&report(&ahead, cold_only), "render", 10),
        MEDIUM_REVIEW
    );

    // A new class of the same shape above the others matches the called row.
    let new_class_above = index_with_peers(vec![
        static_info("src/a.ts", "render", 4, 8),
        static_info("src/a.ts", "render", 10, 14),
        static_info("src/a.ts", "render", 16, 20),
    ]);
    assert_eq!(
        verdict(&report(&new_class_above, hot_then_cold), "render", 10),
        MEDIUM_REVIEW
    );
}

#[test]
fn duplicate_name_with_the_same_layout_keeps_safe_to_delete() {
    let index = index_with_peers(vec![
        static_info("src/a.ts", "render", 4, 8),
        static_info("src/a.ts", "render", 10, 14),
    ]);
    let rows = |end_line| {
        let mut row = cold("src/a.ts", "render", 10, 14);
        row.end_line = end_line;
        vec![called("src/a.ts", "render", 4, 8, 7000), row]
    };
    assert_eq!(verdict(&report(&index, rows(Some(14))), "render", 10), SAFE);
    assert_eq!(
        verdict(&report(&index, rows(Some(15))), "render", 10),
        MEDIUM_REVIEW
    );
    assert_eq!(
        verdict(&report(&index, rows(None)), "render", 10),
        MEDIUM_REVIEW
    );
}

#[test]
fn single_never_called_row_keeps_its_hits() {
    let index = index_with_peers(vec![static_info("src/a.ts", "cold", 8, 12)]);
    let mut row = cold("src/a.ts", "cold", 8, 12);
    row.hit_count = Some(42);

    let report = report(&index, vec![row]);

    assert_eq!(
        verdict(&report, "cold", 8),
        (
            RuntimeCoverageVerdict::Unknown,
            RuntimeCoverageConfidence::Low
        )
    );
    assert_eq!(report.findings[0].invocations, Some(42));
}

#[test]
fn row_merge_keeps_unknown_states() {
    let index = index_with_peers(vec![static_info("src/a.ts", "cold", 8, 12)]);
    let base = || cold("src/a.ts", "cold", 8, 12);
    let mut unknown_state = base();
    unknown_state.tracking_state = CloudTrackingState::Unknown;
    let mut known_period = base();
    known_period.period_tracking_state = Some(CloudTrackingState::NeverCalled);
    let mut unknown_period = base();
    unknown_period.period_tracking_state = Some(CloudTrackingState::Unknown);

    for pair in [
        [base(), unknown_state],
        [known_period, unknown_period.clone()],
        [base(), unknown_period],
    ] {
        let mut reversed = pair.to_vec();
        reversed.reverse();
        assert_eq!(
            verdict(&report(&index, pair.to_vec()), "cold", 8),
            LOW_REVIEW
        );
        assert_eq!(verdict(&report(&index, reversed), "cold", 8), LOW_REVIEW);
    }
}

fn report_with_header(header: &serde_json::Value) -> RuntimeCoverageReport {
    let index = index_with_peers(vec![static_info("src/a.ts", "cold", 8, 12)]);
    let rows = with_peers(vec![cold("src/a.ts", "cold", 8, 12)]);
    let mut snapshot = cloud_context(rows.len(), 0);
    snapshot.functions = rows;
    snapshot.actionable = header
        .get("actionable")
        .and_then(serde_json::Value::as_bool);
    snapshot.verdict = header
        .get("verdict")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if let Some(cap) = header.get("confidence_cap") {
        snapshot
            .extra
            .insert("confidence_cap".to_owned(), cap.clone());
    }
    merge_cloud_snapshot(&snapshot, &index, 100).report
}

#[test]
fn cloud_that_is_not_actionable_gives_no_safe_to_delete() {
    let report = report_with_header(&json!({ "actionable": false }));
    assert!(!report.actionable);
    assert_eq!(verdict(&report, "cold", 8), MEDIUM_REVIEW);
    assert_eq!(report.findings[0].actions[0].kind, "review-runtime");
}

#[test]
fn non_action_verdict_of_the_cloud_gives_no_safe_to_delete() {
    for header in [
        json!({ "verdict": "insufficient_evidence" }),
        json!({ "verdict": "insufficient_evidence", "actionable": true }),
        json!({ "verdict": "newer_non_action_verdict" }),
    ] {
        let report = report_with_header(&header);
        assert!(!report.actionable, "{header}");
        assert_eq!(
            report.actionability_verdict.as_deref(),
            header["verdict"].as_str(),
            "{header}"
        );
        assert_eq!(verdict(&report, "cold", 8), MEDIUM_REVIEW, "{header}");
    }
    let report = report_with_header(&json!({ "verdict": null }));
    assert!(report.actionable);
    assert_eq!(verdict(&report, "cold", 8), SAFE);
}

#[test]
fn low_or_unreadable_confidence_cap_gives_no_safe_to_delete() {
    let unrecognized = "cloud_confidence_cap_unrecognized";
    for (cap, confidence, warns) in [
        (
            json!({ "max": "low", "reasons": null }),
            RuntimeCoverageConfidence::Low,
            false,
        ),
        (
            json!({ "max": "none" }),
            RuntimeCoverageConfidence::None,
            false,
        ),
        (
            json!({ "max": "very_low" }),
            RuntimeCoverageConfidence::Low,
            true,
        ),
        (
            json!({ "reasons": ["x"] }),
            RuntimeCoverageConfidence::Low,
            true,
        ),
        (json!("low"), RuntimeCoverageConfidence::Low, true),
        (json!(["high"]), RuntimeCoverageConfidence::Low, true),
        (json!(["high", ["x"]]), RuntimeCoverageConfidence::Low, true),
        (
            json!({ "max": { "high": null } }),
            RuntimeCoverageConfidence::Low,
            true,
        ),
    ] {
        let report = report_with_header(&json!({ "confidence_cap": cap }));
        assert_eq!(
            verdict(&report, "cold", 8),
            (RuntimeCoverageVerdict::ReviewRequired, confidence),
            "{cap}"
        );
        assert_eq!(
            report
                .warnings
                .iter()
                .any(|warning| warning.code == unrecognized),
            warns,
            "{cap}"
        );
        assert!(report.summary.confidence_cap.is_some(), "{cap}");
    }

    for cap in [
        json!(null),
        json!({ "max": "high", "reasons": null }),
        json!({ "max": "medium" }),
    ] {
        let report = report_with_header(&json!({ "confidence_cap": cap }));
        assert_eq!(
            verdict(&report, "cold", 8).0,
            RuntimeCoverageVerdict::SafeToDelete,
            "{cap}"
        );
    }
}

#[test]
fn exact_path_wins_over_a_longer_local_path() {
    let index = index_with_peers(vec![
        static_info("src/lib.ts", "cold", 8, 12),
        static_info("packages/api/src/lib.ts", "cold", 8, 12),
    ]);
    let report = report(&index, vec![cold("src/lib.ts", "cold", 8, 12)]);

    assert_eq!(verdict(&report, "cold", 8), SAFE);
    assert_eq!(
        report.findings[0].path,
        std::path::PathBuf::from("src/lib.ts")
    );
}

#[test]
fn unproven_container_path_is_not_safe_to_delete() {
    let index = index_with_peers(vec![static_info("src/lib.ts", "cold", 8, 12)]);
    let container = || cold("/app/src/lib.ts", "cold", 8, 12);
    assert_eq!(
        verdict(&report(&index, vec![container()]), "cold", 8),
        MEDIUM_REVIEW
    );

    let mut other_service = container();
    other_service.repo_path = Some("packages/api/src/lib.ts".to_owned());
    assert_eq!(
        verdict(&report(&index, vec![other_service]), "cold", 8),
        MEDIUM_REVIEW
    );

    let mut proven = container();
    proven.repo_path = Some("src/lib.ts".to_owned());
    assert_eq!(verdict(&report(&index, vec![proven]), "cold", 8), SAFE);
}

/// Adds one row with positive or unknown evidence near a cold function, at
/// each place and in each order, and expects no `safe_to_delete` for it.
#[test]
fn no_function_near_positive_or_unknown_evidence_is_safe_to_delete() {
    type Evidence = (&'static str, fn(&mut CloudRuntimeFunction));
    let evidence: [Evidence; 7] = [
        ("called", |row| {
            row.tracking_state = CloudTrackingState::Called;
            row.hit_count = Some(7000);
        }),
        ("called without a count", |row| {
            row.tracking_state = CloudTrackingState::Called;
            row.hit_count = None;
        }),
        ("hits on never_called", |row| row.hit_count = Some(1)),
        ("unknown state", |row| {
            row.tracking_state = CloudTrackingState::Unknown;
            row.hit_count = None;
        }),
        ("called in the period", |row| {
            row.period_tracking_state = Some(CloudTrackingState::Called);
        }),
        ("unknown period", |row| {
            row.period_tracking_state = Some(CloudTrackingState::Unknown);
        }),
        ("called earlier", |row| {
            row.extra.insert(
                "previous_deployment_history".to_owned(),
                json!({ "deployments_called": 1, "deployments_observed": 2 }),
            );
        }),
    ];
    let names = [
        "render",
        "Store.render",
        "get render",
        "(anonymous)",
        "<arrow>",
    ];
    let paths = ["src/a.ts", "/app/src/a.ts", "a.ts"];
    let single = vec![static_info("src/a.ts", "render", 30, 34)];
    let duplicate = vec![
        static_info("src/a.ts", "render", 30, 34),
        static_info("src/a.ts", "render", 36, 40),
    ];

    for locals in [single, duplicate] {
        let index = index_with_peers(locals.clone());
        for (state, apply) in evidence {
            for name in names {
                // An anonymous row is near only on the line of the function.
                let lines = if name.starts_with(['(', '<']) {
                    30..=30
                } else {
                    18..=42
                };
                for (path, line) in paths
                    .iter()
                    .flat_map(|path| lines.clone().map(move |line| (*path, line)))
                {
                    let mut near = cold(path, name, line, line + 4);
                    apply(&mut near);
                    let base = cold("src/a.ts", "render", 30, 34);
                    for rows in [
                        vec![base.clone(), near.clone()],
                        vec![near.clone(), base.clone()],
                        vec![near.clone(), base.clone(), base, near],
                    ] {
                        let report = report(&index, rows);
                        // A row that sits on the second `render` proves
                        // the layout of both, so the first row is its own.
                        let own_row = locals.len() == 2 && line == 36 && !name.starts_with('(');
                        assert!(
                            own_row
                                || report.findings.iter().all(|finding| finding.verdict
                                    != RuntimeCoverageVerdict::SafeToDelete),
                            "{state} {name} {path}:{line} with {} locals: {:?}",
                            locals.len(),
                            report.findings
                        );
                    }
                }
            }
        }
    }
}
