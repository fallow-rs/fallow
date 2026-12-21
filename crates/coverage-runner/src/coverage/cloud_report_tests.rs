//! Tests of the evidence fields that `coverage analyze --cloud` copies from
//! the Fallow Cloud runtime-context body. Each test reads a wire body, so the
//! report shows what a real cloud answer gives.

use serde_json::{Value, json};

use crate::coverage::analyze::tests::static_info;
use crate::coverage::analyze::{StaticIndex, index_static_function, merge_cloud_snapshot};
use crate::coverage::cloud_client::CloudRuntimeContext;

/// A runtime-context body with one never-called function in `src/a.ts` and
/// one called function in `src/api.ts`. `function_extra` adds fields to both
/// function rows. `evidence_window` is the top-level field, `Value::Null`
/// for an older cloud that omits it.
fn snapshot(function_extra: &Value, evidence_window: &Value) -> CloudRuntimeContext {
    let mut cold = json!({
        "file_path": "src/a.ts", "function_name": "oldFlow",
        "line_number": 10, "start_line": 10, "end_line": 20,
        "hit_count": 0, "tracking_state": "never_called",
        "never_called_source": "runtime_observed", "deployments_observed": 1
    });
    let mut hot = json!({
        "file_path": "src/api.ts", "function_name": "handler",
        "line_number": 10, "start_line": 10, "end_line": 22,
        "hit_count": 20000, "tracking_state": "called", "deployments_observed": 1
    });
    for row in [&mut cold, &mut hot] {
        if let (Some(row), Some(extra)) = (row.as_object_mut(), function_extra.as_object()) {
            row.extend(extra.clone());
        }
    }
    let mut body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 2,
            "functions_hit": 1, "functions_unhit": 1, "functions_untracked": 0,
            "coverage_percent": 50.0
        },
        "functions": [cold, hot],
        "blast_radius": [{
            "id": "fallow:blast:cloud0001", "file": "src/api.ts", "function": "handler",
            "line": 10, "caller_count": null, "caller_count_weighted_by_traffic": null,
            "risk_band": "unknown", "production_callers": null
        }]
    });
    if !evidence_window.is_null() {
        body["evidence_window"] = evidence_window.clone();
    }
    serde_json::from_value(body).expect("runtime-context body parses")
}

fn index() -> StaticIndex {
    let mut index = StaticIndex::default();
    index_static_function(
        &mut index,
        "src/a.ts",
        static_info("src/a.ts", "oldFlow", 10, 20),
    );
    index_static_function(
        &mut index,
        "src/api.ts",
        static_info("src/api.ts", "handler", 10, 22),
    );
    index
}

fn report_json(snapshot: &CloudRuntimeContext) -> Value {
    let report = merge_cloud_snapshot(snapshot, &index(), 100).report;
    serde_json::to_value(report).expect("report serializes")
}

/// The cloud has no instance count. `summary.deployments_seen` counts only
/// the deployments of the coverage window, so the capture quality must not
/// present it as the number of instances.
#[test]
fn cloud_capture_quality_has_no_instance_count() {
    let report = report_json(&snapshot(&json!({}), &Value::Null));

    let quality = &report["summary"]["capture_quality"];
    assert!(quality.is_object(), "cloud data emits capture quality");
    assert_eq!(quality.get("instances_observed"), None);
}

/// `evidence_window.deployments_in_period` counts the deployments with
/// production runtime in the whole window. The report keeps it next to
/// `deployments_seen`, which covers only the coverage window.
#[test]
fn cloud_summary_reports_deployments_in_period() {
    let window = json!({ "observed_hours": 20.0, "deployments_in_period": 19 });
    let report = report_json(&snapshot(&json!({}), &window));

    assert_eq!(report["summary"]["deployments_seen"], 1);
    assert_eq!(report["summary"]["deployments_in_period"], 19);
}

