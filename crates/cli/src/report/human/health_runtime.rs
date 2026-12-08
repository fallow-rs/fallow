use std::path::Path;

use crate::report::colorize::Colorize;

use super::{MAX_FLAT_ITEMS, format_path, thousands};
use crate::health::optimization_target::MIN_COGNITIVE_COST;
use crate::report::format_display_path;

pub(super) fn render_runtime_coverage(
    lines: &mut Vec<String>,
    report: &fallow_output::HealthReport,
    root: &Path,
) {
    let Some(ref production) = report.runtime_coverage else {
        return;
    };

    render_runtime_summary(lines, production);
    render_capture_quality_warning(lines, production);
    render_runtime_findings(lines, production, root);
    render_runtime_hot_paths(lines, production, root);
    render_runtime_warnings(lines, production);
    render_upgrade_prompt(lines, production);
    lines.push(String::new());
}

fn render_runtime_summary(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
) {
    if production.has_positive_only_capture() {
        lines.push("Runtime coverage: partial capture".to_owned());
        lines.push(format!(
            "  {} functions with positive execution evidence, {} untracked",
            thousands(production.summary.functions_hit),
            thousands(production.summary.functions_untracked)
        ));
        return;
    }
    let verdict = match production.verdict {
        fallow_output::RuntimeCoverageReportVerdict::Clean => "clean",
        fallow_output::RuntimeCoverageReportVerdict::HotPathTouched => "hot path touched",
        fallow_output::RuntimeCoverageReportVerdict::ColdCodeDetected => "cold code detected",
        fallow_output::RuntimeCoverageReportVerdict::LicenseExpiredGrace => "license expired grace",
        fallow_output::RuntimeCoverageReportVerdict::Unknown => "unknown",
    };
    lines.push(format!(
        "{} {} {}",
        "\u{25cf}".cyan(),
        "Runtime coverage:".cyan().bold(),
        verdict
    ));
    let total = thousands(production.summary.total_functions().unwrap_or_default());
    lines.push(format!(
        "  {} tracked, {} hit, {} unhit, {} untracked ({})",
        thousands(production.summary.functions_tracked.unwrap_or_default()),
        thousands(production.summary.functions_hit),
        thousands(production.summary.functions_unhit.unwrap_or_default()),
        thousands(production.summary.functions_untracked),
        production.summary.coverage_qualifier(&total),
    ));
    if production.summary.trace_count > 0 || production.summary.period_days > 0 {
        lines.push(format!(
            "  based on {} traces over {} day{} ({} deployment{})",
            thousands(production.summary.trace_count as usize),
            production.summary.period_days,
            if production.summary.period_days == 1 {
                ""
            } else {
                "s"
            },
            production.summary.deployments_seen,
            if production.summary.deployments_seen == 1 {
                ""
            } else {
                "s"
            },
        ));
    }
    if matches!(
        production.watermark,
        Some(fallow_output::RuntimeCoverageWatermark::LicenseExpiredGrace)
    ) {
        lines.push(
            "  license expired grace active; refresh with `fallow license refresh`".to_owned(),
        );
    }
}

fn render_runtime_findings(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
    root: &Path,
) {
    let shown_findings = production.findings.len().min(MAX_FLAT_ITEMS);
    for finding in &production.findings[..shown_findings] {
        let relative = format_path(&format_display_path(&finding.path, root));
        lines.push(format!(
            "  {relative}:{} {} [{}, {}]",
            finding.line,
            finding.function,
            invocations_label(finding.invocations),
            finding.verdict.human_label(),
        ));
    }
    if production.findings.len() > MAX_FLAT_ITEMS {
        lines.push(format!(
            "  ... and {} more production findings (--format json for full list)",
            production.findings.len() - MAX_FLAT_ITEMS
        ));
    }
}

fn invocations_label(invocations: Option<u64>) -> String {
    match invocations {
        None => "untracked".to_owned(),
        Some(1) => "1 invocation".to_owned(),
        Some(hits) => format!("{hits} invocations"),
    }
}

fn render_runtime_hot_paths(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
    root: &Path,
) {
    if !production.hot_paths.is_empty() {
        lines.push("  hot paths:".to_owned());
        for entry in production.hot_paths.iter().take(5) {
            let relative = format_path(&format_display_path(&entry.path, root));
            lines.push(format!(
                "    {relative}:{} {} ({} invocations, p{}{})",
                entry.line,
                entry.function,
                thousands(entry.invocations as usize),
                entry.percentile,
                optimization_cost_suffix(entry.optimization_target.as_ref()),
            ));
        }
    }
}

fn optimization_cost_suffix(
    target: Option<&fallow_output::RuntimeCoverageOptimizationTarget>,
) -> String {
    let Some(target) = target else {
        return String::new();
    };
    let score = thousands(usize::try_from(target.cost_score).unwrap_or(usize::MAX));
    match target.inner_iterations_per_call {
        Some(ratio) => format!(", cost {score} at {ratio:.2} iterations/call"),
        None if target.cognitive < MIN_COGNITIVE_COST => format!(
            ", cost {score} at cognitive {} (counted as {MIN_COGNITIVE_COST})",
            target.cognitive
        ),
        None => format!(", cost {score} at cognitive {}", target.cognitive),
    }
}

