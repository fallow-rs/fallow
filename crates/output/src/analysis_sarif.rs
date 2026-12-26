//! Shared SARIF output assembly for health and duplication reports.

use std::path::Path;

use crate::{
    CoverageIntelligenceRecommendation, CoverageIntelligenceReport, CoverageIntelligenceVerdict,
    ExceededThreshold, FindingSeverity, HealthReport, RuntimeCoverageReport,
    RuntimeCoverageVerdict, SarifDocument, SarifDocumentInput, SarifFindingInput,
    SarifRelatedLocation, SarifResultSink, SarifSourceSnippetCache as SourceSnippetCache,
    StylingFindingSeverity, build_sarif_document, json_paths::encode_sarif_uri, normalize_uri,
    sarif::append_sarif_runs_with_category,
};
use fallow_types::duplication::{CloneGroup, DuplicationReport};
use fallow_types::output_dead_code::EffectiveSeverity;

type SarifRuleBuilder<'a> = dyn Fn(&str, &str, &str) -> serde_json::Value + 'a;

/// Build the SARIF tree of [`duplication_sarif_document`].
#[must_use]
pub fn build_duplication_sarif(
    report: &DuplicationReport,
    root: &Path,
    rule_builder: &SarifRuleBuilder<'_>,
) -> serde_json::Value {
    duplication_sarif_document(report, root, rule_builder).to_value()
}

/// A SARIF document with one result per clone instance.
#[must_use]
pub fn duplication_sarif_document<'a>(
    report: &'a DuplicationReport,
    root: &'a Path,
    rule_builder: &SarifRuleBuilder<'_>,
) -> SarifDocument<'a> {
    duplication_sarif_document_with_group(report, root, rule_builder, None, |_| None)
}

/// The input of the duplication run of a multi-run SARIF document.
#[derive(Clone, Copy)]
pub struct DuplicationSarifInput<'a> {
    /// The duplication report whose clone instances become results.
    pub report: &'a DuplicationReport,
    /// The project root that result URIs are relative to.
    pub root: &'a Path,
    /// The builder of the `fallow/code-duplication` rule definition.
    pub rule_builder: &'a SarifRuleBuilder<'a>,
    /// The audit grade of each clone group, in report order. `None` outside
    /// `fallow audit`: each result is then a `warning`.
    pub audit: Option<&'a [crate::CloneGroupSarifGrade]>,
}

/// Append the duplication run to the runs of a multi-run SARIF document.
///
/// The bare command, `fallow audit` and `fallow report --from` merge several
/// analyses into one document. Their duplication run has the shape of
/// `fallow duplication --format sarif`: one result per clone instance, with a file
/// location, and a declared `fallow/code-duplication` rule. A run without an
/// `automationDetails.id` gets `category`. A report with no clone groups and
/// no stale `code-duplication` marker adds no run.
///
/// With `audit`, the level of each result follows the audit grade of its
/// group, and each result gives the other instances of its group as
/// `relatedLocations`.
pub fn extend_sarif_runs_with_duplication(
    runs: &mut Vec<serde_json::Value>,
    input: DuplicationSarifInput<'_>,
    category: &str,
) {
    if let Some(document) = duplication_run_sarif_document(input) {
        append_sarif_runs_with_category(runs, document.to_value(), category);
    }
}

/// The duplication run of a multi-run SARIF document, as described for
/// [`extend_sarif_runs_with_duplication`]. `None` when the report adds no run.
#[must_use]
pub fn duplication_run_sarif_document(
    input: DuplicationSarifInput<'_>,
) -> Option<SarifDocument<'_>> {
    if input.report.clone_groups.is_empty()
        && input.report.stale_suppressions.is_empty()
        && input.report.range_marker_problems.is_empty()
    {
        return None;
    }
    // A grade list of another length does not belong to this report, so no
    // group takes a grade of another group.
    let audit = input
        .audit
        .filter(|grades| grades.len() == input.report.clone_groups.len());
    Some(duplication_sarif_document_with_group(
        input.report,
        input.root,
        input.rule_builder,
        audit,
        |_| None,
    ))
}

/// Build the SARIF tree of [`grouped_duplication_sarif_document`].
#[must_use]
pub fn build_grouped_duplication_sarif(
    report: &DuplicationReport,
    root: &Path,
    rule_builder: &SarifRuleBuilder<'_>,
    group_for_clone: impl Fn(&CloneGroup) -> String,
) -> serde_json::Value {
    grouped_duplication_sarif_document(report, root, rule_builder, group_for_clone).to_value()
}

/// [`duplication_sarif_document`] with a `group` property on each clone result.
#[must_use]
pub fn grouped_duplication_sarif_document<'a>(
    report: &'a DuplicationReport,
    root: &'a Path,
    rule_builder: &SarifRuleBuilder<'_>,
    group_for_clone: impl Fn(&CloneGroup) -> String + 'a,
) -> SarifDocument<'a> {
    duplication_sarif_document_with_group(report, root, rule_builder, None, move |group| {
        Some(group_for_clone(group))
    })
}

