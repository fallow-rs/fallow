//! Shared health CodeClimate finding construction.

use std::path::Path;

use crate::{
    CodeClimateFinding, CodeClimateFindingInput, CodeClimateSeverity, ComplexityViolation,
    CoverageIntelligenceFinding, CoverageIntelligenceRecommendation, CoverageIntelligenceVerdict,
    ExceededThreshold, FindingSeverity, HealthReport, HealthSummary, RuntimeCoverageFinding,
    RuntimeCoverageVerdict, ShallowDirectoryFinding, StylingFinding, StylingFindingSeverity,
    UntestedExportFinding, UntestedFileFinding, build_codeclimate_finding,
    codeclimate_fingerprint_hash, normalize_uri,
};
use fallow_types::output_dead_code::EffectiveSeverity;

struct HealthCodeClimateContext<'a> {
    root: &'a Path,
    /// Held instead of the three run-global ceilings so every description
    /// resolves per finding: an override-affected finding must never be
    /// described against a ceiling it was not measured with (issue #2163).
    summary: &'a HealthSummary,
}

impl HealthCodeClimateContext<'_> {
    fn complexity_finding(&self, finding: &ComplexityViolation) -> CodeClimateFinding {
        let path = codeclimate_path(&finding.path, self.root);
        let check_name = complexity_check_name(finding.exceeded);
        let line_str = finding.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[check_name, &path, &line_str, &finding.name]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &self.complexity_description(finding),
            severity: complexity_codeclimate_severity(finding),
            category: "Complexity",
            path: &path,
            begin_line: Some(finding.line),
            fingerprint: &fp,
        })
    }

    fn threshold_finding(
        &self,
        finding: &crate::InvalidThresholdOverrideFinding,
    ) -> CodeClimateFinding {
        let path = codeclimate_path(&finding.path, self.root);
        let check_name = fallow_types::rules::Rule::InvalidThresholdOverride.report_id();
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &finding.description(),
            severity: if finding.blocks() {
                CodeClimateSeverity::Major
            } else {
                CodeClimateSeverity::Minor
            },
            category: "Bug Risk",
            path: &path,
            begin_line: Some(finding.line),
            fingerprint: &codeclimate_fingerprint_hash(&[
                check_name,
                &path,
                &finding.line.to_string(),
                &finding.problem.to_code().to_string(),
                finding.token.as_deref().unwrap_or_default(),
            ]),
        })
    }

    fn styling_finding(&self, finding: &StylingFinding) -> CodeClimateFinding {
        let path = codeclimate_path(Path::new(&finding.path), self.root);
        let check_name = format!("fallow/{}", finding.code);
        let description = format!("[{}] {}: {}", finding.code, finding.sub_kind, finding.value);
        let line_str = finding.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            &check_name,
            &path,
            &line_str,
            &finding.sub_kind,
            &finding.value,
        ]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name: &check_name,
            description: &description,
            severity: styling_finding_severity(finding.effective_severity),
            category: "Style",
            path: &path,
            begin_line: Some(finding.line),
            fingerprint: &fp,
        })
    }

    fn complexity_description(&self, finding: &ComplexityViolation) -> String {
        let thresholds = finding.resolved_thresholds(self.summary);
        match finding.exceeded {
            ExceededThreshold::Both => format!(
                "'{}' has cyclomatic complexity {} (threshold: {}) and cognitive complexity {} (threshold: {})",
                finding.name,
                finding.cyclomatic,
                thresholds.max_cyclomatic,
                finding.cognitive,
                thresholds.max_cognitive
            ),
            ExceededThreshold::Cyclomatic => format!(
                "'{}' has cyclomatic complexity {} (threshold: {})",
                finding.name, finding.cyclomatic, thresholds.max_cyclomatic
            ),
            ExceededThreshold::Cognitive => format!(
                "'{}' has cognitive complexity {} (threshold: {})",
                finding.name, finding.cognitive, thresholds.max_cognitive
            ),
            ExceededThreshold::Crap
            | ExceededThreshold::CyclomaticCrap
            | ExceededThreshold::CognitiveCrap
            | ExceededThreshold::All => {
                let crap = finding.crap.unwrap_or(0.0);
                let coverage = match finding.coverage_pct {
                    Some(pct) => format!(", coverage {pct:.0}%"),
                    None if finding.crap_is_estimated() => ", estimated coverage".to_string(),
                    None => String::new(),
                };
                format!(
                    "'{}' has CRAP score {crap:.1} (threshold: {:.1}, cyclomatic {}{coverage})",
                    finding.name, thresholds.max_crap, finding.cyclomatic,
                )
            }
            ExceededThreshold::FileLines => format!(
                "File has {} lines (threshold: {})",
                finding.line_count,
                finding.max_file_lines.unwrap_or_default()
            ),
        }
    }

    fn runtime_coverage_finding(&self, finding: &RuntimeCoverageFinding) -> CodeClimateFinding {
        let path = codeclimate_path(&finding.path, self.root);
        let check_name = runtime_coverage_check_name(finding.verdict);
        let invocations_hint = finding.invocations.map_or_else(
            || "untracked".to_owned(),
            |hits| format!("{hits} invocations"),
        );
        let description = format!(
            "'{}' runtime coverage verdict: {} ({})",
            finding.function,
            finding.verdict.human_label(),
            invocations_hint,
        );
        let fp = codeclimate_fingerprint_hash(&[
            check_name,
            &path,
            &finding.line.to_string(),
            &finding.function,
        ]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &description,
            severity: runtime_coverage_severity(finding.verdict),
            category: "Bug Risk",
            path: &path,
            begin_line: Some(finding.line),
            fingerprint: &fp,
        })
    }

    fn coverage_intelligence_finding(
        &self,
        finding: &CoverageIntelligenceFinding,
    ) -> Option<CodeClimateFinding> {
        let severity = coverage_intelligence_severity(finding.verdict)?;
        let path = codeclimate_path(&finding.path, self.root);
        let check_name = coverage_intelligence_check_name(finding.recommendation);
        let identity = finding.identity.as_deref().unwrap_or("code");
        let description = format!(
            "'{}' coverage intelligence verdict: {} ({})",
            identity, finding.verdict, finding.recommendation,
        );
        let fp = codeclimate_fingerprint_hash(&[
            check_name,
            &path,
            &finding.line.to_string(),
            identity,
            &finding.id,
        ]);
        Some(build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &description,
            severity,
            category: "Bug Risk",
            path: &path,
            begin_line: Some(finding.line),
            fingerprint: &fp,
        }))
    }

    fn untested_file_finding(&self, item: &UntestedFileFinding) -> CodeClimateFinding {
        let path = codeclimate_path(&item.file.path, self.root);
        let description = format!(
            "File is runtime-reachable but has no test dependency path ({} value export{})",
            item.file.value_export_count,
            if item.file.value_export_count == 1 {
                ""
            } else {
                "s"
            },
        );
        let fp = codeclimate_fingerprint_hash(&["fallow/untested-file", &path]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/untested-file",
            description: &description,
            severity: CodeClimateSeverity::Minor,
            category: "Coverage",
            path: &path,
            begin_line: None,
            fingerprint: &fp,
        })
    }

    /// The anchor file holds the finding. The fingerprint reads the directory,
    /// so a new anchor file keeps the fingerprint.
    fn shallow_directory_finding(dir: &ShallowDirectoryFinding) -> CodeClimateFinding {
        let directory = normalize_uri(&dir.path.display().to_string());
        let path = normalize_uri(&dir.anchor_file.display().to_string());
        let description = format!(
            "Directory {directory} is shallow: files outside it use {} interface items, and it hides {}",
            dir.shown_count, dir.hidden_count,
        );
        let fp = codeclimate_fingerprint_hash(&["fallow/shallow-directory", &directory]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/shallow-directory",
            description: &description,
            severity: CodeClimateSeverity::Info,
            category: "Complexity",
            path: &path,
            begin_line: None,
            fingerprint: &fp,
        })
    }

    fn untested_export_finding(&self, item: &UntestedExportFinding) -> CodeClimateFinding {
        let path = codeclimate_path(&item.export.path, self.root);
        let description = format!(
            "Export '{}' is runtime-reachable but never referenced by test-reachable modules",
            item.export.export_name
        );
        let line_str = item.export.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/untested-export",
            &path,
            &line_str,
            &item.export.export_name,
        ]);
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/untested-export",
            description: &description,
            severity: CodeClimateSeverity::Minor,
            category: "Coverage",
            path: &path,
            begin_line: Some(item.export.line),
            fingerprint: &fp,
        })
    }
}