/// An older cloud sends no `deployments_in_period`. The field is then absent,
/// not zero.
#[test]
fn cloud_summary_omits_deployments_in_period_from_an_older_cloud() {
    let report = report_json(&snapshot(&json!({}), &Value::Null));

    assert_eq!(report["summary"].get("deployments_in_period"), None);
}

/// The deployments that observed a function: the current deployment plus
/// the earlier deployments in `previous_deployment_history`.
#[test]
fn cloud_finding_counts_earlier_deployments_from_the_history() {
    let history = json!({
        "previous_deployment_history": {
            "deployments_observed": 18, "deployments_called": 0,
            "last_called_deployment_sha": null, "last_called_at": null,
            "truncated": false, "history_span_days": 3.5
        }
    });
    let report = report_json(&snapshot(&history, &Value::Null));

    assert_eq!(
        report["findings"][0]["evidence"]["deployments_observed"],
        19
    );
}

/// Without a history the count stays the count of the coverage window.
#[test]
fn cloud_finding_without_history_keeps_the_window_count() {
    let report = report_json(&snapshot(&json!({}), &Value::Null));

    assert_eq!(report["findings"][0]["evidence"]["deployments_observed"], 1);
}

/// `covered_by_test` is three-state on the cloud: a test called the function,
/// a test tracked it with zero calls, or there is no test evidence.
#[test]
fn cloud_finding_test_coverage_follows_covered_by_test() {
    for (covered_by_test, expected) in [
        (json!(true), "covered"),
        (json!(false), "not_covered"),
        (Value::Null, "unknown"),
    ] {
        let extra = json!({ "covered_by_test": covered_by_test });
        let report = report_json(&snapshot(&extra, &Value::Null));

        assert_eq!(
            report["findings"][0]["evidence"]["test_coverage"], expected,
            "covered_by_test {covered_by_test}"
        );
    }
}

/// An older cloud sends no `covered_by_test`. No test evidence is not
/// evidence that no test covers the function.
#[test]
fn cloud_finding_without_test_evidence_is_unknown() {
    let report = report_json(&snapshot(&json!({}), &Value::Null));

    assert_eq!(
        report["findings"][0]["evidence"]["test_coverage"],
        "unknown"
    );
}

/// A cold finding with `review_required` from one new deployment. `extra`
/// adds fields to the never-called row.
fn cold_finding(extra: &Value) -> Value {
    let mut index = StaticIndex::default();
    let mut info = static_info("src/a.ts", "oldFlow", 10, 20);
    info.static_used = true;
    index_static_function(&mut index, "src/a.ts", info);
    let snapshot = snapshot(extra, &Value::Null);
    let report = merge_cloud_snapshot(&snapshot, &index, 100).report;
    let report = serde_json::to_value(report).expect("report serializes");
    report["findings"][0].clone()
}