fn duplication_sarif_document_with_group<'a>(
    report: &'a DuplicationReport,
    root: &'a Path,
    rule_builder: &SarifRuleBuilder<'_>,
    audit: Option<&'a [crate::CloneGroupSarifGrade]>,
    group_for_clone: impl Fn(&CloneGroup) -> Option<String> + 'a,
) -> SarifDocument<'a> {
    let input = SarifDocumentInput {
        rules: duplication_sarif_rules(report, rule_builder, audit),
        tool_version: env!("CARGO_PKG_VERSION"),
    };
    build_sarif_document(input, move |sarif_results| {
        let snippets = &mut SourceSnippetCache::with_root(root);
        for (index, group) in report.clone_groups.iter().enumerate() {
            let clone = CloneResults {
                group,
                number: index + 1,
                grade: audit.and_then(|grades| grades.get(index)),
                owner: group_for_clone(group),
            };
            push_clone_group_results(sarif_results, &clone, root, snippets);
        }
        push_range_marker_results(sarif_results, report, root, snippets);
        push_stale_marker_results(sarif_results, report, root, snippets);
    })
}

/// The rules of a duplication run. The default level of each rule is the
/// highest level of its results.
fn duplication_sarif_rules(
    report: &DuplicationReport,
    rule_builder: &SarifRuleBuilder<'_>,
    audit: Option<&[crate::CloneGroupSarifGrade]>,
) -> Vec<serde_json::Value> {
    let clone_levels = report
        .clone_groups
        .iter()
        .enumerate()
        .flat_map(|(index, group)| {
            let grade = audit.and_then(|grades| grades.get(index));
            (0..group.instances.len()).map(move |position| clone_level(group, grade, position))
        });
    let mut rules = vec![rule_builder(
        "fallow/code-duplication",
        "Duplicated code block",
        highest_level(clone_levels),
    )];
    if !report.range_marker_problems.is_empty() {
        let levels = report
            .range_marker_problems
            .iter()
            .map(|marker| severity_level(marker.effective_severity));
        rules.push(rule_builder(
            fallow_types::rules::Rule::InvalidSuppressionMarker.report_id(),
            "Invalid suppression marker",
            highest_level(levels),
        ));
    }
    if !report.stale_suppressions.is_empty() {
        let levels = report
            .stale_suppressions
            .iter()
            .map(|stale| severity_level(stale.effective_severity));
        rules.push(rule_builder(
            "fallow/stale-suppression",
            "Stale suppression",
            highest_level(levels),
        ));
    }
    rules
}

fn highest_level(mut levels: impl Iterator<Item = &'static str>) -> &'static str {
    if levels.any(|level| level == "error") {
        "error"
    } else {
        "warning"
    }
}

const fn severity_level(severity: Option<EffectiveSeverity>) -> &'static str {
    match severity {
        Some(EffectiveSeverity::Error) => "error",
        Some(EffectiveSeverity::Warn) | None => "warning",
    }
}

/// The level of one clone instance: its audit grade, else the group severity.
fn clone_level(
    group: &CloneGroup,
    grade: Option<&crate::CloneGroupSarifGrade>,
    position: usize,
) -> &'static str {
    grade
        .and_then(|grade| grade.levels.get(position).copied())
        .unwrap_or_else(|| severity_level(group.effective_severity))
}

/// One clone group with the facts that its results share.
struct CloneResults<'a> {
    group: &'a CloneGroup,
    /// The 1-based number of the group in the report.
    number: usize,
    grade: Option<&'a crate::CloneGroupSarifGrade>,
    owner: Option<String>,
}

/// One result per instance of a clone group.
#[expect(
    clippy::cast_possible_truncation,
    reason = "line and column values are bounded by source size"
)]
fn push_clone_group_results(
    sarif_results: &mut SarifResultSink<'_>,
    clone: &CloneResults<'_>,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    let CloneResults {
        group,
        number,
        grade,
        ref owner,
    } = *clone;
    let message = format!(
        "Code clone group {number} ({} lines, {} instances)",
        group.line_count,
        group.instances.len()
    );
    for (position, instance) in group.instances.iter().enumerate() {
        let uri = relative_uri(&instance.file, root);
        let start_line = instance.start_line as u32;
        let mut result = SarifFindingInput::new(
            "fallow/code-duplication",
            clone_level(group, grade, position),
            &message,
            &uri,
            Some((start_line, (instance.start_col + 1) as u32)),
            snippets.line_text(&instance.file, start_line),
        );
        result.set_property("location", group.location.as_str());
        if let Some(owner) = owner {
            result.set_property("group", owner.as_str());
        }
        if let Some(grade) = grade {
            let related = clone_related_locations(group, position, root);
            result.related_locations = (!related.is_empty()).then_some(related);
            crate::clone_sarif_grade::set_audit_clone_properties(&mut result, grade, position);
        }
        sarif_results.push(result);
    }
}