fn describe_audit_comparison(cc_row: &mut CodeClimateFinding, finding: &crate::HealthFinding) {
    // A saved budget can be below the base. Show the comparison
    // without changing the fingerprint.
    if !finding.worsened_metrics.is_empty() {
        let class = if finding.attribution == Some(crate::AuditFindingAttribution::Worsened) {
            "worsened"
        } else {
            "introduced"
        };
        let reference = if finding
            .audit_budget
            .is_some_and(|budget| budget.anchor_source == crate::AuditAnchorSource::Baseline)
        {
            "the saved budget"
        } else {
            "the base"
        };
        cc_row.description = format!(
            "{} ({class} against {reference}: {})",
            cc_row.description,
            crate::describe_worsened_metrics(&finding.worsened_metrics)
        );
        if let Some(budget) = finding.audit_budget {
            cc_row.description.push_str(" (");
            cc_row.description.push_str(&budget.describe());
            cc_row.description.push(')');
        }
    } else if let Some(metrics) = finding
        .audit_base
        .and_then(|base| base.describe_exceeded(&finding.violation))
    {
        cc_row.description = format!(
            "{} (inherited from the base: {metrics})",
            cc_row.description
        );
    }
}

/// Build CodeClimate findings from health / complexity analysis results.
#[must_use]
pub fn build_health_codeclimate(report: &HealthReport, root: &Path) -> Vec<CodeClimateFinding> {
    let mut cc_rows = Vec::new();
    let ctx = HealthCodeClimateContext {
        root,
        summary: &report.summary,
    };

    for finding in &report.findings {
        let mut cc_row = ctx.complexity_finding(finding);
        describe_audit_comparison(&mut cc_row, finding);
        if finding.gate_exemption == Some(crate::AuditGateExemption::TestFile) {
            cc_row.description =
                format!("{} (test file: audit does not gate it)", cc_row.description);
        }
        cc_row.audit = finding
            .attribution
            .or_else(|| {
                finding.introduced.map(|introduced| {
                    if introduced {
                        crate::AuditFindingAttribution::Introduced
                    } else {
                        crate::AuditFindingAttribution::Inherited
                    }
                })
            })
            .map(|attribution| crate::AuditReviewContext {
                attribution,
                gate_exemption: finding.gate_exemption,
                gate: None,
            });
        cc_rows.push(cc_row);
    }
    for finding in &report.threshold_findings {
        let mut row = ctx.threshold_finding(finding);
        row.audit = finding
            .introduced
            .map(crate::dead_code_codeclimate::audit_review_context);
        cc_rows.push(row);
    }
    for finding in &report.styling_findings {
        let mut cc_row = ctx.styling_finding(finding);
        cc_row.audit = finding
            .internal
            .introduced
            .map(crate::dead_code_codeclimate::audit_review_context);
        cc_rows.push(cc_row);
    }

    if let Some(ref production) = report.runtime_coverage {
        for finding in &production.findings {
            cc_rows.push(ctx.runtime_coverage_finding(finding));
        }
    }

    if let Some(ref intelligence) = report.coverage_intelligence {
        for finding in &intelligence.findings {
            if let Some(cc_row) = ctx.coverage_intelligence_finding(finding) {
                cc_rows.push(cc_row);
            }
        }
    }

    push_section_findings(&ctx, report, &mut cc_rows);

    cc_rows
}

