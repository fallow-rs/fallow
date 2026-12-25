//! Complexity notes of the audit view: the findings that are worse than the
//! base, and the findings in test files that do not gate the verdict.

use fallow_config::{AuditGate, AuditWorsened, OutputFormat};

use crate::report::colorize::Colorize;
use crate::report::sink::outln;

use super::AuditResult;

/// One row for each complex function whose measured values grew against
/// the matched base finding, with the base and head values. Prints nothing
/// without a base snapshot or when no value grew. Compact and markdown get
/// their own row shape.
pub(super) fn print_audit_worsened_section(
    result: &AuditResult,
    health: &crate::health::HealthResult,
    show_headers: bool,
) {
    let lines = audit_worsened_lines(result, health);
    if lines.is_empty() {
        return;
    }
    match result.output {
        OutputFormat::Markdown => {
            outln!();
            outln!("### Worse than base\n");
            outln!("| File | Function | Attribution | Grown metrics |");
            outln!("|:-----|:---------|:------------|:--------------|");
        }
        OutputFormat::Compact => {}
        _ => super::print_audit_section_header(
            show_headers,
            "── Worse than base ────────────────────────────────",
        ),
    }
    for line in lines {
        outln!("{line}");
    }
}

/// One complexity finding with grown metrics, for the worsened section.
struct WorsenedRow<'a> {
    path: String,
    line: u32,
    name: &'a str,
    worsened: bool,
    exempt: bool,
    metrics: &'a [fallow_output::WorsenedMetric],
    budget: Option<fallow_output::AuditBudget>,
}

/// The rendered rows of [`print_audit_worsened_section`] in the output format
/// of the run.
fn audit_worsened_lines(result: &AuditResult, health: &crate::health::HealthResult) -> Vec<String> {
    let root = &health.config.root;
    health
        .report
        .findings
        .chunk_by(fallow_output::same_function)
        .filter_map(|limits| {
            // An introduced finding says more than a worsened one.
            limits
                .iter()
                .filter(|finding| !finding.worsened_metrics.is_empty())
                .min_by_key(|finding| is_worsened(finding))
        })
        .map(|finding| {
            let row = WorsenedRow {
                path: finding
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&finding.path)
                    .display()
                    .to_string()
                    .replace('\\', "/"),
                line: finding.line,
                name: &finding.name,
                worsened: is_worsened(finding),
                exempt: finding.gate_exemption.is_some(),
                metrics: &finding.worsened_metrics,
                budget: finding.audit_budget,
            };
            render_worsened_row(&row, result.output, result.attribution.worsened)
        })
        .collect()
}

fn is_worsened(finding: &fallow_output::HealthFinding) -> bool {
    finding.attribution == Some(fallow_output::AuditFindingAttribution::Worsened)
}

/// Compact token of a grown metric, the same spelling as its JSON value.
const fn worsened_metric_token(metric: fallow_output::WorsenedMetricKind) -> &'static str {
    match metric {
        fallow_output::WorsenedMetricKind::Cyclomatic => "cyclomatic",
        fallow_output::WorsenedMetricKind::Cognitive => "cognitive",
        fallow_output::WorsenedMetricKind::Crap => "crap",
        fallow_output::WorsenedMetricKind::LineCount => "line_count",
    }
}

