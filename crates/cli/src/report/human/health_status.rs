//! The final status line of a human health run.

use std::time::Duration;

use crate::report::colorize::Colorize;

pub(super) fn has_findings(report: &fallow_output::HealthReport) -> bool {
    !report.findings.is_empty()
        || !report.threshold_findings.is_empty()
        || !report.styling_findings.is_empty()
        || report.coverage_gaps.as_ref().is_some_and(|gaps| {
            gaps.summary.untested_files > 0
                || gaps.summary.untested_exports > 0
                || !gaps.mocked_seams.is_empty()
        })
        || report
            .runtime_coverage
            .as_ref()
            .is_some_and(|coverage| !coverage.findings.is_empty())
}

/// The final status line of a health run. A run with no finding and no
/// failing gate shows the success mark. Otherwise the mark follows the gate
/// result, see [`super::findings_status_line`].
pub(super) fn print_health_final_status(
    report: &fallow_output::HealthReport,
    elapsed: Duration,
    has_findings: bool,
    run_fails: bool,
) {
    let s = &report.summary;
    let mut parts = vec![above_threshold_part(s)];
    parts.push(format!("{} analyzed", s.functions_analyzed));
    let invalid = report.threshold_findings.len();
    if invalid > 0 {
        parts.push(format!(
            "{invalid} invalid threshold override{}",
            if invalid == 1 { "" } else { "s" }
        ));
    }
    let styling = report.styling_findings.len();
    if styling > 0 {
        parts.push(format!(
            "{styling} styling finding{}",
            if styling == 1 { "" } else { "s" }
        ));
    }
    if let Some(avg) = s.average_maintainability {
        let label = if avg >= 85.0 {
            "good"
        } else if avg >= 65.0 {
            "moderate"
        } else {
            "low"
        };
        parts.push(format!("maintainability {avg:.1} ({label})"));
    }
    if let Some(unhit) = report
        .runtime_coverage
        .as_ref()
        .and_then(|production| production.summary.functions_unhit)
    {
        parts.push(format!("{unhit} unhit in production"));
    }
    let text = format!(
        "{} ({:.2}s)",
        parts.join(" \u{00b7} "),
        elapsed.as_secs_f64()
    );
    if has_findings || run_fails {
        eprintln!("{}", super::findings_status_line(&text, run_fails));
    } else {
        eprintln!("{}", format!("\u{2713} {text}").green().bold());
    }
    if s.average_maintainability.is_some_and(|mi| mi < 85.0) {
        eprintln!(
            "{}",
            "  Maintainability scale: good \u{2265}85, moderate \u{2265}65, low <65 (0\u{2013}100)"
                .dimmed()
        );
    }
}

/// `<n> above threshold` for the final status line. With a loaded health
/// baseline, `n` counts only the functions that the baseline does not accept,
/// and the part names the accepted functions: `0 above threshold (3 in the
/// baseline)`.
fn above_threshold_part(summary: &fallow_output::HealthSummary) -> String {
    let (remaining, accepted) = functions_above_after_baseline(summary);
    if accepted == 0 {
        format!("{remaining} above threshold")
    } else {
        format!("{remaining} above threshold ({accepted} in the baseline)")
    }
}

/// The functions above a threshold that a loaded baseline does not accept,
/// and the functions that it accepts. Without a baseline, every function is
/// in the first count.
pub(super) fn functions_above_after_baseline(
    summary: &fallow_output::HealthSummary,
) -> (usize, usize) {
    let total = summary.functions_above_threshold;
    summary
        .baseline_staleness
        .as_ref()
        .and_then(|staleness| staleness.remaining_findings)
        .map_or((total, 0), |remaining| {
            (remaining, total.saturating_sub(remaining))
        })
}

/// Whether a `--type-coupling` run has no failing gate or other section and
/// can print the short green type-coupling status line.
pub(super) const fn is_clean_type_coupling_only(
    report: &fallow_output::HealthReport,
    has_type_coupling: bool,
    has_findings: bool,
    run_fails: bool,
) -> bool {
    has_type_coupling
        && !has_findings
        && !run_fails
        && report.coverage_gaps.is_none()
        && report.runtime_coverage.is_none()
}

/// Whether the report has no section to render, so the human output prints
/// the empty state.
///
/// A run that lists no section can still count functions above a threshold,
/// for example `--hotspots` outside a Git repository. The empty state would
/// call that run clean, so it gets the final status line with the count.
pub(super) fn has_nothing_to_render(report: &fallow_output::HealthReport) -> bool {
    functions_above_after_baseline(&report.summary).0 == 0
        && report.findings.is_empty()
        && report.file_scores.is_empty()
        && report.coverage_gaps.is_none()
        && report.hotspots.is_empty()
        && report.targets.is_empty()
        && report.runtime_coverage.is_none()
        && report.coverage_intelligence.is_none()
        && report.threshold_overrides.is_empty()
        && report.inline_threshold_overrides.is_empty()
        && report.threshold_findings.is_empty()
        && report.css_analytics.is_none()
        && report.shallow_directories.is_none()
        && report.crap_unmatched.as_ref().is_none_or(Vec::is_empty)
}
