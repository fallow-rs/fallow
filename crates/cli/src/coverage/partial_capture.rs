//! Limit managed partial captures to positive execution evidence.

use crate::report::sink::outln;
use fallow_output::{
    RuntimeCoverageCapturePolicy, RuntimeCoverageCaptureQuality, RuntimeCoverageDataSource,
    RuntimeCoverageReport, RuntimeCoverageSummary,
};

use super::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeContext, CloudRuntimeWarning, CloudTrackingState,
};

const POSITIVE_ONLY_MESSAGE: &str = "Partial capture provides positive execution evidence only. Application coverage percentages and cold or deletion verdicts are unavailable.";

pub(super) fn apply_capture_policy(context: &mut CloudRuntimeContext) {
    if context.capture_policy.is_none() {
        return;
    }
    context.actionable = Some(false);
    context.actionability_reason = Some(POSITIVE_ONLY_MESSAGE.to_owned());
    context.verdict = Some("insufficient_evidence".to_owned());
    for function in &mut context.functions {
        if function.tracking_state == CloudTrackingState::Called
            && function.hit_count.unwrap_or(0) > 0
        {
            continue;
        }
        function.tracking_state = CloudTrackingState::Untracked;
        function.period_tracking_state = Some(CloudTrackingState::Untracked);
        function.hit_count = None;
        function.never_called_source = CloudNeverCalledSource::Unknown;
    }
    context.warnings.push(CloudRuntimeWarning::Object {
        code: Some("positive_only_capture".to_owned()),
        message: Some(POSITIVE_ONLY_MESSAGE.to_owned()),
    });
}

pub(super) fn print_runtime_summary(report: &RuntimeCoverageReport) {
    if report.has_positive_only_capture() {
        outln!("Runtime coverage: partial capture");
        outln!(
            "  {} functions with positive execution evidence, {} untracked",
            report.summary.functions_hit,
            report.summary.functions_untracked
        );
        return;
    }
    outln!("Runtime coverage: {}", report.verdict);
    let total = report.summary.total_functions().unwrap_or_default();
    outln!(
        "  {} tracked, {} hit, {} unhit, {} untracked ({})",
        report.summary.functions_tracked.unwrap_or_default(),
        report.summary.functions_hit,
        report.summary.functions_unhit.unwrap_or_default(),
        report.summary.functions_untracked,
        report.summary.coverage_qualifier(&total.to_string()),
    );
}

pub(super) fn report_verdict(
    context: &CloudRuntimeContext,
    findings: &[fallow_output::RuntimeCoverageFinding],
) -> fallow_output::RuntimeCoverageReportVerdict {
    if context.capture_policy.is_some() {
        return fallow_output::RuntimeCoverageReportVerdict::Unknown;
    }
    if findings.is_empty() {
        fallow_output::RuntimeCoverageReportVerdict::Clean
    } else {
        fallow_output::RuntimeCoverageReportVerdict::ColdCodeDetected
    }
}

/// The report summary of a cloud runtime context. A positive-only capture
/// cannot see a function that did not run, so its tracked and unhit totals
/// and its coverage percent are null.
pub(super) fn cloud_report_summary(
    snapshot: &CloudRuntimeContext,
    capture_quality: Option<RuntimeCoverageCaptureQuality>,
) -> RuntimeCoverageSummary {
    let summary = &snapshot.summary;
    // The cloud counts unhit functions, which are unknown here, like the
    // function rows that `apply_capture_policy` rewrote to untracked.
    let positive_only = snapshot.capture_policy.is_some();
    let full_capture = |value| (!positive_only).then_some(value);
    let functions_untracked = if positive_only {
        summary.functions_untracked + summary.functions_unhit
    } else {
        summary.functions_untracked
    };
    RuntimeCoverageSummary {
        data_source: RuntimeCoverageDataSource::Cloud,
        last_received_at: summary.last_received_at.clone(),
        functions_tracked: full_capture(summary.functions_tracked),
        functions_hit: summary.functions_hit,
        functions_unhit: full_capture(summary.functions_unhit),
        functions_untracked,
        coverage_percent: (!positive_only).then_some(summary.coverage_percent),
        trace_count: snapshot.summary.trace_count,
        period_days: snapshot.window.period_days,
        deployments_seen: snapshot.summary.deployments_seen,
        deployments_in_period: snapshot
            .evidence_window
            .as_ref()
            .and_then(|window| window.deployments_in_period),
        capture_quality,
        capture_policy: positive_only.then_some(RuntimeCoverageCapturePolicy::PositiveOnly),
    }
}

/// The human line that names the evidence behind the report. The coverage
/// window of a cloud report is one deployment, so the line names it as such
/// and adds the deployments of the whole period when the cloud sends them.
pub(super) fn evidence_basis_line(summary: &fallow_output::RuntimeCoverageSummary) -> String {
    let window = plural(summary.deployments_seen, "deployment", "deployments");
    let deployments = summary.deployments_in_period.map_or_else(
        || format!("{window} in the coverage window"),
        |period| {
            let period = plural(period, "deployment", "deployments");
            format!("{window} in the coverage window, {period} in the period")
        },
    );
    format!(
        "based on {} traces over {} days ({deployments})",
        summary.trace_count, summary.period_days
    )
}

fn plural(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}