/// The function ran in an earlier deployment of the period and only the
/// newest deployment has not called it yet. That is weak cold evidence.
#[test]
fn cloud_cold_finding_called_earlier_in_the_period_is_low_confidence() {
    for extra in [
        json!({ "period_tracking_state": "called" }),
        json!({ "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 2 } }),
    ] {
        let finding = cold_finding(&extra);

        assert_eq!(finding["verdict"], "review_required", "{extra}");
        assert_eq!(finding["confidence"], "low", "{extra}");
        let reason = finding["actions"][0]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(
            reason.contains("earlier deployment"),
            "the action names the reason: {reason}"
        );
    }
}

/// Without a call in the period the cold evidence stays strong. An older
/// cloud that sends neither field keeps the earlier confidence.
#[test]
fn cloud_cold_finding_without_an_earlier_call_keeps_high_confidence() {
    for extra in [
        json!({}),
        json!({
            "period_tracking_state": "never_called",
            "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 0 }
        }),
    ] {
        let finding = cold_finding(&extra);

        assert_eq!(finding["verdict"], "review_required", "{extra}");
        assert_eq!(finding["confidence"], "high", "{extra}");
    }
}

/// The finding of the never-called function, with the local static answer
/// `static_used`. Both functions match, so the join is complete.
fn finding_with_static_use(extra: &Value, static_used: bool) -> Value {
    let mut index = StaticIndex::default();
    let mut info = static_info("src/a.ts", "oldFlow", 10, 20);
    info.static_used = static_used;
    index_static_function(&mut index, "src/a.ts", info);
    index_static_function(
        &mut index,
        "src/api.ts",
        static_info("src/api.ts", "handler", 10, 22),
    );
    let report = merge_cloud_snapshot(&snapshot(extra, &Value::Null), &index, 100).report;
    serde_json::to_value(report).expect("report serializes")["findings"][0].clone()
}

/// A call in an earlier deployment keeps an unused function out of
/// `safe_to_delete`, also when only the history shows the call.
#[test]
fn cloud_history_call_keeps_an_unused_function_in_review() {
    let extra = json!({ "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 3 } });
    let finding = finding_with_static_use(&extra, false);

    assert_eq!(finding["verdict"], "review_required");
    assert_eq!(finding["confidence"], "low");
}

/// `period_tracking_state` is bounded by the period. A history call from
/// before the period does not override a period state of `never_called`.
#[test]
fn cloud_period_state_wins_over_an_older_history_call() {
    let extra = json!({
        "period_tracking_state": "never_called",
        "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 1 }
    });
    let finding = finding_with_static_use(&extra, false);

    assert_eq!(finding["verdict"], "safe_to_delete");
    assert_eq!(finding["confidence"], "high");
}

/// Without a period state, a history call has no known date: the action
/// does not claim that the call was in this period.
#[test]
fn cloud_history_only_reason_does_not_claim_the_period() {
    let extra = json!({ "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 3 } });
    let finding = finding_with_static_use(&extra, true);
    let reason = finding["actions"][0]["description"]
        .as_str()
        .unwrap_or_default();

    assert!(reason.contains("earlier deployment"), "{reason}");
    assert!(!reason.contains("this period"), "{reason}");
}

/// An inventory backfill row has no observed zero on the current
/// deployment, so its action does not claim one.
#[test]
fn cloud_backfill_row_gets_no_current_deployment_reason() {
    let extra =
        json!({ "never_called_source": "inventory_backfill", "period_tracking_state": "called" });
    let finding = finding_with_static_use(&extra, true);
    let reason = finding["actions"][0]["description"]
        .as_str()
        .unwrap_or_default();

    assert!(!reason.contains("current deployment"), "{reason}");
}

/// The history counts the deployments before the current one. A coverage
/// window with more than one deployment can overlap it, so the count is a
/// lower bound and never the sum.
#[test]
fn cloud_finding_with_a_multi_deployment_window_does_not_sum() {
    let extra = json!({
        "deployments_observed": 3,
        "previous_deployment_history": { "deployments_observed": 18, "deployments_called": 0 }
    });
    let finding = finding_with_static_use(&extra, true);

    assert_eq!(finding["evidence"]["deployments_observed"], 18);
}

/// A runtime-context body where half of the functions are untracked, with
/// the cloud `provenance.coverage_source` when `source` is a string.
fn half_untracked_report(source: &Value) -> Value {
    let mut body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 2,
            "functions_hit": 1, "functions_unhit": 1, "functions_untracked": 2,
            "coverage_percent": 50.0
        },
        "functions": []
    });
    if !source.is_null() {
        body["provenance"] = json!({ "coverage_source": source });
    }
    let snapshot: CloudRuntimeContext = serde_json::from_value(body).expect("body parses");
    let report = merge_cloud_snapshot(&snapshot, &index(), 100).report;
    serde_json::to_value(report).expect("report serializes")
}

fn warning_codes(report: &Value) -> Vec<String> {
    report["warnings"]
        .as_array()
        .map(|warnings| {
            warnings
                .iter()
                .filter_map(|warning| warning["code"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Istanbul instruments every function when the module loads, so V8 lazy
/// parsing cannot explain untracked functions. The report keeps the
/// untracked warning but does not blame lazy parsing.
#[test]
fn cloud_istanbul_untracked_warning_does_not_blame_lazy_parsing() {
    let report = half_untracked_report(&json!("istanbul"));

    assert_eq!(
        report["summary"]["capture_quality"]["lazy_parse_warning"],
        false
    );
    assert!(warning_codes(&report).contains(&"high_untracked_ratio".to_owned()));
}

/// Without a coverage source, or with V8, lazy parsing stays the likely
/// cause, and the source-neutral warning names the share.
#[test]
fn cloud_v8_or_unknown_source_keeps_the_lazy_parse_warning() {
    for source in [Value::Null, json!("v8"), json!("mixed")] {
        let report = half_untracked_report(&source);

        assert_eq!(
            report["summary"]["capture_quality"]["lazy_parse_warning"], true,
            "{source}"
        );
        assert!(
            warning_codes(&report).contains(&"high_untracked_ratio".to_owned()),
            "{source}"
        );
    }
}

/// The provenance names the coverage source for a reader of the JSON.
#[test]
fn cloud_provenance_keeps_the_coverage_source() {
    let report = half_untracked_report(&json!("istanbul"));

    assert_eq!(report["provenance"]["coverage_source"], "istanbul");
}

/// A capture with few untracked functions gets no untracked warning.
#[test]
fn cloud_low_untracked_share_has_no_untracked_warning() {
    let report = report_json(&snapshot(&json!({}), &Value::Null));

    assert!(!warning_codes(&report).contains(&"high_untracked_ratio".to_owned()));
}

#[test]
fn cloud_confidence_cap_caps_cold_code_confidence_without_changing_verdict() {
    let body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "confidence_cap": {
            "max": "medium",
            "reasons": ["deployment_younger_than_6h", "trace_count_below_minimum"]
        },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 2,
            "functions_hit": 1, "functions_unhit": 1, "functions_untracked": 0,
            "coverage_percent": 50.0
        },
        "functions": [
            {
                "file_path": "src/a.ts", "function_name": "oldFlow",
                "line_number": 10, "start_line": 10, "end_line": 20,
                "hit_count": 0, "tracking_state": "never_called",
                "never_called_source": "runtime_observed", "deployments_observed": 1
            }
        ]
    });
    let snapshot: CloudRuntimeContext = serde_json::from_value(body).expect("body parses");
    let report = report_json(&snapshot);

    assert_eq!(report["findings"][0]["verdict"], "safe_to_delete");
    assert_eq!(report["findings"][0]["confidence"], "medium");
    assert_eq!(report["findings"][0]["evidence"]["v8_tracking"], "tracked");
    assert_eq!(report["summary"]["confidence_cap"]["max"], "medium");
    assert_eq!(
        report["summary"]["confidence_cap"]["reasons"],
        json!(["deployment_younger_than_6h", "trace_count_below_minimum"])
    );
}

#[test]
fn cloud_confidence_cap_never_raises_lower_confidence_or_changes_untracked() {
    let body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "confidence_cap": {
            "max": "medium",
            "reasons": ["deployment_younger_than_6h"]
        },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 1,
            "functions_hit": 0, "functions_unhit": 1, "functions_untracked": 1,
            "coverage_percent": 0.0
        },
        "functions": [
            {
                "file_path": "src/a.ts", "function_name": "oldFlow",
                "line_number": 10, "start_line": 10, "end_line": 20,
                "hit_count": 0, "tracking_state": "never_called",
                "never_called_source": "inventory_backfill", "deployments_observed": 1
            },
            {
                "file_path": "src/api.ts", "function_name": "handler",
                "line_number": 10, "start_line": 10, "end_line": 22,
                "hit_count": null, "tracking_state": "untracked",
                "deployments_observed": 0
            }
        ]
    });
    let snapshot: CloudRuntimeContext = serde_json::from_value(body).expect("body parses");
    let report = report_json(&snapshot);

    let findings = report["findings"].as_array().expect("findings array");
    let backfill = findings
        .iter()
        .find(|finding| finding["function"] == "oldFlow")
        .expect("backfill finding");
    assert_eq!(backfill["verdict"], "review_required");
    assert_eq!(backfill["confidence"], "low");

    let untracked = findings
        .iter()
        .find(|finding| finding["function"] == "handler")
        .expect("untracked finding");
    assert_eq!(untracked["verdict"], "coverage_unavailable");
    assert_eq!(untracked["confidence"], "none");
    assert_eq!(untracked["evidence"]["v8_tracking"], "untracked");
}

#[test]
fn cloud_confidence_cap_null_absent_or_unknown_preserves_raw_context() {
    // Explicit null stays in cloud_context and omits summary.confidence_cap.
    let null_body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "confidence_cap": null,
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 1,
            "functions_hit": 0, "functions_unhit": 1, "functions_untracked": 0,
            "coverage_percent": 0.0
        },
        "functions": [{
            "file_path": "src/a.ts", "function_name": "oldFlow",
            "line_number": 10, "start_line": 10, "end_line": 20,
            "hit_count": 0, "tracking_state": "never_called",
            "never_called_source": "runtime_observed", "deployments_observed": 1
        }]
    });
    let null_snapshot: CloudRuntimeContext = serde_json::from_value(null_body).expect("parses");
    let null_report = report_json(&null_snapshot);
    assert_eq!(null_report["findings"][0]["confidence"], "high");
    assert_eq!(null_report["summary"].get("confidence_cap"), None);
    assert_eq!(
        null_report["cloud_context"].get("confidence_cap"),
        Some(&Value::Null)
    );

    // Extension keys on a recognized cap remain in cloud_context alongside summary.confidence_cap.
    let ext_body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "confidence_cap": {
            "max": "medium",
            "reasons": ["deployment_younger_than_6h"],
            "future_ext": 42
        },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 1,
            "functions_hit": 0, "functions_unhit": 1, "functions_untracked": 0,
            "coverage_percent": 0.0
        },
        "functions": [{
            "file_path": "src/a.ts", "function_name": "oldFlow",
            "line_number": 10, "start_line": 10, "end_line": 20,
            "hit_count": 0, "tracking_state": "never_called",
            "never_called_source": "runtime_observed", "deployments_observed": 1
        }]
    });
    let ext_snapshot: CloudRuntimeContext = serde_json::from_value(ext_body).expect("parses");
    let ext_report = report_json(&ext_snapshot);
    assert_eq!(ext_report["findings"][0]["confidence"], "medium");
    assert_eq!(ext_report["summary"]["confidence_cap"]["max"], "medium");
    assert_eq!(
        ext_report["cloud_context"]["confidence_cap"]["future_ext"],
        42
    );

    // An unrecognized future ceiling is omitted from summary.confidence_cap,
    // keeps the raw payload in cloud_context, and is reported as unsupported in human output.
    let future_body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "confidence_cap": { "max": "future_level", "reasons": ["new_reason"] },
        "summary": {
            "trace_count": 1000, "deployments_seen": 1, "functions_tracked": 1,
            "functions_hit": 0, "functions_unhit": 1, "functions_untracked": 0,
            "coverage_percent": 0.0
        },
        "functions": [{
            "file_path": "src/a.ts", "function_name": "oldFlow",
            "line_number": 10, "start_line": 10, "end_line": 20,
            "hit_count": 0, "tracking_state": "never_called",
            "never_called_source": "runtime_observed", "deployments_observed": 1
        }]
    });
    let future_snapshot: CloudRuntimeContext = serde_json::from_value(future_body).expect("parses");
    let merged = merge_cloud_snapshot(&future_snapshot, &index(), 100).report;
    let future_json = serde_json::to_value(&merged).expect("serializes");
    assert_eq!(future_json["findings"][0]["confidence"], "high");
    assert_eq!(future_json["summary"].get("confidence_cap"), None);
    assert_eq!(
        future_json["cloud_context"]["confidence_cap"]["max"],
        "future_level"
    );
    let line = crate::coverage::partial_capture::confidence_cap_line(&merged)
        .expect("unsupported cap line");
    assert!(
        line.contains("future_level") && line.contains("not supported"),
        "{line}"
    );
}