/// One result per invalid range marker.
fn push_range_marker_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &DuplicationReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    for marker in &report.range_marker_problems {
        let line = marker.problem.line;
        let message = marker.problem.description();
        let uri = relative_uri(&marker.path, root);
        let mut result = SarifFindingInput::new(
            fallow_types::rules::Rule::InvalidSuppressionMarker.report_id(),
            severity_level(marker.effective_severity),
            &message,
            &uri,
            Some((line, 1)),
            snippets.line_text(&marker.path, line),
        );
        if let Some(introduced) = marker.introduced {
            result.set_property("introduced", introduced);
        }
        sarif_results.push(result);
    }
}

/// One result per stale `code-duplication` marker.
fn push_stale_marker_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &DuplicationReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    for stale in &report.stale_suppressions {
        sarif_results.push(SarifFindingInput::new(
            "fallow/stale-suppression",
            severity_level(stale.effective_severity),
            &stale.display_message(),
            &relative_uri(&stale.path, root),
            Some((stale.line, stale.col + 1)),
            snippets.line_text(&stale.path, stale.line),
        ));
    }
}

/// Build the SARIF tree of [`health_sarif_document`].
#[must_use]
pub fn build_health_sarif(
    report: &HealthReport,
    root: &Path,
    rule_builder: &SarifRuleBuilder<'_>,
) -> serde_json::Value {
    health_sarif_document(report, root, rule_builder).to_value()
}

/// A SARIF document with the results of a health report.
#[must_use]
pub fn health_sarif_document<'a>(
    report: &'a HealthReport,
    root: &'a Path,
    rule_builder: &SarifRuleBuilder<'_>,
) -> SarifDocument<'a> {
    let input = SarifDocumentInput {
        rules: health_sarif_rules(rule_builder, report),
        tool_version: env!("CARGO_PKG_VERSION"),
    };
    build_sarif_document(input, move |sarif_results| {
        let snippets = &mut SourceSnippetCache::with_root(root);
        append_health_sarif_results(report, root, sarif_results, snippets);
    })
}

/// Add a SARIF result property by resolving each result URI through a caller.
pub fn annotate_sarif_results(
    sarif: &mut serde_json::Value,
    property: &str,
    mut value_for_uri: impl FnMut(&str) -> String,
) {
    if let Some(runs) = sarif
        .get_mut("runs")
        .and_then(serde_json::Value::as_array_mut)
    {
        for run in runs {
            if let Some(results) = run
                .get_mut("results")
                .and_then(serde_json::Value::as_array_mut)
            {
                for result in results {
                    let uri = result
                        .pointer("/locations/0/physicalLocation/artifactLocation/uri")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let value = value_for_uri(uri);
                    set_sarif_result_property(result, property, value);
                }
            }
        }
    }
}

fn set_sarif_result_property(
    result: &mut serde_json::Value,
    key: &str,
    value: impl Into<serde_json::Value>,
) {
    let Some(result) = result.as_object_mut() else {
        return;
    };
    let props = result
        .entry("properties")
        .or_insert_with(|| serde_json::json!({}));
    let Some(props) = props.as_object_mut() else {
        return;
    };
    props.insert(key.to_string(), value.into());
}

fn append_health_sarif_results(
    report: &HealthReport,
    root: &Path,
    sarif_results: &mut SarifResultSink<'_>,
    snippets: &mut SourceSnippetCache,
) {
    append_complexity_sarif_results(sarif_results, report, root, snippets);
    for finding in &report.threshold_findings {
        let message = finding.description();
        let uri = relative_uri(&finding.path, root);
        let mut result = SarifFindingInput::new(
            fallow_types::rules::Rule::InvalidThresholdOverride.report_id(),
            if finding.blocks() { "error" } else { "warning" },
            &message,
            &uri,
            Some((finding.line, 1)),
            snippets.line_text(&finding.path, finding.line),
        );
        if let Some(introduced) = finding.introduced {
            result.set_property("introduced", introduced);
        }
        sarif_results.push(result);
    }

    if let Some(ref production) = report.runtime_coverage {
        append_runtime_coverage_sarif_results(sarif_results, production, root, snippets);
    }
    if let Some(ref intelligence) = report.coverage_intelligence {
        append_coverage_intelligence_sarif_results(sarif_results, intelligence, root, snippets);
    }

    append_refactoring_target_sarif_results(sarif_results, report, root);
    append_shallow_directory_sarif_results(sarif_results, report);
    append_coverage_gap_sarif_results(sarif_results, report, root, snippets);
    append_styling_sarif_results(sarif_results, report, root);
}

/// SARIF results for the styling-domain findings (css-token-drift, ...). Uses the
/// finding's kebab `code` as the SARIF rule id via the shared finding_meta contract,
/// so every styling family surfaces uniformly. Advisory (`warning` level).
fn append_styling_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &HealthReport,
    root: &Path,
) {
    for finding in &report.styling_findings {
        let uri = relative_uri(std::path::Path::new(&finding.path), root);
        let message = format!(
            "[{}] {}: `{}`",
            finding.code, finding.sub_kind, finding.value
        );
        sarif_results.push(sarif_result(
            &format!("fallow/{}", finding.code),
            styling_sarif_level(finding.effective_severity),
            &message,
            &uri,
            Some((finding.line, 1)),
        ));
    }
}

