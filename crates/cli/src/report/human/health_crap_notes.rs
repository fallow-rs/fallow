//! Human-output notes that say where the CRAP scores of a health run come from.

use std::path::Path;

use crate::report::colorize::Colorize;

pub(super) fn crap_coverage_note(report: &fallow_output::HealthReport) -> Option<String> {
    if !report.findings.iter().any(|finding| finding.crap.is_some()) {
        return None;
    }

    let istanbul_counts = (
        report.summary.istanbul_matched,
        report.summary.istanbul_total,
    );
    let has_istanbul_counts = matches!(istanbul_counts, (Some(_), Some(total)) if total > 0);

    if matches!(
        report.summary.coverage_model,
        Some(fallow_output::CoverageModel::Istanbul)
    ) || has_istanbul_counts
    {
        let match_info = match (
            report.summary.istanbul_matched,
            report.summary.istanbul_total,
        ) {
            (Some(matched), Some(total)) if total > 0 && matched < total => {
                let rest = if measured_only(report) {
                    "the rest get no CRAP finding"
                } else {
                    "the rest fall back to the static estimate"
                };
                return Some(format!(
                    "CRAP scores use {} coverage where matched ({matched}/{total} functions); {rest}.",
                    measured_coverage_label(report)
                ));
            }
            (Some(matched), Some(total)) if total > 0 => {
                format!(" ({matched}/{total} functions matched)")
            }
            _ => String::new(),
        };
        return Some(format!(
            "CRAP scores use {} coverage data{match_info}.",
            measured_coverage_label(report)
        ));
    }

    Some(STATIC_CRAP_ESTIMATE_NOTE.to_string())
}

/// Findings note for a run that scored CRAP without a coverage file. The
/// `--explain` block keys on this text, so keep both in step.
pub(super) const STATIC_CRAP_ESTIMATE_NOTE: &str = "No coverage file found, so CRAP scores are a static estimate. Pass `--coverage <coverage-final.json>` for measured scores, or raise `health.maxCrap`.";

/// `--explain` text for [`STATIC_CRAP_ESTIMATE_NOTE`].
pub(super) const STATIC_CRAP_ESTIMATE_EXPLAIN: &str = "CRAP is cc^2 * (1 - coverage)^3 + cc. Without coverage, fallow estimates the coverage from the module graph: 85% for an export that a test imports, 40% for other code in a file that tests reach, and 0% for the rest. So an untested function scores cc^2 + cc, and a function with cyclomatic complexity 5 already scores 30. Measured coverage usually lowers the score. If the estimate is too strict for code without tests, raise `health.maxCrap` or set it to 0 to turn the CRAP check off.";

/// Name of the coverage input behind measured CRAP scores.
fn measured_coverage_label(report: &fallow_output::HealthReport) -> &'static str {
    match report.summary.coverage_input_format {
        Some(fallow_output::CoverageInputFormat::V8) => "V8",
        _ => "Istanbul",
    }
}

pub(super) fn file_scores_crap_note(report: &fallow_output::HealthReport) -> String {
    if matches!(
        report.summary.coverage_model,
        Some(fallow_output::CoverageModel::Istanbul)
    ) {
        let match_info = match (
            report.summary.istanbul_matched,
            report.summary.istanbul_total,
        ) {
            (Some(m), Some(t)) if t > 0 => format!(" ({m}/{t} functions matched)"),
            _ => String::new(),
        };
        format!(
            "CRAP from {} coverage data{match_info}.",
            measured_coverage_label(report)
        )
    } else {
        "CRAP scores are a static estimate from export references (85% direct, 40% indirect, 0% untested). Pass `--coverage <coverage-final.json>` for measured scores.".to_string()
    }
}

