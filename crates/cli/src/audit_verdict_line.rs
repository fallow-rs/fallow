//! The final status line of an audit whose exit follows its verdict alone.

use crate::report::colorize::Colorize;

use super::{AuditResult, AuditVerdict, build_status_parts, pass_finding_noun};

/// The note that `--fail-on-warnings` failed the verdict on `warn` findings,
/// or an empty string.
pub(super) fn fail_on_warnings_reason(result: &AuditResult) -> String {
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
            let reason = fail_on_warnings_reason(result);
            eprintln!(
                "{}",
                format!("\u{2717} {summary}{reason} \u{00b7} {files_str} ({elapsed_str})")
                    .red()
                    .bold()
            );
        }
    }
}