#[test]
fn cloud_unknown_period_tracking_state_stays_conservative_and_preserves_history() {
    let window = json!({ "observed_hours": 2.5, "deployments_in_period": 10 });
    let with_history = json!({
        "period_tracking_state": "future_period_state",
        "previous_deployment_history": { "deployments_observed": 20, "deployments_called": 3 }
    });
    let report = report_json(&snapshot(&with_history, &window));
    let finding = &report["findings"][0];
    assert_eq!(finding["verdict"], "review_required");
    assert_eq!(finding["confidence"], "low");
    assert_eq!(finding["evidence"]["observation_days"], 1);
    let action = finding["actions"][0]["description"]
        .as_str()
        .unwrap_or_default();
    assert!(action.contains("earlier deployment"), "{action}");

    let without_history = json!({ "period_tracking_state": "future_period_state" });
    let report = report_json(&snapshot(&without_history, &window));
    let finding = &report["findings"][0];
    assert_eq!(finding["verdict"], "review_required");
    assert_eq!(finding["confidence"], "low");
    assert_eq!(finding["evidence"]["observation_days"], 1);
}

#[test]
fn cloud_positive_only_capture_uses_displayed_counts_and_suppresses_lazy_parse_warning() {
    let body = json!({
        "capturePolicy": "positive_only",
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "summary": {
            "trace_count": 500, "deployments_seen": 1,
            "functions_tracked": 10, "functions_hit": 2,
            "functions_unhit": 8, "functions_untracked": 0,
            "coverage_percent": 20.0
        },
        "functions": []
    });
    let snapshot: CloudRuntimeContext = serde_json::from_value(body).expect("body parses");
    let report = report_json(&snapshot);

    assert_eq!(report["verdict"], "unknown");
    assert_eq!(report["summary"]["functions_hit"], 2);
    assert_eq!(report["summary"]["functions_untracked"], 8);
    assert_eq!(
        report["summary"]["capture_quality"]["untracked_ratio_percent"],
        80.0
    );
    assert_eq!(
        report["summary"]["capture_quality"]["lazy_parse_warning"],
        false
    );
    assert_eq!(report["provenance"]["untracked_ratio"], 0.8);
}