/// Render the CRAP row.
///
/// The CRAP value is highlighted only when CRAP is one of the dimensions that
/// produced the finding. A value that is always red makes a benign CRAP look
/// identical to a breaching one and leaves the colour channel carrying no
/// information (issue #2163).
pub(super) fn finding_crap_line(
    finding: &fallow_output::ComplexityViolation,
    root: &Path,
) -> Option<String> {
    let crap = finding.crap?;
    let breached = finding.exceeded.includes_crap();
    let formatted = format!("{crap:>5.1}");
    let crap_colored = if breached {
        formatted.red().bold().to_string()
    } else {
        formatted.dimmed().to_string()
    };
    let coverage_suffix = if let Some(pct) = finding.coverage_pct {
        format!("  ({pct:.0}% tested)")
    } else if matches!(
        finding.coverage_source,
        Some(fallow_output::CoverageSource::EstimatedComponentInherited)
    ) && let Some(ref owner) = finding.inherited_from
    {
        let owner_display = crate::report::format_display_path(owner, root);
        format!("  (estimated coverage, inherited from {owner_display})")
    } else if finding.crap_is_estimated() {
        "  (estimated coverage)".to_string()
    } else {
        String::new()
    };
    Some(format!(
        "         {crap_colored}{} CRAP{}",
        breach_marker(breached),
        coverage_suffix.dimmed(),
    ))
}

/// Whether only a function that the coverage map matches can raise a CRAP
/// finding in this run.
fn measured_only(report: &fallow_output::HealthReport) -> bool {
    report.summary.crap_coverage == Some(fallow_config::CrapCoverage::Measured)
}

/// The most unmatched functions that the human section lists.
const CRAP_UNMATCHED_SHOWN: usize = 10;

/// List the functions at or above the CRAP threshold that the coverage map
/// does not match. The JSON report holds the full list in `crap_unmatched`.
pub(super) fn render_crap_unmatched(
    lines: &mut Vec<String>,
    report: &fallow_output::HealthReport,
    root: &Path,
) {
    let Some(unmatched) = report.crap_unmatched.as_deref() else {
        return;
    };
    if unmatched.is_empty() {
        return;
    }
    let title = format!(
        "Functions at the CRAP threshold without measured coverage ({})",
        unmatched.len()
    );
    lines.push(format!("{} {}", "\u{25cf}".yellow(), title.yellow().bold()));
    let effect = if measured_only(report) {
        "These functions get no CRAP finding, because `crapCoverage` is `measured`."
    } else {
        "These functions keep their CRAP finding from the static estimate."
    };
    lines.push(format!("  {}", effect.dimmed()));
    for function in unmatched.iter().take(CRAP_UNMATCHED_SHOWN) {
        let path = crate::report::format_display_path(&function.path, root);
        lines.push(format!(
            "  {path}:{} {}  {}",
            function.line,
            function.name.bold(),
            format!(
                "{:.1} estimated CRAP, {}",
                function.estimated_crap,
                unmatched_reason_text(function.reason)
            )
            .dimmed(),
        ));
    }
    if unmatched.len() > CRAP_UNMATCHED_SHOWN {
        lines.push(format!(
            "  {}",
            format!(
                "{} more in `crap_unmatched` (--format json)",
                unmatched.len() - CRAP_UNMATCHED_SHOWN
            )
            .dimmed()
        ));
    }
    lines.push(String::new());
}

const fn unmatched_reason_text(reason: fallow_output::CrapUnmatchedReason) -> &'static str {
    match reason {
        fallow_output::CrapUnmatchedReason::FileNotInMap => "file not in the coverage map",
        fallow_output::CrapUnmatchedReason::FunctionNotInMap => "function not in the coverage map",
        fallow_output::CrapUnmatchedReason::TemplateInherited => {
            "template estimate from its component"
        }
    }
}

/// Colour-independent marker for the dimension that actually breached.
///
/// Driven off `exceeded`, never a re-comparison, so human output can never
/// disagree with the JSON discriminant. Fixed width so the metric columns stay
/// aligned, and plain ASCII so the signal survives `NO_COLOR`, pipes, and
/// pasted terminal logs (issue #2163).
pub(super) fn breach_marker(breached: bool) -> &'static str {
    if breached { " !" } else { "  " }
}