fn codeclimate_path(path: &Path, root: &Path) -> String {
    normalize_uri(
        &path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string(),
    )
}

/// CI identity for a coverage recommendation.
#[must_use]
pub const fn coverage_intelligence_check_name(
    recommendation: CoverageIntelligenceRecommendation,
) -> &'static str {
    match recommendation {
        CoverageIntelligenceRecommendation::AddTestOrSplitBeforeMerge => {
            "fallow/coverage-intelligence-risky-change"
        }
        CoverageIntelligenceRecommendation::DeleteAfterConfirmingOwner => {
            "fallow/coverage-intelligence-delete"
        }
        CoverageIntelligenceRecommendation::ReviewBeforeChanging => {
            "fallow/coverage-intelligence-review"
        }
        CoverageIntelligenceRecommendation::RefactorCarefullyKeepBehavior => {
            "fallow/coverage-intelligence-refactor"
        }
    }
}

/// CI identity for a threshold, including combined thresholds from saved reports.
#[must_use]
pub const fn complexity_check_name(exceeded: ExceededThreshold) -> &'static str {
    match exceeded {
        ExceededThreshold::Both | ExceededThreshold::Cyclomatic => {
            "fallow/high-cyclomatic-complexity"
        }
        ExceededThreshold::Cognitive => "fallow/high-cognitive-complexity",
        ExceededThreshold::Crap
        | ExceededThreshold::CyclomaticCrap
        | ExceededThreshold::CognitiveCrap
        | ExceededThreshold::All => "fallow/high-crap-score",
        ExceededThreshold::FileLines => "fallow/long-file",
    }
}

