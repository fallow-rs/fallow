//! Limit managed partial captures to positive execution evidence.

use fallow_output::host::sink::outln;
use fallow_output::{
    RuntimeCoverageCapturePolicy, RuntimeCoverageCaptureQuality, RuntimeCoverageDataSource,
    RuntimeCoverageFinding, RuntimeCoverageReport, RuntimeCoverageSummary, RuntimeCoverageVerdict,
};

use super::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeContext, CloudRuntimeWarning, CloudTrackingState,
};

const POSITIVE_ONLY_MESSAGE: &str = "Partial capture provides positive execution evidence only. Application coverage percentages and cold or deletion verdicts are unavailable.";

pub(crate) fn apply_capture_policy(context: &mut CloudRuntimeContext) {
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

pub fn print_runtime_summary(report: &RuntimeCoverageReport) {
    if report.has_positive_only_capture() {
        outln!("Runtime coverage: partial capture");
        outln!(
            "  {} functions with positive execution evidence, {} untracked",
            report.summary.functions_hit,
            report.summary.functions_untracked
        );
    } else {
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
    outln!("  {}", evidence_basis_line(&report.summary));
    if let Some(cap_line) = confidence_cap_line(report) {
        outln!("  {cap_line}");
    }
}

/// Cap each cold-code finding's confidence at the cloud `confidence_cap.max`
/// without raising lower confidence levels or changing tracking state or verdict.
pub fn apply_confidence_cap(
    findings: &mut [RuntimeCoverageFinding],
    snapshot: &CloudRuntimeContext,
) {
    let Some(cap) = snapshot
        .confidence_cap()
        .and_then(|cap| cap.to_applied_output())
    else {
        return;
    };
    for finding in findings {
        if matches!(
            finding.verdict,
            RuntimeCoverageVerdict::SafeToDelete | RuntimeCoverageVerdict::ReviewRequired
        ) {
            finding.confidence = finding.confidence.cap_at(cap.max);
        }
    }
}

pub fn report_verdict(
    context: &CloudRuntimeContext,
    findings: &[fallow_output::RuntimeCoverageFinding],
) -> fallow_output::RuntimeCoverageReportVerdict {
    if context.capture_policy.is_some() {
        return fallow_output::RuntimeCoverageReportVerdict::Unknown;
    }
    if findings.is_empty() {
        return fallow_output::RuntimeCoverageReportVerdict::Clean;
    }
    let has_cold_code = findings.iter().any(|finding| {
        matches!(
            finding.verdict,
            RuntimeCoverageVerdict::SafeToDelete | RuntimeCoverageVerdict::ReviewRequired
        )
    });
    if has_cold_code {
        fallow_output::RuntimeCoverageReportVerdict::ColdCodeDetected
    } else {
        fallow_output::RuntimeCoverageReportVerdict::Unknown
    }
}

/// Displayed `(observed, untracked)` function counts after applying any
/// capture policy. Full captures count `(functions_tracked, functions_untracked)`;
/// positive-only captures count `(functions_hit, functions_untracked + functions_unhit)`.
pub fn displayed_capture_counts(snapshot: &CloudRuntimeContext) -> (usize, usize) {
    let summary = &snapshot.summary;
    if snapshot.capture_policy.is_some() {
        (
            summary.functions_hit,
            summary
                .functions_untracked
                .saturating_add(summary.functions_unhit),
        )
    } else {
        (summary.functions_tracked, summary.functions_untracked)
    }
}

/// The report summary of a cloud runtime context. A positive-only capture
/// cannot see a function that did not run, so its tracked and unhit totals
/// and its coverage percent are null.
pub fn cloud_report_summary(
    snapshot: &CloudRuntimeContext,
    capture_quality: Option<RuntimeCoverageCaptureQuality>,
) -> RuntimeCoverageSummary {
    let summary = &snapshot.summary;
    // The cloud counts unhit functions, which are unknown here, like the
    // function rows that `apply_capture_policy` rewrote to untracked.
    let positive_only = snapshot.capture_policy.is_some();
    let full_capture = |value| (!positive_only).then_some(value);
    let (_, functions_untracked) = displayed_capture_counts(snapshot);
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
        confidence_cap: snapshot
            .confidence_cap()
            .and_then(|cap| cap.to_applied_output()),
    }
}

/// Human-readable explanation line for a cloud confidence cap, or `None` when
/// no cap was sent. An unrecognized future ceiling is reported explicitly as
/// unsupported instead of claiming a cap was applied.
pub fn confidence_cap_line(report: &RuntimeCoverageReport) -> Option<String> {
    if let Some(cap) = report.summary.confidence_cap.as_ref() {
        let max_label = cap.max.as_str().replace('_', " ");
        let reasons: Vec<&str> = cap
            .reasons
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(confidence_cap_reason_label)
            .collect();
        return if reasons.is_empty() {
            Some(format!("confidence capped at {max_label}"))
        } else {
            Some(format!(
                "confidence capped at {max_label} ({})",
                reasons.join(", ")
            ))
        };
    }
    let raw_max = report
        .cloud_context
        .as_ref()
        .and_then(|ctx| ctx.get("confidence_cap"))
        .and_then(|cap| cap.get("max"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some(format!(
        "confidence cap \"{raw_max}\" is not supported by this fallow version (no cap applied)"
    ))
}

fn confidence_cap_reason_label(reason: &str) -> &str {
    match reason {
        "deployment_younger_than_6h" => "deployment observed for less than 6h",
        "trace_count_below_minimum" => "fewer than 10,000 production observations",
        other => other,
    }
}

/// The human line that names the evidence behind the report. The coverage
/// window of a cloud report is one deployment, so the line names it as such
/// and adds the deployments of the whole period when the cloud sends them.
fn evidence_basis_line(summary: &fallow_output::RuntimeCoverageSummary) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::cloud_client::{CloudRuntimeSummary, CloudRuntimeWindow};
    use fallow_output::{
        RuntimeCoverageConfidence, RuntimeCoverageEvidence, RuntimeCoverageReportVerdict,
    };
    use std::path::PathBuf;

    fn context(functions_tracked: usize, functions_untracked: usize) -> CloudRuntimeContext {
        CloudRuntimeContext {
            capture_policy: None,
            repo: "acme/web".to_owned(),
            actionable: None,
            actionability_reason: None,
            verdict: None,
            provenance: None,
            window: CloudRuntimeWindow { period_days: 7 },
            evidence_window: None,
            summary: CloudRuntimeSummary {
                trace_count: 10,
                deployments_seen: 1,
                functions_tracked,
                functions_hit: functions_tracked,
                functions_unhit: 0,
                functions_untracked,
                coverage_percent: if functions_tracked > 0 { 100.0 } else { 0.0 },
                last_received_at: None,
            },
            functions: Vec::new(),
            blast_radius: Vec::new(),
            importance: Vec::new(),
            warnings: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }

    fn finding(verdict: RuntimeCoverageVerdict) -> RuntimeCoverageFinding {
        RuntimeCoverageFinding {
            id: "fallow:finding:1".to_owned(),
            stable_id: None,
            source_hash: None,
            path: PathBuf::from("src/a.ts"),
            function: "a".to_owned(),
            line: 1,
            verdict,
            invocations: None,
            confidence: RuntimeCoverageConfidence::None,
            evidence: RuntimeCoverageEvidence {
                static_status: "used".to_owned(),
                test_coverage: "unknown".to_owned(),
                test_only_reference: None,
                v8_tracking: "untracked".to_owned(),
                untracked_reason: None,
                observation_days: 7,
                deployments_observed: 0,
            },
            actions: Vec::new(),
            discriminators: None,
            cloud_context: None,
        }
    }

    #[test]
    fn report_verdict_returns_unknown_for_unavailable_only_findings() {
        let ctx = context(0, 2);
        let findings = vec![finding(RuntimeCoverageVerdict::CoverageUnavailable)];
        assert_eq!(
            report_verdict(&ctx, &findings),
            RuntimeCoverageReportVerdict::Unknown
        );
    }

    #[test]
    fn report_verdict_returns_clean_for_empty_findings_even_with_zero_traces() {
        let mut ctx = context(0, 0);
        ctx.summary.trace_count = 0;
        assert_eq!(
            report_verdict(&ctx, &[]),
            RuntimeCoverageReportVerdict::Clean
        );
    }

    #[test]
    fn report_verdict_returns_clean_for_fully_observed_hits() {
        let ctx = context(2, 0);
        assert_eq!(
            report_verdict(&ctx, &[]),
            RuntimeCoverageReportVerdict::Clean
        );
    }

    #[test]
    fn report_verdict_returns_cold_code_detected_for_cold_findings() {
        let ctx = context(2, 0);
        let findings = vec![finding(RuntimeCoverageVerdict::ReviewRequired)];
        assert_eq!(
            report_verdict(&ctx, &findings),
            RuntimeCoverageReportVerdict::ColdCodeDetected
        );
    }
}