#[test]
fn cloud_untracked_only_findings_do_not_report_cold_code_detected() {
    let body = json!({
        "repo": "acme/web",
        "window": { "period_days": 7 },
        "summary": {
            "trace_count": 100, "deployments_seen": 1,
            "functions_tracked": 0, "functions_hit": 0,
            "functions_unhit": 0, "functions_untracked": 1,
            "coverage_percent": 0.0
        },
        "functions": [{
            "file_path": "src/a.ts", "function_name": "oldFlow",
            "line_number": 10, "start_line": 10, "end_line": 20,
            "hit_count": null, "tracking_state": "untracked",
            "deployments_observed": 0
        }]
    });
    let snapshot: CloudRuntimeContext = serde_json::from_value(body).expect("body parses");
    let report = report_json(&snapshot);

    assert_eq!(report["verdict"], "unknown");
    assert_eq!(report["findings"][0]["verdict"], "coverage_unavailable");
}

fn unresolved_warning() -> Vec<fallow_output::RuntimeCoverageMessage> {
    vec![fallow_output::RuntimeCoverageMessage {
        code: "coverage_unresolved".to_owned(),
        message: "100% of runtime functions with attempted source resolution could not be mapped to source. No source maps were uploaded for this commit.".to_owned(),
    }]
}