/// The CodeClimate severity of a complexity finding.
///
/// The gate severity from the `complexity-*` rules sets it: `error` gives
/// `major` and `warn` gives `minor`, as for dead-code and styling findings.
/// A finding without a gate severity (a saved report from an older version)
/// keeps the band mapping.
const fn complexity_codeclimate_severity(finding: &ComplexityViolation) -> CodeClimateSeverity {
    match finding.effective_severity {
        Some(EffectiveSeverity::Error) => CodeClimateSeverity::Major,
        Some(EffectiveSeverity::Warn) => CodeClimateSeverity::Minor,
        None => health_finding_severity(finding.severity),
    }
}

const fn health_finding_severity(severity: FindingSeverity) -> CodeClimateSeverity {
    match severity {
        FindingSeverity::Critical => CodeClimateSeverity::Critical,
        FindingSeverity::High => CodeClimateSeverity::Major,
        FindingSeverity::Moderate => CodeClimateSeverity::Minor,
    }
}

const fn styling_finding_severity(severity: StylingFindingSeverity) -> CodeClimateSeverity {
    match severity {
        StylingFindingSeverity::Error => CodeClimateSeverity::Major,
        StylingFindingSeverity::Warn => CodeClimateSeverity::Minor,
    }
}

/// CI identity for a runtime coverage verdict.
#[must_use]
pub const fn runtime_coverage_check_name(verdict: RuntimeCoverageVerdict) -> &'static str {
    match verdict {
        RuntimeCoverageVerdict::SafeToDelete => "fallow/runtime-safe-to-delete",
        RuntimeCoverageVerdict::ReviewRequired => "fallow/runtime-review-required",
        RuntimeCoverageVerdict::LowTraffic => "fallow/runtime-low-traffic",
        RuntimeCoverageVerdict::CoverageUnavailable => "fallow/runtime-coverage-unavailable",
        RuntimeCoverageVerdict::Active | RuntimeCoverageVerdict::Unknown => {
            "fallow/runtime-coverage"
        }
    }
}

const fn runtime_coverage_severity(verdict: RuntimeCoverageVerdict) -> CodeClimateSeverity {
    match verdict {
        RuntimeCoverageVerdict::SafeToDelete => CodeClimateSeverity::Critical,
        RuntimeCoverageVerdict::ReviewRequired => CodeClimateSeverity::Major,
        _ => CodeClimateSeverity::Minor,
    }
}

const fn coverage_intelligence_severity(
    verdict: CoverageIntelligenceVerdict,
) -> Option<CodeClimateSeverity> {
    match verdict {
        CoverageIntelligenceVerdict::RiskyChangeDetected
        | CoverageIntelligenceVerdict::HighConfidenceDelete => Some(CodeClimateSeverity::Major),
        CoverageIntelligenceVerdict::ReviewRequired
        | CoverageIntelligenceVerdict::RefactorCarefully => Some(CodeClimateSeverity::Minor),
        CoverageIntelligenceVerdict::Clean | CoverageIntelligenceVerdict::Unknown => None,
    }
}