fn health_styling_sarif_rules(
    rule_builder: &SarifRuleBuilder<'_>,
    report: &HealthReport,
) -> Vec<serde_json::Value> {
    vec![
        rule_builder(
            "fallow/css-token-drift",
            "CSS / CSS-in-JS design-token drift (a hardcoded value where a token exists)",
            styling_rule_default_level(report, "css-token-drift"),
        ),
        rule_builder(
            "fallow/css-duplicate-block",
            "CSS / CSS-in-JS duplicate declaration block",
            styling_rule_default_level(report, "css-duplicate-block"),
        ),
        rule_builder(
            "fallow/css-selector-complexity",
            "CSS selector complexity, deep nesting, or important density",
            styling_rule_default_level(report, "css-selector-complexity"),
        ),
        rule_builder(
            "fallow/css-dead-surface",
            "CSS / CSS-in-JS dead styling surface",
            styling_rule_default_level(report, "css-dead-surface"),
        ),
        rule_builder(
            "fallow/css-broken-reference",
            "CSS / CSS-in-JS reference resolves to no known styling definition",
            styling_rule_default_level(report, "css-broken-reference"),
        ),
    ]
}

fn health_sarif_rules(
    rule_builder: &SarifRuleBuilder<'_>,
    report: &HealthReport,
) -> Vec<serde_json::Value> {
    let mut rules = health_complexity_sarif_rules(rule_builder);
    if !report.threshold_findings.is_empty() {
        let blocking = report
            .threshold_findings
            .iter()
            .any(crate::InvalidThresholdOverrideFinding::blocks);
        rules.push(rule_builder(
            fallow_types::rules::Rule::InvalidThresholdOverride.report_id(),
            "Invalid threshold override",
            if blocking { "error" } else { "warning" },
        ));
    }
    rules.extend(health_runtime_sarif_rules(rule_builder));
    rules.extend(health_coverage_intelligence_sarif_rules(rule_builder));
    rules.extend(health_styling_sarif_rules(rule_builder, report));
    rules
}

fn styling_rule_default_level(report: &HealthReport, code: &str) -> &'static str {
    if report.styling_findings.iter().any(|finding| {
        finding.code == code && finding.effective_severity == StylingFindingSeverity::Error
    }) {
        "error"
    } else {
        "warning"
    }
}

const fn styling_sarif_level(severity: StylingFindingSeverity) -> &'static str {
    match severity {
        StylingFindingSeverity::Error => "error",
        StylingFindingSeverity::Warn => "warning",
    }
}

fn health_complexity_sarif_rules(rule_builder: &SarifRuleBuilder<'_>) -> Vec<serde_json::Value> {
    vec![
        rule_builder(
            "fallow/high-cyclomatic-complexity",
            "Function has high cyclomatic complexity",
            "note",
        ),
        rule_builder(
            "fallow/high-cognitive-complexity",
            "Function has high cognitive complexity",
            "note",
        ),
        rule_builder(
            "fallow/high-crap-score",
            "Function has a high CRAP score (high complexity combined with low coverage)",
            "warning",
        ),
        rule_builder(
            "fallow/long-file",
            "File has more lines than the file-length threshold",
            "note",
        ),
        rule_builder(
            "fallow/refactoring-target",
            "File identified as a high-priority refactoring candidate",
            "warning",
        ),
        rule_builder(
            "fallow/shallow-directory",
            "Directory shows as many interface items as it hides",
            "note",
        ),
    ]
}

fn health_runtime_sarif_rules(rule_builder: &SarifRuleBuilder<'_>) -> Vec<serde_json::Value> {
    vec![
        rule_builder(
            "fallow/untested-file",
            "Runtime-reachable file has no test dependency path",
            "warning",
        ),
        rule_builder(
            "fallow/untested-export",
            "Runtime-reachable export has no test dependency path",
            "warning",
        ),
        rule_builder(
            "fallow/runtime-safe-to-delete",
            "Function is statically unused and was never invoked in production",
            "warning",
        ),
        rule_builder(
            "fallow/runtime-review-required",
            "Function is statically used but was never invoked in production",
            "warning",
        ),
        rule_builder(
            "fallow/runtime-low-traffic",
            "Function was invoked below the low-traffic threshold relative to total trace count",
            "note",
        ),
        rule_builder(
            "fallow/runtime-coverage-unavailable",
            "Runtime coverage could not be resolved for this function",
            "note",
        ),
        rule_builder(
            "fallow/runtime-coverage",
            "Runtime coverage finding",
            "note",
        ),
    ]
}

fn health_coverage_intelligence_sarif_rules(
    rule_builder: &SarifRuleBuilder<'_>,
) -> Vec<serde_json::Value> {
    vec![
        rule_builder(
            "fallow/coverage-intelligence-risky-change",
            "Changed hot path combines high CRAP and low test coverage",
            "warning",
        ),
        rule_builder(
            "fallow/coverage-intelligence-delete",
            "Static and runtime evidence indicate code can be deleted",
            "warning",
        ),
        rule_builder(
            "fallow/coverage-intelligence-review",
            "Cold reachable uncovered code needs owner review",
            "warning",
        ),
        rule_builder(
            "fallow/coverage-intelligence-refactor",
            "Hot covered code has high CRAP and should be refactored carefully",
            "warning",
        ),
    ]
}