#[test]
fn upload_hint_absent_without_coverage_unresolved_warning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("dist")).unwrap();
    std::fs::write(dir.path().join("dist").join("app.js.map"), "{}").unwrap();
    let warnings = vec![fallow_output::RuntimeCoverageMessage {
        code: "no_runtime_data".to_owned(),
        message: "no data".to_owned(),
    }];
    assert!(crate::coverage::analyze::source_map_upload_hint(&warnings, dir.path()).is_none());
}

#[test]
fn upload_hint_names_the_build_dir_holding_maps() {
    let dir = tempfile::tempdir().unwrap();
    let chunks = dir.path().join(".next").join("static").join("chunks");
    std::fs::create_dir_all(&chunks).unwrap();
    std::fs::write(chunks.join("main.js.map"), "{}").unwrap();
    let hint = crate::coverage::analyze::source_map_upload_hint(&unresolved_warning(), dir.path())
        .expect("hint");
    assert!(
        hint.contains("fallow coverage upload-source-maps --dir .next"),
        "{hint}"
    );
}

#[test]
fn upload_hint_absent_when_unresolved_but_no_local_maps() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        crate::coverage::analyze::source_map_upload_hint(&unresolved_warning(), dir.path())
            .is_none()
    );
}

#[test]
fn source_map_scan_skips_node_modules() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("dist").join("node_modules").join("pkg");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("vendor.js.map"), "{}").unwrap();
    assert!(
        crate::coverage::analyze::source_map_upload_hint(&unresolved_warning(), dir.path())
            .is_none()
    );
}

