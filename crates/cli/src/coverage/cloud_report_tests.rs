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
            reason.contains("earlier deployments"),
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