fn render_worsened_row(row: &WorsenedRow<'_>, output: OutputFormat, mode: AuditWorsened) -> String {
    let detail = row
        .budget
        .map_or_else(String::new, |budget| format!(" ({})", budget.describe()));
    let attribution = if row.worsened {
        "worsened"
    } else {
        "introduced"
    };
    match output {
        OutputFormat::Compact => {
            let metrics = row
                .metrics
                .iter()
                .map(|metric| {
                    format!(
                        "{}={}->{}{}",
                        worsened_metric_token(metric.metric),
                        fallow_output::format_metric_value(metric.base),
                        fallow_output::format_metric_value(metric.head),
                        metric.source_note(),
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "worse-than-base:{}:{}:{}:attribution={attribution},{metrics}{detail}",
                row.path, row.line, row.name
            )
        }
        OutputFormat::Markdown => format!(
            "| {} | {} | {attribution} | {}{detail} |",
            fallow_output::markdown_table_code_span(&format!("{}:{}", row.path, row.line)),
            fallow_output::markdown_table_code_span(row.name),
            fallow_output::markdown_table_text(&fallow_output::describe_worsened_metrics(
                row.metrics
            ))
        ),
        _ => {
            let note = if row.worsened && row.exempt {
                "worsened, not gated: test file"
            } else if row.worsened {
                worsened_class_label(mode)
            } else {
                "introduced: a new limit or a higher tier"
            };
            format!(
                "  {}:{} {}  {}  ({note}){detail}",
                row.path,
                row.line,
                row.name,
                fallow_output::describe_worsened_metrics(row.metrics)
            )
        }
    }
}

/// How the worsened findings of the run take part in the verdict. A finding in
/// a test file can be exempt from the gate.
pub(super) fn worsened_note_label(result: &AuditResult) -> String {
    let exempt = result.health.as_ref().map_or(0, |health| {
        let findings = health.report.findings.iter();
        findings
            .filter(|finding| is_worsened(finding) && finding.gate_exemption.is_some())
            .count()
    });
    let label = worsened_class_label(result.attribution.worsened);
    if exempt == 0 {
        label.to_owned()
    } else if exempt >= result.attribution.complexity_worsened {
        "worsened, not gated: test file".to_owned()
    } else {
        format!("{label}, {exempt} in test files not gated")
    }
}

/// How a worsened finding takes part in the verdict, for human output.
const fn worsened_class_label(mode: AuditWorsened) -> &'static str {
    match mode {
        AuditWorsened::Warn => "worsened: warn only, --worsened error gates it",
        AuditWorsened::Error => "worsened: gated by --worsened error",
        AuditWorsened::Off => "worsened: off",
    }
}

/// One row for each complex function in a test file that would otherwise
/// take part in the gate: every such finding under `--gate all`, and the
/// introduced and worsened ones under `--gate new-only`. The JSON field
/// `gate_exemption` marks every finding in a test file.
pub(super) fn print_audit_test_file_section(
    result: &AuditResult,
    health: &crate::health::HealthResult,
    show_headers: bool,
) {
    let root = &health.config.root;
    let new_only = matches!(result.attribution.gate, AuditGate::NewOnly);
    let lines: Vec<String> = health
        .report
        .findings
        .chunk_by(fallow_output::same_function)
        .filter_map(|limits| {
            limits.iter().find(|finding| {
                finding.gate_exemption.is_some()
                    && (!new_only || finding.introduced == Some(true) || is_worsened(finding))
            })
        })
        .filter_map(|finding| {
            let exemption = finding.gate_exemption?;
            let path = finding
                .path
                .strip_prefix(root)
                .unwrap_or(&finding.path)
                .display()
                .to_string()
                .replace('\\', "/");
            Some(render_test_file_row(
                &path,
                finding.line,
                &finding.name,
                exemption,
                result.output,
            ))
        })
        .collect();
    if lines.is_empty() {
        return;
    }
    match result.output {
        OutputFormat::Markdown => {
            outln!();
            outln!("### Test files, not gated\n");
            outln!("| File | Function | Gate |");
            outln!("|:-----|:---------|:-----|");
        }
        OutputFormat::Compact => {}
        _ => super::print_audit_section_header(
            show_headers,
            "── Test files, not gated ──────────────────────────",
        ),
    }
    for line in lines {
        outln!("{line}");
    }
}

fn render_test_file_row(
    path: &str,
    line: u32,
    name: &str,
    exemption: fallow_output::AuditGateExemption,
    output: OutputFormat,
) -> String {
    match output {
        OutputFormat::Compact => {
            format!("gate-exemption:{path}:{line}:{name}:{}", exemption.token())
        }
        OutputFormat::Markdown => format!(
            "| {} | {} | warn only: test file |",
            fallow_output::markdown_table_code_span(&format!("{path}:{line}")),
            fallow_output::markdown_table_code_span(name),
        ),
        _ => format!("  {path}:{line} {name}  (test file: warn only, audit does not gate it)"),
    }
}

/// Count line under the status line for the complexity findings that exceed
/// the CRAP ceiling with estimated coverage. Prints nothing when no such
/// finding exists.
pub(super) fn print_estimated_crap_note(result: &AuditResult) {
    let Some(ref health) = result.health else {
        return;
    };
    if let Some(note) = estimated_crap_note(&health.report) {
        eprintln!("  {}", note.dimmed());
    }
}

fn estimated_crap_note(report: &fallow_output::HealthReport) -> Option<String> {
    let count = report
        .findings
        .iter()
        .filter(|finding| finding.exceeded.includes_crap() && finding.crap_is_estimated())
        .count();
    if count == 0 {
        return None;
    }
    let (noun, verb) = if count == 1 {
        ("finding", "uses")
    } else {
        ("findings", "use")
    };
    Some(format!(
        "{count} CRAP {noun} {verb} estimated coverage; pass `--coverage <coverage-final.json>` for measured scores"
    ))
}

#[cfg(test)]
mod estimated_crap_note_tests {
    use fallow_output::{
        ComplexityViolation, CoverageSource, ExceededThreshold, HealthFinding, HealthReport,
    };

    use super::estimated_crap_note;

    fn finding(exceeded: ExceededThreshold, source: CoverageSource) -> HealthFinding {
        ComplexityViolation {
            exceeded,
            crap: Some(72.0),
            coverage_source: Some(source),
            ..Default::default()
        }
        .into()
    }

    #[test]
    fn counts_only_crap_findings_with_estimated_coverage() {
        let report = HealthReport {
            findings: vec![
                finding(ExceededThreshold::Crap, CoverageSource::Estimated),
                finding(
                    ExceededThreshold::CyclomaticCrap,
                    CoverageSource::EstimatedComponentInherited,
                ),
                finding(ExceededThreshold::Crap, CoverageSource::Istanbul),
                finding(ExceededThreshold::Cyclomatic, CoverageSource::Estimated),
            ],
            ..Default::default()
        };
        assert_eq!(
            estimated_crap_note(&report).as_deref(),
            Some(
                "2 CRAP findings use estimated coverage; pass `--coverage <coverage-final.json>` for measured scores"
            )
        );
    }

    #[test]
    fn measured_coverage_prints_no_note() {
        let report = HealthReport {
            findings: vec![finding(ExceededThreshold::Crap, CoverageSource::Istanbul)],
            ..Default::default()
        };
        assert_eq!(estimated_crap_note(&report), None);
    }
}