fn append_complexity_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &HealthReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &report.findings {
        let uri = relative_uri(&finding.path, root);
        let (rule_id, message) = health_complexity_sarif_message(finding, report);
        let level = complexity_sarif_level(finding);
        let source_snippet = snippets.line_text(&finding.path, finding.line);
        let mut result = SarifFindingInput::new(
            rule_id,
            level,
            &message,
            &uri,
            Some((finding.line, finding.col + 1)),
            source_snippet,
        );
        set_audit_attribution_properties(&mut result, finding);
        sarif_results.push(result);
    }
}

/// Audit only: put the attribution class, the grown metrics and the gate
/// exemption of a complexity finding in the result property bag. The message
/// and the fingerprints do not change.
fn set_audit_attribution_properties(
    result: &mut SarifFindingInput<'_>,
    finding: &crate::HealthFinding,
) {
    if finding.attribution.is_none() && finding.gate_exemption.is_none() {
        return;
    }
    if let Some(attribution) = finding.attribution {
        result.set_property(
            "attribution",
            serde_json::to_value(attribution).unwrap_or(serde_json::Value::Null),
        );
    }
    if let Some(exemption) = finding.gate_exemption {
        result.set_property("gate_exemption", exemption.token());
    }
    if let Some(budget) = finding.audit_budget
        && let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(budget)
    {
        for (key, value) in fields {
            result.set_property(&key, value);
        }
    }
    if !finding.worsened_metrics.is_empty() {
        result.set_property(
            "worsened_metrics",
            serde_json::to_value(&finding.worsened_metrics).unwrap_or(serde_json::Value::Null),
        );
    }
}

/// The SARIF level of a complexity finding.
///
/// The gate severity from the `complexity-*` rules sets the level. The band
/// stays in the message. A finding without a gate severity (a saved report
/// from an older version) keeps the band mapping.
const fn complexity_sarif_level(finding: &crate::ComplexityViolation) -> &'static str {
    match finding.effective_severity {
        Some(EffectiveSeverity::Error) => "error",
        Some(EffectiveSeverity::Warn) => "warning",
        None => match finding.severity {
            FindingSeverity::Critical => "error",
            FindingSeverity::High => "warning",
            FindingSeverity::Moderate => "note",
        },
    }
}

/// Build the SARIF rule id and message for a complexity finding.
///
/// Thresholds come from the finding's resolved ceilings, so an override-affected
/// finding is never described against a ceiling it was not evaluated with
/// (issue #2163).
fn health_complexity_sarif_message(
    finding: &crate::ComplexityViolation,
    report: &HealthReport,
) -> (&'static str, String) {
    let thresholds = finding.resolved_thresholds(&report.summary);
    match finding.exceeded {
        ExceededThreshold::Cyclomatic | ExceededThreshold::Both => (
            "fallow/high-cyclomatic-complexity",
            format!(
                "'{}' has cyclomatic complexity {} (threshold: {})",
                finding.name, finding.cyclomatic, thresholds.max_cyclomatic,
            ),
        ),
        ExceededThreshold::Cognitive => (
            "fallow/high-cognitive-complexity",
            format!(
                "'{}' has cognitive complexity {} (threshold: {})",
                finding.name, finding.cognitive, thresholds.max_cognitive,
            ),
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
            (
                "fallow/high-crap-score",
                format!(
                    "'{}' has CRAP score {:.1} (threshold: {:.1}, cyclomatic {}{})",
                    finding.name, crap, thresholds.max_crap, finding.cyclomatic, coverage,
                ),
            )
        }
        ExceededThreshold::FileLines => (
            "fallow/long-file",
            format!(
                "File has {} lines (threshold: {})",
                finding.line_count,
                finding.max_file_lines.unwrap_or_default(),
            ),
        ),
    }
}

fn append_refactoring_target_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &HealthReport,
    root: &Path,
) {
    for target in &report.targets {
        let uri = relative_uri(&target.path, root);
        let message = format!(
            "[{}] {} (priority: {:.1}, efficiency: {:.1}, effort: {}, confidence: {})",
            target.category.label(),
            target.recommendation,
            target.priority,
            target.efficiency,
            target.effort.label(),
            target.confidence.label(),
        );
        sarif_results.push(sarif_result(
            "fallow/refactoring-target",
            "warning",
            &message,
            &uri,
            None,
        ));
    }
}