/// The findings of the coverage gaps and shallow directories sections.
fn push_section_findings(
    ctx: &HealthCodeClimateContext<'_>,
    report: &HealthReport,
    cc_rows: &mut Vec<CodeClimateFinding>,
) {
    if let Some(ref gaps) = report.coverage_gaps {
        cc_rows.extend(
            gaps.files
                .iter()
                .map(|item| ctx.untested_file_finding(item)),
        );
        cc_rows.extend(
            gaps.exports
                .iter()
                .map(|item| ctx.untested_export_finding(item)),
        );
    }
    if let Some(ref section) = report.shallow_directories {
        cc_rows.extend(
            section
                .directories
                .iter()
                .map(HealthCodeClimateContext::shallow_directory_finding),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use crate::{
        ComplexityViolation, ExceededThreshold, FindingSeverity, HealthReport, HealthSummary,
        StylingFinding, StylingFindingSeverity,
    };

    use super::*;

    #[test]
    fn health_codeclimate_uses_relative_normalized_paths() {
        let report = HealthReport {
            summary: HealthSummary {
                max_cyclomatic_threshold: 10,
                max_cognitive_threshold: 8,
                max_crap_threshold: 30.0,
                ..HealthSummary::default()
            },
            findings: vec![
                ComplexityViolation {
                    path: PathBuf::from("/root/app/[id]/page.tsx"),
                    name: "render".to_string(),
                    line: 7,
                    col: 0,
                    cyclomatic: 12,
                    standard_cyclomatic: None,
                    cognitive: 9,
                    line_count: 20,
                    param_count: 1,
                    react_hook_count: 0,
                    react_jsx_max_depth: 0,
                    react_prop_count: 0,
                    react_hook_profile: None,
                    exceeded: ExceededThreshold::Both,
                    effective_severity: None,
                    severity: FindingSeverity::High,
                    mutation: None,
                    coverage_pct: None,
                    crap: None,
                    coverage_tier: None,
                    coverage_source: None,
                    inherited_from: None,
                    component_rollup: None,
                    contributions: Vec::new(),
                    effective_thresholds: None,
                    threshold_source: None,
                    override_comment_line: None,
                    max_file_lines: None,
                }
                .into(),
            ],
            ..HealthReport::default()
        };

        let cc_rows = build_health_codeclimate(&report, Path::new("/root"));

        assert_eq!(cc_rows.len(), 1);
        let cc_row = &cc_rows[0];
        assert_eq!(cc_row.check_name, "fallow/high-cyclomatic-complexity");
        assert_eq!(cc_row.location.path, "app/%5Bid%5D/page.tsx");
        assert_eq!(cc_row.location.lines.begin, 7);
        assert_eq!(cc_row.severity, CodeClimateSeverity::Major);
    }

    #[test]
    fn health_codeclimate_includes_styling_findings() {
        let report = HealthReport {
            styling_findings: vec![StylingFinding {
                internal: crate::StylingFindingInternal::default(),
                code: "css-selector-complexity".to_string(),
                sub_kind: "high-specificity".to_string(),
                path: "src/styles.css".to_string(),
                line: 4,
                value: "#app .card .title".to_string(),
                effective_severity: StylingFindingSeverity::Error,
                blast_radius: None,
                confidence: None,
                agent_disposition: None,
                nearest_token: None,
                fix_hint: None,
                actions: Vec::new(),
            }],
            ..HealthReport::default()
        };

        let cc_rows = build_health_codeclimate(&report, Path::new("/root"));

        assert_eq!(cc_rows.len(), 1);
        let cc_row = &cc_rows[0];
        assert_eq!(cc_row.check_name, "fallow/css-selector-complexity");
        assert_eq!(cc_row.location.path, "src/styles.css");
        assert_eq!(cc_row.location.lines.begin, 4);
        assert_eq!(cc_row.severity, CodeClimateSeverity::Major);
        assert_eq!(
            cc_row.audit, None,
            "outside an audit there is no attribution"
        );

        let mut inherited = report;
        inherited.styling_findings[0].internal.introduced = Some(false);
        let cc_rows = build_health_codeclimate(&inherited, Path::new("/root"));
        assert_eq!(
            cc_rows[0].audit.map(|context| context.attribution),
            Some(crate::AuditFindingAttribution::Inherited)
        );
        assert_eq!(cc_rows[0].fingerprint, cc_row.fingerprint);
    }

    fn crap_violation(
        effective_thresholds: Option<crate::HealthEffectiveThresholds>,
    ) -> ComplexityViolation {
        ComplexityViolation {
            path: PathBuf::from("/root/src/Board.astro"),
            name: "<template>".to_string(),
            line: 6,
            col: 3,
            cyclomatic: 11,
            standard_cyclomatic: None,
            cognitive: 4,
            line_count: 20,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            react_hook_profile: None,
            exceeded: ExceededThreshold::Crap,
            effective_severity: None,
            severity: FindingSeverity::Critical,
            mutation: None,
            coverage_pct: None,
            crap: Some(132.0),
            coverage_tier: None,
            coverage_source: None,
            inherited_from: None,
            component_rollup: None,
            contributions: Vec::new(),
            threshold_source: effective_thresholds.map(|_| crate::ThresholdSource::Override),
            override_comment_line: None,
            max_file_lines: None,
            effective_thresholds,
        }
    }

    fn crap_report(effective_thresholds: Option<crate::HealthEffectiveThresholds>) -> HealthReport {
        HealthReport {
            summary: HealthSummary {
                max_crap_threshold: 30.0,
                ..HealthSummary::default()
            },
            findings: vec![crap_violation(effective_thresholds).into()],
            ..HealthReport::default()
        }
    }

    /// The CodeClimate description feeds `pr-comment-*` and `review-*` too, so
    /// it must quote the ceiling the finding was measured with, matching SARIF
    /// (issue #2163).
    #[test]
    fn codeclimate_description_uses_the_override_ceiling_not_the_global_one() {
        let report = crap_report(Some(crate::HealthEffectiveThresholds {
            max_cyclomatic: 20,
            max_cognitive: 15,
            max_crap: 100.0,
            max_unit_size: 60,
        }));

        let cc_rows = build_health_codeclimate(&report, Path::new("/root"));

        assert_eq!(cc_rows.len(), 1);
        assert!(
            cc_rows[0].description.contains("threshold: 100.0"),
            "{}",
            cc_rows[0].description
        );
        assert!(
            !cc_rows[0].description.contains("threshold: 30.0"),
            "{}",
            cc_rows[0].description
        );
    }

    #[test]
    fn codeclimate_description_falls_back_to_the_global_ceiling() {
        let cc_rows = build_health_codeclimate(&crap_report(None), Path::new("/root"));

        assert_eq!(cc_rows.len(), 1);
        assert!(
            cc_rows[0].description.contains("threshold: 30.0"),
            "{}",
            cc_rows[0].description
        );
    }

    #[test]
    fn codeclimate_crap_description_marks_estimated_coverage() {
        let mut report = crap_report(None);
        report.findings[0].violation.coverage_source = Some(crate::CoverageSource::Estimated);
        let cc_rows = build_health_codeclimate(&report, Path::new("/root"));
        assert!(
            cc_rows[0]
                .description
                .ends_with("cyclomatic 11, estimated coverage)"),
            "{}",
            cc_rows[0].description
        );
    }

    #[test]
    fn health_severities_reach_serialized_codeclimate_findings() {
        for (severity, expected) in [
            (FindingSeverity::Critical, "critical"),
            (FindingSeverity::High, "major"),
            (FindingSeverity::Moderate, "minor"),
        ] {
            let mut violation = crap_violation(None);
            violation.severity = severity;
            let report = HealthReport {
                findings: vec![violation.into()],
                ..HealthReport::default()
            };
            let cc_rows = crate::codeclimate_findings_to_value(&build_health_codeclimate(
                &report,
                Path::new("/root"),
            ));
            let cc_rows = cc_rows
                .as_array()
                .expect("CodeClimate output must be an array");
            assert_eq!(cc_rows.len(), 1);
            assert_eq!(cc_rows[0]["severity"], expected);
            assert_eq!(cc_rows[0]["check_name"], "fallow/high-crap-score");
        }
    }

    #[test]
    fn runtime_verdicts_reach_serialized_codeclimate_findings() {
        use crate::{RuntimeCoverageConfidence, RuntimeCoverageEvidence, RuntimeCoverageReport};

        for (verdict, check_name, severity) in [
            (
                RuntimeCoverageVerdict::SafeToDelete,
                "fallow/runtime-safe-to-delete",
                "critical",
            ),
            (
                RuntimeCoverageVerdict::ReviewRequired,
                "fallow/runtime-review-required",
                "major",
            ),
            (
                RuntimeCoverageVerdict::LowTraffic,
                "fallow/runtime-low-traffic",
                "minor",
            ),
            (
                RuntimeCoverageVerdict::CoverageUnavailable,
                "fallow/runtime-coverage-unavailable",
                "minor",
            ),
            (
                RuntimeCoverageVerdict::Active,
                "fallow/runtime-coverage",
                "minor",
            ),
            (
                RuntimeCoverageVerdict::Unknown,
                "fallow/runtime-coverage",
                "minor",
            ),
        ] {
            let report = HealthReport {
                runtime_coverage: Some(RuntimeCoverageReport {
                    findings: vec![RuntimeCoverageFinding {
                        cloud_context: None,
                        id: "runtime-fixture".to_string(),
                        stable_id: None,
                        source_hash: None,
                        path: PathBuf::from("/root/src/legacy.ts"),
                        function: "legacyHelper".to_string(),
                        line: 12,
                        verdict,
                        invocations: Some(0),
                        confidence: RuntimeCoverageConfidence::High,
                        evidence: RuntimeCoverageEvidence {
                            static_status: "unused".to_string(),
                            test_coverage: "not_covered".to_string(),
                            test_only_reference: None,
                            v8_tracking: "tracked".to_string(),
                            untracked_reason: None,
                            observation_days: 30,
                            deployments_observed: 3,
                        },
                        actions: Vec::new(),
                        discriminators: None,
                    }],
                    ..RuntimeCoverageReport::default()
                }),
                ..HealthReport::default()
            };
            let cc_rows = crate::codeclimate_findings_to_value(&build_health_codeclimate(
                &report,
                Path::new("/root"),
            ));
            let cc_rows = cc_rows
                .as_array()
                .expect("CodeClimate output must be an array");
            assert_eq!(cc_rows.len(), 1, "{verdict:?}");
            assert_eq!(cc_rows[0]["check_name"], check_name);
            assert_eq!(cc_rows[0]["severity"], severity);
            assert_eq!(cc_rows[0]["location"]["path"], "src/legacy.ts");
            assert_eq!(cc_rows[0]["location"]["lines"]["begin"], 12);
        }
    }

    #[test]
    fn coverage_intelligence_verdicts_and_recommendations_reach_serialized_findings() {
        use crate::{
            CoverageIntelligenceConfidence, CoverageIntelligenceEvidence,
            CoverageIntelligenceReport,
        };

        let recommendations = [
            (
                CoverageIntelligenceRecommendation::AddTestOrSplitBeforeMerge,
                "fallow/coverage-intelligence-risky-change",
            ),
            (
                CoverageIntelligenceRecommendation::DeleteAfterConfirmingOwner,
                "fallow/coverage-intelligence-delete",
            ),
            (
                CoverageIntelligenceRecommendation::ReviewBeforeChanging,
                "fallow/coverage-intelligence-review",
            ),
            (
                CoverageIntelligenceRecommendation::RefactorCarefullyKeepBehavior,
                "fallow/coverage-intelligence-refactor",
            ),
        ];
        for (verdict, severity) in [
            (
                CoverageIntelligenceVerdict::RiskyChangeDetected,
                Some("major"),
            ),
            (
                CoverageIntelligenceVerdict::HighConfidenceDelete,
                Some("major"),
            ),
            (CoverageIntelligenceVerdict::ReviewRequired, Some("minor")),
            (
                CoverageIntelligenceVerdict::RefactorCarefully,
                Some("minor"),
            ),
            (CoverageIntelligenceVerdict::Clean, None),
            (CoverageIntelligenceVerdict::Unknown, None),
        ] {
            for (recommendation, check_name) in recommendations {
                let report = HealthReport {
                    coverage_intelligence: Some(CoverageIntelligenceReport {
                        schema_version: crate::CoverageIntelligenceSchemaVersion::default(),
                        verdict,
                        summary: crate::CoverageIntelligenceSummary::default(),
                        findings: vec![CoverageIntelligenceFinding {
                            id: "coverage-fixture".to_string(),
                            path: PathBuf::from("/root/src/legacy.ts"),
                            identity: Some("legacyHelper".to_string()),
                            line: 12,
                            verdict,
                            signals: Vec::new(),
                            recommendation,
                            confidence: CoverageIntelligenceConfidence::High,
                            related_ids: Vec::new(),
                            evidence: CoverageIntelligenceEvidence::default(),
                            actions: Vec::new(),
                        }],
                    }),
                    ..HealthReport::default()
                };
                let cc_rows = crate::codeclimate_findings_to_value(&build_health_codeclimate(
                    &report,
                    Path::new("/root"),
                ));
                let cc_rows = cc_rows
                    .as_array()
                    .expect("CodeClimate output must be an array");
                if let Some(severity) = severity {
                    assert_eq!(cc_rows.len(), 1, "{verdict:?}");
                    assert_eq!(cc_rows[0]["check_name"], check_name);
                    assert_eq!(cc_rows[0]["severity"], severity);
                    assert_eq!(cc_rows[0]["location"]["path"], "src/legacy.ts");
                } else {
                    assert!(cc_rows.is_empty(), "{verdict:?}");
                }
            }
        }
    }
}