fn render_runtime_warnings(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
) {
    for warning in &production.warnings {
        lines.push(format!("  warning [{}]: {}", warning.code, warning.message));
    }
}

fn render_capture_quality_warning(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
) {
    let Some(ref quality) = production.summary.capture_quality else {
        return;
    };
    if !quality.lazy_parse_warning {
        return;
    }
    let source = capture_source(quality);
    lines.push(format!(
        "  {}",
        format!(
            "note: short capture ({source}); {:.1}% of functions untracked, lazy-parsed scripts may not appear.",
            quality.untracked_ratio_percent,
        )
        .yellow()
    ));
    lines.push(
        "  extend the capture or switch to continuous monitoring for a trustworthy reading."
            .to_owned(),
    );
}

fn render_upgrade_prompt(
    lines: &mut Vec<String>,
    production: &fallow_output::RuntimeCoverageReport,
) {
    let Some(ref quality) = production.summary.capture_quality else {
        return;
    };
    if !quality.lazy_parse_warning {
        return;
    }
    lines.push(format!("  captured {}.", capture_source(quality)));
    lines.push(
        "  continuous monitoring over 30 days evaluates more paths and surfaces additional candidates the local capture missed."
            .to_owned(),
    );
    lines.push(
        "  start a trial: `fallow license activate --trial --email you@company.com`".to_owned(),
    );
}

/// The capture window and, when the source counts them, the instances:
/// `6 h from 2 instances`, or `6 h` without an instance count.
fn capture_source(quality: &fallow_output::RuntimeCoverageCaptureQuality) -> String {
    let window = format_window(quality.window_seconds);
    match quality.instances_observed {
        Some(1) => format!("{window} from 1 instance"),
        Some(instances) => format!("{window} from {instances} instances"),
        None => window,
    }
}

/// Format `seconds` as a human-readable window label like "12 min" or "6 h".
///
/// Used by both the terminal and markdown renderers so a multi-day window
/// consistently reads as "N d" in both surfaces instead of diverging to
/// "N h" in one of them.
fn format_window(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds} s");
    }
    let minutes = seconds / 60;
    if minutes < 120 {
        return format!("{minutes} min");
    }
    let hours = minutes / 60;
    if hours < 48 {
        format!("{hours} h")
    } else {
        format!("{} d", hours / 24)
    }
}

#[cfg(test)]
mod tests {
    use fallow_output::{RuntimeCoverageCostBasis, RuntimeCoverageOptimizationTarget};

    use super::{format_window, invocations_label, optimization_cost_suffix};

    fn target(
        cost_score: u64,
        cost_basis: RuntimeCoverageCostBasis,
        inner_iterations_per_call: Option<f64>,
    ) -> RuntimeCoverageOptimizationTarget {
        RuntimeCoverageOptimizationTarget {
            cost_score,
            cost_basis,
            cognitive: 7,
            cyclomatic: 5,
            line_count: 15,
            inner_iterations_per_call,
        }
    }

    #[test]
    fn hot_path_line_shows_measured_cost() {
        let target = target(3_600, RuntimeCoverageCostBasis::InnerIterations, Some(3.0));
        assert_eq!(
            optimization_cost_suffix(Some(&target)),
            ", cost 3,600 at 3.00 iterations/call"
        );
    }

    #[test]
    fn hot_path_line_shows_static_cost_without_block_counts() {
        let target = target(1_050, RuntimeCoverageCostBasis::Cognitive, None);
        assert_eq!(
            optimization_cost_suffix(Some(&target)),
            ", cost 1,050 at cognitive 7"
        );
    }

    #[test]
    fn hot_path_line_names_the_minimum_cognitive_cost() {
        let mut target = target(600, RuntimeCoverageCostBasis::Cognitive, None);
        target.cognitive = 0;
        assert_eq!(
            optimization_cost_suffix(Some(&target)),
            ", cost 600 at cognitive 0 (counted as 1)"
        );
    }

    #[test]
    fn hot_path_line_is_unchanged_without_a_target() {
        assert_eq!(optimization_cost_suffix(None), "");
    }

    #[test]
    fn invocations_label_matches_the_count() {
        assert_eq!(invocations_label(None), "untracked");
        assert_eq!(invocations_label(Some(0)), "0 invocations");
        assert_eq!(invocations_label(Some(1)), "1 invocation");
        assert_eq!(invocations_label(Some(2)), "2 invocations");
    }

    #[test]
    fn format_window_labels() {
        assert_eq!(format_window(30), "30 s");
        assert_eq!(format_window(60), "1 min");
        assert_eq!(format_window(720), "12 min");
        assert_eq!(format_window(3600 * 3), "3 h");
        assert_eq!(format_window(3600 * 24 * 3), "3 d");
    }
}