/// One `note` per shallow directory, on its anchor file. The paths of the
/// section are already relative to the root.
fn append_shallow_directory_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &HealthReport,
) {
    let Some(ref section) = report.shallow_directories else {
        return;
    };
    for dir in &section.directories {
        let message = format!(
            "{} is shallow: files outside it use {} interface items, and it hides {}",
            normalize_uri(&dir.path.display().to_string()),
            dir.shown_count,
            dir.hidden_count,
        );
        let directory = normalize_uri(&dir.path.display().to_string());
        let uri = encode_sarif_uri(&dir.anchor_file.display().to_string());
        // The fingerprint reads the directory, not the anchor file, so a new
        // first file of the directory keeps the alert identity.
        let fingerprint =
            crate::codeclimate_fingerprint_hash(&["fallow/shallow-directory", &directory]);
        sarif_results.push(SarifFindingInput {
            fingerprint: Some(fingerprint),
            ..sarif_result("fallow/shallow-directory", "note", &message, &uri, None)
        });
    }
}

fn append_coverage_gap_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    report: &HealthReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    let Some(ref gaps) = report.coverage_gaps else {
        return;
    };
    for item in &gaps.files {
        let uri = relative_uri(&item.file.path, root);
        let message = format!(
            "File is runtime-reachable but has no test dependency path ({} value export{})",
            item.file.value_export_count,
            if item.file.value_export_count == 1 {
                ""
            } else {
                "s"
            },
        );
        sarif_results.push(sarif_result(
            "fallow/untested-file",
            "warning",
            &message,
            &uri,
            None,
        ));
    }

    for item in &gaps.exports {
        let uri = relative_uri(&item.export.path, root);
        let message = format!(
            "Export '{}' is runtime-reachable but never referenced by test-reachable modules",
            item.export.export_name
        );
        let source_snippet = snippets.line_text(&item.export.path, item.export.line);
        sarif_results.push(SarifFindingInput::new(
            "fallow/untested-export",
            "warning",
            &message,
            &uri,
            Some((item.export.line, item.export.col + 1)),
            source_snippet,
        ));
    }
}

fn append_runtime_coverage_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    production: &RuntimeCoverageReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &production.findings {
        let uri = relative_uri(&finding.path, root);
        let rule_id = match finding.verdict {
            RuntimeCoverageVerdict::SafeToDelete => "fallow/runtime-safe-to-delete",
            RuntimeCoverageVerdict::ReviewRequired => "fallow/runtime-review-required",
            RuntimeCoverageVerdict::LowTraffic => "fallow/runtime-low-traffic",
            RuntimeCoverageVerdict::CoverageUnavailable => "fallow/runtime-coverage-unavailable",
            RuntimeCoverageVerdict::Active | RuntimeCoverageVerdict::Unknown => {
                "fallow/runtime-coverage"
            }
        };
        let level = match finding.verdict {
            RuntimeCoverageVerdict::SafeToDelete | RuntimeCoverageVerdict::ReviewRequired => {
                "warning"
            }
            _ => "note",
        };
        let invocations_hint = finding.invocations.map_or_else(
            || "untracked".to_owned(),
            |hits| format!("{hits} invocations"),
        );
        let message = format!(
            "'{}' runtime coverage verdict: {} ({})",
            finding.function,
            finding.verdict.human_label(),
            invocations_hint,
        );
        let source_snippet = snippets.line_text(&finding.path, finding.line);
        sarif_results.push(SarifFindingInput::new(
            rule_id,
            level,
            &message,
            &uri,
            Some((finding.line, 1)),
            source_snippet,
        ));
    }
}

fn append_coverage_intelligence_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    intelligence: &CoverageIntelligenceReport,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &intelligence.findings {
        let rule_id = coverage_intelligence_rule_id(finding.recommendation);
        let level = match finding.verdict {
            CoverageIntelligenceVerdict::Clean | CoverageIntelligenceVerdict::Unknown => continue,
            _ => "warning",
        };
        let uri = relative_uri(&finding.path, root);
        let identity = finding.identity.as_deref().unwrap_or("code");
        let signals = finding
            .signals
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!(
            "'{}' coverage intelligence verdict: {} ({}, signals: {})",
            identity, finding.verdict, finding.recommendation, signals,
        );
        let source_snippet = snippets.line_text(&finding.path, finding.line);
        let mut result = SarifFindingInput::new(
            rule_id,
            level,
            &message,
            &uri,
            Some((finding.line, 1)),
            source_snippet,
        );
        result.properties = Some(serde_json::json!({
            "coverage_intelligence_id": &finding.id,
            "verdict": finding.verdict,
            "recommendation": finding.recommendation,
            "confidence": finding.confidence,
            "signals": &finding.signals,
            "related_ids": &finding.related_ids,
        }));
        sarif_results.push(result);
    }
}

fn coverage_intelligence_rule_id(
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

const fn sarif_result<'a>(
    rule_id: &'a str,
    level: &'a str,
    message: &'a str,
    uri: &'a str,
    region: Option<(u32, u32)>,
) -> SarifFindingInput<'a> {
    SarifFindingInput::new(rule_id, level, message, uri, region, None)
}