#[test]
fn cloud_observation_days_reads_the_real_evidence_span() {
    let mut snap = snapshot(&json!({}), &Value::Null);
    snap.window.period_days = 30;
    let mut function = snap.functions[0].clone();
    function.period_tracking_state = None;
    assert_eq!(
        crate::coverage::analyze::cloud_observation_days(&snap, &function),
        30
    );

    snap.evidence_window = Some(crate::coverage::cloud_client::CloudEvidenceWindow {
        observed_hours: 2.9,
        deployments_in_period: None,
    });
    assert_eq!(
        crate::coverage::analyze::cloud_observation_days(&snap, &function),
        1
    );

    function.period_tracking_state =
        Some(crate::coverage::cloud_client::CloudTrackingState::NeverCalled);
    assert_eq!(
        crate::coverage::analyze::cloud_observation_days(&snap, &function),
        30
    );

    function.period_tracking_state =
        Some(crate::coverage::cloud_client::CloudTrackingState::Unknown);
    assert_eq!(
        crate::coverage::analyze::cloud_observation_days(&snap, &function),
        1
    );
}

#[test]
fn validate_output_format_uses_cli_flag_labels() {
    let sarif_err =
        crate::coverage::analyze::validate_output_format(fallow_config::OutputFormat::Sarif)
            .expect_err("reject sarif");
    assert!(sarif_err.contains("got sarif"), "{sarif_err}");
    assert!(!sarif_err.contains("Sarif"), "{sarif_err}");

    let cc_err =
        crate::coverage::analyze::validate_output_format(fallow_config::OutputFormat::CodeClimate)
            .expect_err("reject codeclimate");
    assert!(cc_err.contains("got codeclimate"), "{cc_err}");
    assert!(!cc_err.contains("CodeClimate"), "{cc_err}");
}

#[test]
fn validate_cloud_local_only_flags_rejects_local_detection_thresholds() {
    let mut args = crate::coverage::analyze::AnalyzeArgs::default();
    assert!(crate::coverage::analyze::validate_cloud_local_only_flags(&args).is_ok());

    args.min_observation_volume = Some(100);
    let err = crate::coverage::analyze::validate_cloud_local_only_flags(&args)
        .expect_err("reject min volume");
    assert!(err.contains("--min-observation-volume"), "{err}");

    args.low_traffic_threshold = Some(0.05);
    let err =
        crate::coverage::analyze::validate_cloud_local_only_flags(&args).expect_err("reject both");
    assert!(err.contains("--min-observation-volume"), "{err}");
    assert!(err.contains("--low-traffic-threshold"), "{err}");
}
