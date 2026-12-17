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
            let summary = build_status_parts(&result.summary, &result.diff_risk).join(" \u{00b7} ");
            eprintln!(
                "{}",
                format!("\u{26a0} {summary} (warn) \u{00b7} {files_str} ({elapsed_str})")
                    .yellow()
                    .bold()
            );
        }
        AuditVerdict::Fail => {
            let summary = build_status_parts(&result.summary, &result.diff_risk).join(" \u{00b7} ");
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

/// Show the verdict even when the caller suppresses progress messages.
pub fn print_audit_summary(result: &AuditResult) {
    let verdict = match result.verdict {
        AuditVerdict::Pass => "pass",
        AuditVerdict::Warn => "warn",
        AuditVerdict::Fail => "fail",
    };
    let mut counts = super::build_vital_sign_parts(&result.summary);
    if !result.diff_risk.is_empty() {
        counts.push(format!("diff risk {}", result.diff_risk.findings.len()));
    }
    if result.base_snapshot_skipped {
        counts.push("base comparison skipped".to_owned());
    } else if let Some(comparison) = &result.comparison {
        let attribution = &result.attribution;
        let introduced = attribution.dead_code_introduced
            + attribution.complexity_introduced
            + attribution.duplication_introduced
            + attribution.invalid_suppression_marker_introduced
            + attribution.invalid_threshold_override_introduced
            + comparison.styling.introduced().filter(|new| *new).count()
            + result.diff_risk.findings.len();
        counts.push(format!("{introduced} introduced"));
    }
    crate::report::sink::outln!("Audit {verdict}: {}", counts.join(", "));
}