/// The other instances of a clone group as SARIF `relatedLocations`. The
/// `id` of each entry is the index of the instance in the group.
#[expect(
    clippy::cast_possible_truncation,
    reason = "line and column values are bounded by source size"
)]
fn clone_related_locations(
    group: &CloneGroup,
    own: usize,
    root: &Path,
) -> Vec<SarifRelatedLocation<'static>> {
    group
        .instances
        .iter()
        .enumerate()
        .filter(|(position, _)| *position != own)
        .map(|(position, instance)| {
            let uri = relative_uri(&instance.file, root);
            SarifRelatedLocation {
                id: position,
                message: format!("Copy at {uri}:{}", instance.start_line).into(),
                uri,
                start_line: instance.start_line as u32,
                start_column: Some((instance.start_col + 1) as u32),
            }
        })
        .collect()
}

fn relative_uri(path: &Path, root: &Path) -> String {
    encode_sarif_uri(
        &path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{SarifRuleInput, build_sarif_rule};
    use fallow_types::duplication::{CloneGroup, CloneInstance, DuplicationStats};

    use super::*;

    fn rule(id: &str, short_description: &str, level: &str) -> serde_json::Value {
        build_sarif_rule(SarifRuleInput {
            id,
            short_description,
            level,
            full_description: None,
            help_uri: None,
        })
    }

    #[test]
    fn grouped_duplication_sarif_attaches_group_property() {
        let root = PathBuf::from("/repo");
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 2,
                    end_line: 5,
                    start_col: 0,
                    end_col: 1,
                    fragment: "copy();".to_string(),
                    added: None,
                    token_end: None,
                }],
                token_count: 10,
                line_count: 4,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
            test_harness_profile: None,
        };

        let sarif = build_grouped_duplication_sarif(&report, &root, &rule, |_| "src".to_string());

        assert_eq!(sarif["runs"][0]["results"][0]["properties"]["group"], "src");
        assert_eq!(
            sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
                ["uri"],
            "src/a.ts"
        );
    }

    #[test]
    fn duplication_run_of_a_multi_run_document_has_the_duplication_shape() {
        let root = PathBuf::from("/repo");
        let instance = |file: &str| CloneInstance {
            is_symlink: false,
            file: root.join(file),
            start_line: 2,
            end_line: 5,
            start_col: 0,
            end_col: 1,
            fragment: "copy();".to_string(),
            added: None,
            token_end: None,
        };
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![instance("src/a.ts"), instance("src/b.ts")],
                token_count: 10,
                line_count: 4,
                similarity: None,
                ..Default::default()
            }],
            ..DuplicationReport::default()
        };
        let input = DuplicationSarifInput {
            report: &report,
            root: &root,
            rule_builder: &rule,
            audit: None,
        };

        let mut runs = Vec::new();
        extend_sarif_runs_with_duplication(&mut runs, input, "fallow/test/duplication/");

        let duplication = build_duplication_sarif(&report, &root, &rule);
        let mut expected = duplication["runs"][0].clone();
        expected["automationDetails"] = serde_json::json!({ "id": "fallow/test/duplication/" });
        assert_eq!(runs, vec![expected]);
    }

    fn two_copy_report(root: &std::path::Path) -> DuplicationReport {
        let instance = |file: &str| CloneInstance {
            is_symlink: false,
            file: root.join(file),
            start_line: 2,
            end_line: 5,
            start_col: 0,
            end_col: 1,
            fragment: "copy();".to_string(),
            added: None,
            token_end: None,
        };
        DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![instance("src/a.ts"), instance("src/b.ts")],
                token_count: 10,
                line_count: 4,
                similarity: None,
                ..Default::default()
            }],
            ..DuplicationReport::default()
        }
    }

    fn audit_duplication_run(
        report: &DuplicationReport,
        root: &std::path::Path,
        grades: &[crate::CloneGroupSarifGrade],
    ) -> serde_json::Value {
        let mut runs = Vec::new();
        extend_sarif_runs_with_duplication(
            &mut runs,
            DuplicationSarifInput {
                report,
                root,
                rule_builder: &rule,
                audit: Some(grades),
            },
            "fallow/test/duplication/",
        );
        runs.remove(0)
    }

    #[test]
    fn audit_grade_sets_levels_and_links_the_other_copies() {
        let root = PathBuf::from("/repo");
        let report = two_copy_report(&root);
        let grades = vec![crate::CloneGroupSarifGrade {
            introduced: Some(true),
            added: vec![Some(false), Some(true)],
            levels: vec!["note", "error"],
        }];
        let run = audit_duplication_run(&report, &root, &grades);
        let results = &run["results"];
        assert_eq!(results[0]["level"], "note");
        assert_eq!(results[1]["level"], "error");
        assert_eq!(results[1]["properties"]["added"], true);
        assert_eq!(results[1]["properties"]["introduced"], true);
        assert_eq!(
            results[1]["relatedLocations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "src/a.ts"
        );
        assert_eq!(results[1]["relatedLocations"][0]["id"], 0);
    }

    #[test]
    fn audit_grades_of_another_report_are_ignored() {
        let root = PathBuf::from("/repo");
        let report = two_copy_report(&root);
        let grade = crate::CloneGroupSarifGrade {
            introduced: Some(true),
            added: vec![Some(false), Some(true)],
            levels: vec!["note", "error"],
        };
        let run = audit_duplication_run(&report, &root, &[grade.clone(), grade]);
        for index in 0..2 {
            let result = &run["results"][index];
            assert_eq!(result["level"], "warning", "result: {result}");
            assert!(result.get("relatedLocations").is_none(), "result: {result}");
        }
    }

    #[test]
    fn duplication_run_is_skipped_without_clone_groups() {
        let root = PathBuf::from("/repo");
        let report = DuplicationReport::default();
        let mut runs = Vec::new();
        extend_sarif_runs_with_duplication(
            &mut runs,
            DuplicationSarifInput {
                report: &report,
                root: &root,
                rule_builder: &rule,
                audit: None,
            },
            "fallow/test/duplication/",
        );
        assert!(runs.is_empty());
    }

    fn sarif_message_violation(
        exceeded: ExceededThreshold,
        effective: Option<crate::HealthEffectiveThresholds>,
    ) -> crate::ComplexityViolation {
        crate::ComplexityViolation {
            path: PathBuf::from("src/Widget.svelte"),
            name: "<template>".to_string(),
            line: 5,
            col: 0,
            cyclomatic: 25,
            standard_cyclomatic: None,
            cognitive: 21,
            line_count: 13,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            react_hook_profile: None,
            exceeded,
            severity: crate::FindingSeverity::High,
            effective_severity: None,
            crap: Some(90.0),
            mutation: None,
            coverage_pct: None,
            coverage_tier: None,
            coverage_source: None,
            inherited_from: None,
            component_rollup: None,
            contributions: Vec::new(),
            effective_thresholds: effective,
            threshold_source: effective.map(|_| crate::ThresholdSource::Override),
            override_comment_line: None,
            max_file_lines: None,
        }
    }

    #[test]
    fn sarif_message_uses_the_override_ceiling_not_the_global_one() {
        let report = HealthReport::default();
        let overridden = crate::HealthEffectiveThresholds {
            max_cyclomatic: 500,
            max_cognitive: 500,
            max_crap: 500.0,
            max_unit_size: 60,
        };

        let (global_rule, global_message) = health_complexity_sarif_message(
            &sarif_message_violation(ExceededThreshold::Cyclomatic, None),
            &report,
        );
        assert_eq!(global_rule, "fallow/high-cyclomatic-complexity");
        assert!(
            global_message.contains(&format!(
                "threshold: {}",
                report.summary.max_cyclomatic_threshold
            )),
            "{global_message}"
        );

        let (_, override_message) = health_complexity_sarif_message(
            &sarif_message_violation(ExceededThreshold::Cyclomatic, Some(overridden)),
            &report,
        );
        assert!(
            override_message.contains("threshold: 500"),
            "an override-affected finding must not be described against the global ceiling: {override_message}"
        );

        let (crap_rule, crap_message) = health_complexity_sarif_message(
            &sarif_message_violation(ExceededThreshold::Crap, Some(overridden)),
            &report,
        );
        assert_eq!(crap_rule, "fallow/high-crap-score");
        assert!(crap_message.contains("threshold: 500.0"), "{crap_message}");
    }

    #[test]
    fn sarif_crap_message_marks_estimated_coverage() {
        let report = HealthReport::default();
        let mut finding = sarif_message_violation(ExceededThreshold::Crap, None);
        finding.coverage_source = Some(crate::CoverageSource::Estimated);
        let (_, estimated) = health_complexity_sarif_message(&finding, &report);
        assert!(
            estimated.ends_with("cyclomatic 25, estimated coverage)"),
            "{estimated}"
        );

        finding.coverage_source = Some(crate::CoverageSource::Istanbul);
        finding.coverage_pct = Some(40.0);
        let (_, measured) = health_complexity_sarif_message(&finding, &report);
        assert!(
            measured.ends_with("cyclomatic 25, coverage 40%)"),
            "{measured}"
        );
    }

    fn shallow_report(anchor: &str) -> HealthReport {
        HealthReport {
            shallow_directories: Some(crate::ShallowDirectoriesReport {
                min_interface: 8,
                total: 1,
                directories: vec![crate::ShallowDirectoryFinding {
                    path: PathBuf::from("src/utils"),
                    anchor_file: PathBuf::from(anchor),
                    shown_count: 9,
                    shown_files: 2,
                    hidden_count: 1,
                    items: Vec::new(),
                    more_items: 0,
                    actions: Vec::new(),
                }],
            }),
            ..HealthReport::default()
        }
    }

    #[test]
    fn a_new_anchor_file_keeps_the_shallow_directory_fingerprint() {
        let fingerprint = |anchor: &str| {
            let sarif = build_health_sarif(&shallow_report(anchor), Path::new("/project"), &rule);
            let results = &sarif["runs"][0]["results"];
            assert_eq!(
                results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
                anchor
            );
            results[0]["partialFingerprints"][crate::SARIF_FINGERPRINT_KEY].clone()
        };
        assert_eq!(fingerprint("src/utils/a.ts"), fingerprint("src/utils/0.ts"));
    }
}
