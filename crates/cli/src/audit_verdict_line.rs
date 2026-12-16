//! The final status line of an audit whose exit follows its verdict alone.

use crate::report::colorize::Colorize;

use super::{AuditResult, AuditVerdict, build_status_parts, pass_finding_noun};

/// The note that `--fail-on-findings` failed the verdict on `warn` findings,
/// or an empty string.
pub(super) fn fail_on_findings_reason(result: &AuditResult) -> String {
    result
        .failed_on_warnings
        .map(|switch| format!(" (warn, fails under {switch})"))
        .unwrap_or_default()
}

pub(super) fn status_summary(result: &AuditResult) -> String {
    let mut parts = build_status_parts(&result.summary, &result.diff_risk);
    let markers = result
        .duplication
        .as_ref()
        .map_or(0, |d| d.report.range_marker_problems.len());
    let thresholds = result
        .health
        .as_ref()
        .map_or(0, |h| h.report.threshold_findings.len());
    if markers > 0 {
        parts.push(format!("invalid suppression markers: {markers}"));
    }
    if thresholds > 0 {
        parts.push(format!("invalid threshold overrides: {thresholds}"));
    }
    parts.join(" \u{00b7} ")
}

/// The status line of an audit whose exit follows its verdict alone.
pub(super) fn print_audit_verdict_line(result: &AuditResult, files_str: &str, elapsed_str: &str) {
    match result.verdict {
        AuditVerdict::Pass => {
            eprintln!(
                "{}",
                format!(
                    "\u{2713} No {} in {files_str} ({elapsed_str})",
                    pass_finding_noun(result)
                )
                .green()
                .bold()
            );
        }
        AuditVerdict::Warn => {
            let summary = status_summary(result);
            eprintln!(
                "{}",
                format!("\u{26a0} {summary} (warn) \u{00b7} {files_str} ({elapsed_str})")
                    .yellow()
                    .bold()
            );
        }
        AuditVerdict::Fail => {
            let summary = status_summary(result);
            let reason = fail_on_findings_reason(result);
            eprintln!(
                "{}",
                format!("\u{2717} {summary}{reason} \u{00b7} {files_str} ({elapsed_str})")
                    .red()
                    .bold()
            );
        }
    }
}
