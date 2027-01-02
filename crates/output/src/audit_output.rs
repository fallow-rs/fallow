//! Shared audit JSON payload contracts for programmatic consumers.

use crate::{AuditCommand, CodeClimateFinding, codeclimate_findings_to_value};
use fallow_config::{AuditGate, AuditWorsened};
use fallow_types::envelope::{ElapsedMs, SchemaVersion, ToolVersion};
use fallow_types::output::NextStep;
use fallow_types::workspace::{
    WorkspaceDiagnostic, merge_workspace_diagnostics, whole_run_diagnostics,
};
use serde::Serialize;
use std::path::Path;

/// Verdict for the audit command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditVerdict {
    /// No findings in changed files.
    Pass,
    /// Findings found, but all are warn-severity.
    Warn,
    /// Error-severity findings found in changed files.
    Fail,
}

/// Per-category summary counts for the audit result.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct AuditSummary {
    /// Total dead-code findings reported for the changed files.
    pub dead_code_findings: usize,
    /// Whether any reported dead-code finding has error severity.
    pub dead_code_has_errors: bool,
    /// True when the audit selection skips the dead-code sub-analysis: by
    /// `--only-analyses`, `--skip-analyses`, `audit.deadCode = false` or `AuditOptions`. The
    /// dead-code counts are then 0 and do not mean a clean result. A skip
    /// sets this field also when `changed_files_count` is 0. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dead_code_skipped: bool,
    /// True when the audit selection skips the health sub-analysis: by
    /// `--only-analyses`, `--skip-analyses`, `audit.health = false` or `AuditOptions`. The
    /// complexity and styling counts are then 0 and do not mean a clean
    /// result. A skip sets this field also when `changed_files_count` is 0.
    /// Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub complexity_skipped: bool,
    /// True when the audit selection skips the duplication sub-analysis: by
    /// `--only-analyses`, `--skip-analyses`, `audit.duplication = false` or `AuditOptions`. The
    /// config key `duplication.enabled = false` also skips it, unless
    /// `audit.duplication`, a flag or an option selects it. The clone-group counts
    /// are then 0 and do not mean a clean result. A skip sets this field also
    /// when `changed_files_count` is 0. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub duplication_skipped: bool,
    /// Total complexity findings reported for the changed files.
    pub complexity_findings: usize,
    /// Highest cyclomatic complexity among the findings; `None` when there
    /// are no complexity findings.
    pub max_cyclomatic: Option<u16>,
    /// Clone groups touching the changed files.
    pub duplication_clone_groups: usize,
    /// Invalid suppression markers in changed files.
    pub invalid_suppression_marker_findings: usize,
    /// Invalid threshold overrides in changed files.
    pub invalid_threshold_override_findings: usize,
}

/// New-vs-inherited finding counts for audit.
#[derive(Debug, Default, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditAttribution {
    /// Configured gate: `new-only` fails only on introduced findings,
    /// `all` also fails on inherited ones.
    pub gate: AuditGate,
    /// How a worsened complexity finding affects the verdict under the
    /// `new-only` gate. `warn` gives at least a `warn` verdict. `error` counts
    /// the finding like an introduced finding.
    #[serde(default)]
    pub worsened: AuditWorsened,
    /// Dead-code findings absent from the base snapshot.
    pub dead_code_introduced: usize,
    /// Dead-code findings already present in the base snapshot.
    pub dead_code_inherited: usize,
    /// Complexity findings absent from the base snapshot.
    pub complexity_introduced: usize,
    /// Complexity findings already present in the base snapshot.
    pub complexity_inherited: usize,
    /// Complexity findings whose `attribution` is `worsened`. These findings
    /// are in the base snapshot, and a measured value is higher now. They are
    /// also counted in `complexity_inherited`.
    #[serde(default)]
    pub complexity_worsened: usize,
    /// How to enable the saved budget when error mode used the change base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worsened_diagnostic: Option<&'static str>,
    /// Clone regions that fail the new-only gate: a member clone group has a
    /// copy that the base snapshot does not have. Overlapping clone groups
    /// are one region.
    pub duplication_introduced: usize,
    /// Clone regions that do not fail the new-only gate, also the regions
    /// whose copies the change edited.
    pub duplication_inherited: usize,
    /// Invalid suppression markers absent from the base snapshot.
    pub invalid_suppression_marker_introduced: usize,
    /// Invalid suppression markers present in the base snapshot.
    pub invalid_suppression_marker_inherited: usize,
    /// Invalid threshold overrides absent from the base snapshot.
    pub invalid_threshold_override_introduced: usize,
    /// Invalid threshold overrides present in the base snapshot.
    pub invalid_threshold_override_inherited: usize,
}

/// Header fields shared by audit JSON and review-brief subtract sections.
pub struct AuditJsonHeaderInput {
    /// Output schema version of the envelope.
    pub schema_version: SchemaVersion,
    /// Fallow version that produced the output.
    pub version: ToolVersion,
    /// Overall audit verdict.
    pub verdict: AuditVerdict,
    /// Number of changed files the audit analyzed.
    pub changed_files_count: u32,
    /// Git revision the audit compared against.
    pub base_ref: String,
    /// Human-readable description of how the base was chosen, such as
    /// `merge-base with origin/main`; omitted from JSON when `None`.
    pub base_description: Option<String>,
    /// Commit SHA of the analyzed head; omitted from JSON when `None`.
    pub head_sha: Option<String>,
    /// Audit wall time in milliseconds.
    pub elapsed_ms: ElapsedMs,
    /// `Some(true)` when the base snapshot was skipped, so no attribution
    /// ran; omitted from JSON when `None`.
    pub base_snapshot_skipped: Option<bool>,
    /// Per-category finding counts.
    pub summary: AuditSummary,
    /// New-vs-inherited counts and the configured gate.
    pub attribution: AuditAttribution,
}

/// Typed audit JSON assembly input.
pub struct AuditJsonOutputInput<DeadCode, Duplication, Complexity> {
    /// Every gate this run evaluated, absent when it evaluated none. The
    /// programmatic route runs no CLI-layer gate and leaves this `None`.
    pub gate_outcomes: Option<crate::GateOutcomes>,
    /// The guardrail facts; `None` omits the member. The programmatic route
    /// runs no guardrail gate and leaves this `None`.
    pub guardrails: Option<crate::GuardrailsReport>,

    /// Envelope header fields.
    pub header: AuditJsonHeaderInput,
    /// Optional explain metadata block.
    pub meta: Option<fallow_types::envelope::Meta>,
    /// Dead-code section payload; `None` omits the section.
    pub dead_code: Option<DeadCode>,
    /// Duplication section payload; `None` omits the section.
    pub duplication: Option<Duplication>,
    /// Complexity (health) section payload; `None` omits the section.
    pub complexity: Option<Complexity>,
    /// Diff-risk findings; an empty report omits the section.
    pub diff_risk: crate::DiffRiskReport,
    /// Facts about the cleared complexity findings; `None` omits the member.
    pub cleared_complexity: Option<crate::ClearedComplexityReport>,
    /// Advisory workspace changes; `None` or an empty report omits the
    /// member.
    pub workspace_changes: Option<crate::WorkspaceChangesReport>,
    /// The complete list of the run; an empty list omits the root member. The
    /// list of the dead-code section is not in the report. See
    /// [`audit_root_diagnostics`].
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Suggested follow-up commands for the consumer.
    pub next_steps: Vec<NextStep>,
    /// Each analysis that the audit leaves out, with the reason.
    pub skipped: Vec<crate::SkippedAnalysis>,
}

/// The run notices among the workspace diagnostics of the audit sections,
/// once each.
pub fn audit_run_notices<'a>(
    sections: impl IntoIterator<Item = &'a [WorkspaceDiagnostic]>,
) -> Vec<WorkspaceDiagnostic> {
    sections
        .into_iter()
        .map(|diagnostics| {
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.kind.is_run_notice())
                .cloned()
                .collect()
        })
        .fold(Vec::new(), merge_workspace_diagnostics)
}

/// The workspace diagnostics of each audit section; `None` for an analysis that
/// did not run.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuditSectionDiagnostics<'a> {
    /// The diagnostics of the dead-code analysis.
    pub dead_code: Option<&'a [WorkspaceDiagnostic]>,
    /// The diagnostics of the duplication analysis.
    pub duplication: Option<&'a [WorkspaceDiagnostic]>,
    /// The duplication analysis took its file list from the dead-code analysis.
    /// Its own list then has no entry for a file walk.
    pub duplication_reuses_files: bool,
    /// The diagnostics of the health analysis.
    pub health: Option<&'a [WorkspaceDiagnostic]>,
}

impl<'a> AuditSectionDiagnostics<'a> {
    /// The list of each analysis that ran, in the order of the sections.
    pub fn ran(self) -> impl Iterator<Item = &'a [WorkspaceDiagnostic]> {
        [self.dead_code, self.duplication, self.health]
            .into_iter()
            .flatten()
    }

    /// The list of each analysis that has its own file list.
    fn walked(self) -> impl Iterator<Item = &'a [WorkspaceDiagnostic]> {
        Self {
            duplication: self.duplication.filter(|_| !self.duplication_reuses_files),
            ..self
        }
        .ran()
    }
}

/// The root `workspace_diagnostics` of the audit report: the complete list of
/// the run (issue #7028).
///
/// The root has `no-source-files-analyzed` only when each analysis that ran has
/// it, see [`whole_run_diagnostics`].
///
/// Two diagnostics are the same when the kind with its payload and the path are
/// equal, as in [`merge_workspace_diagnostics`]. The run notices come first. The
/// other entries are sorted by path, kind and message, so their order does not
/// depend on the selected analyses.
pub fn audit_root_diagnostics(
    sections: AuditSectionDiagnostics<'_>,
    root: &Path,
) -> Vec<WorkspaceDiagnostic> {
    let mut at_root = whole_run_diagnostics(sections.walked());
    let (mut diagnostics, mut others): (Vec<_>, Vec<_>) = sections
        .ran()
        .map(|section| {
            section
                .iter()
                .filter(|diagnostic| at_root(diagnostic))
                .map(|diagnostic| diagnostic.clone().into_root_relative(root))
                .collect()
        })
        .fold(Vec::new(), merge_workspace_diagnostics)
        .into_iter()
        .partition(|diagnostic| diagnostic.kind.is_run_notice());
    others.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.kind.id().cmp(right.kind.id()))
            .then_with(|| left.message.cmp(&right.message))
    });
    diagnostics.append(&mut others);
    diagnostics
}

/// Sub-analyses selected for an `audit` SARIF document.
///
/// When a selected sub-analysis has no section or produces no run,
/// [`build_audit_sarif`] adds a zero-result run for its category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuditSarifSelectedRuns {
    /// Dead-code (or architecture) sub-analysis is selected.
    pub dead_code: bool,
    /// Duplication sub-analysis is selected.
    pub duplication: bool,
    /// Health (complexity) sub-analysis is selected.
    pub health: bool,
}

impl AuditSarifSelectedRuns {
    /// Derive selected sub-analyses from an [`AuditSummary`].
    #[must_use]
    pub const fn from_summary(summary: &AuditSummary) -> Self {
        Self {
            dead_code: !summary.dead_code_skipped,
            duplication: !summary.duplication_skipped,
            health: !summary.complexity_skipped,
        }
    }
}

/// Typed audit SARIF assembly input.
#[derive(Clone, Copy)]
pub struct AuditSarifOutputInput<'a> {
    /// Prebuilt dead-code SARIF document whose runs are merged in.
    pub dead_code: Option<&'a serde_json::Value>,
    /// Duplication input of the dedicated SARIF run; falls back to an empty
    /// run when selected and the report has no findings.
    pub duplication: Option<crate::DuplicationSarifInput<'a>>,
    /// Prebuilt health SARIF document whose runs are merged in.
    pub health: Option<&'a serde_json::Value>,
    /// Diff-risk findings, converted into a dedicated SARIF run; skipped when
    /// empty.
    pub diff_risk: Option<&'a crate::DiffRiskReport>,
    /// Sub-analyses selected for this audit run.
    pub selected_runs: AuditSarifSelectedRuns,
}

/// Typed audit CodeClimate assembly input.
pub struct AuditCodeClimateOutputInput {
    /// Dead-code findings, emitted first in the combined array.
    pub dead_code: Vec<CodeClimateFinding>,
    /// Duplication findings, emitted after dead code.
    pub duplication: Vec<CodeClimateFinding>,
    /// Health findings, emitted after duplication.
    pub health: Vec<CodeClimateFinding>,
    /// Diff-risk findings, emitted last.
    pub diff_risk: Vec<CodeClimateFinding>,
}

#[derive(Serialize)]
struct AuditHeaderOutput {
    schema_version: SchemaVersion,
    version: ToolVersion,
    command: AuditCommand,
    verdict: AuditVerdict,
    changed_files_count: u32,
    base_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head_sha: Option<String>,
    elapsed_ms: ElapsedMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_snapshot_skipped: Option<bool>,
    summary: AuditSummary,
    attribution: AuditAttribution,
}

fn audit_header_output(input: AuditJsonHeaderInput) -> AuditHeaderOutput {
    AuditHeaderOutput {
        schema_version: input.schema_version,
        version: input.version,
        command: AuditCommand::Audit,
        verdict: input.verdict,
        changed_files_count: input.changed_files_count,
        base_ref: input.base_ref,
        base_description: input.base_description,
        head_sha: input.head_sha,
        elapsed_ms: input.elapsed_ms,
        base_snapshot_skipped: input.base_snapshot_skipped,
        summary: input.summary,
        attribution: input.attribution,
    }
}

/// Build the audit header JSON object used by review brief output.
///
/// # Errors
///
/// Returns a serde error if one of the typed header fields cannot be converted
/// to JSON.
pub fn build_audit_header_json(
    input: AuditJsonHeaderInput,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(audit_header_output(input))
}

/// Build the audit header as an object map for composed output contracts such
/// as review briefs.
///
/// # Errors
///
/// Returns a serde error if one of the typed header fields cannot be converted
/// to JSON, or if the typed header unexpectedly does not serialize to an
/// object.
pub fn build_audit_header_map(
    input: AuditJsonHeaderInput,
) -> Result<serde_json::Map<String, serde_json::Value>, serde_json::Error> {
    match build_audit_header_json(input)? {
        serde_json::Value::Object(header) => Ok(header),
        _ => unreachable!("AuditHeaderOutput serializes to an object"),
    }
}

/// Build the typed audit metadata carried by a review brief envelope.
#[must_use]
pub fn build_review_brief_header(
    input: AuditJsonHeaderInput,
) -> crate::ReviewBriefHeader<AuditVerdict, AuditSummary, AuditAttribution> {
    crate::ReviewBriefHeader {
        version: input.version,
        verdict: input.verdict,
        changed_files_count: input.changed_files_count,
        base_ref: input.base_ref,
        base_description: input.base_description,
        head_sha: input.head_sha,
        elapsed_ms: input.elapsed_ms,
        base_snapshot_skipped: input.base_snapshot_skipped,
        summary: input.summary,
        attribution: input.attribution,
    }
}

/// Serialize a typed audit JSON output envelope.
///
/// # Errors
///
/// Returns a serde error if the envelope or one of its nested payload sections
/// cannot be converted to JSON.
pub fn serialize_audit_json<DeadCode, Duplication, Complexity>(
    input: AuditJsonOutputInput<DeadCode, Duplication, Complexity>,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error>
where
    DeadCode: Serialize,
    Duplication: Serialize,
    Complexity: Serialize,
{
    audit_render_model(input, analysis_run_id).map(crate::wire::into_report)
}

/// Build the input for live renderers before the final JSON projection.
///
/// # Errors
/// Returns an error if the model cannot serialize.
pub fn audit_render_model<DeadCode, Duplication, Complexity>(
    input: AuditJsonOutputInput<DeadCode, Duplication, Complexity>,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error>
where
    DeadCode: Serialize,
    Duplication: Serialize,
    Complexity: Serialize,
{
    let header = audit_header_output(input.header);
    let duplication = input
        .duplication
        .map(serde_json::to_value)
        .transpose()?
        .map(|mut section| {
            crate::insert_section_schema_version(&mut section, crate::DUPLICATION_SCHEMA_VERSION);
            section
        });
    let complexity = input
        .complexity
        .map(serde_json::to_value)
        .transpose()?
        .map(|mut section| {
            crate::insert_section_schema_version(&mut section, crate::HEALTH_SCHEMA_VERSION);
            section
        });
    let output = crate::AuditOutput {
        schema_version: header.schema_version,
        version: header.version,
        command: header.command,
        verdict: header.verdict,
        changed_files_count: header.changed_files_count,
        base_ref: header.base_ref,
        base_description: header.base_description,
        head_sha: header.head_sha,
        elapsed_ms: header.elapsed_ms,
        base_snapshot_skipped: header.base_snapshot_skipped,
        summary: header.summary,
        attribution: header.attribution,
        gate_outcomes: input.gate_outcomes,
        guardrails: input.guardrails,
        meta: input.meta,
        dead_code: input.dead_code,
        duplication,
        complexity,
        policy_changes: (!input.diff_risk.policy_changes.is_empty())
            .then(|| input.diff_risk.policy_changes.clone()),
        diff_risk: input.diff_risk.has_content().then_some(input.diff_risk),
        cleared_complexity: input.cleared_complexity,
        workspace_changes: input.workspace_changes.filter(|report| !report.is_empty()),
        workspace_diagnostics: input.workspace_diagnostics,
        next_steps: input.next_steps,
        skipped: input.skipped,
    };
    let mut value = crate::serialize_audit_json_output(output, analysis_run_id)?;
    // The final projection moves the list of a section to the root. That would
    // state `no-source-files-analyzed` for a run in which only the dead-code
    // analysis had no source file.
    if let Some(section) = value
        .get_mut("dead_code")
        .and_then(serde_json::Value::as_object_mut)
    {
        section.shift_remove("workspace_diagnostics");
    }
    attach_audit_wire_attribution(&mut value);
    Ok(value)
}

/// Attach every wire-only audit attribution derivation in one pass: styling
/// counts and the duplication demotion counter.
///
/// The single entry point for audit-family envelopes (audit JSON and the
/// review brief), so a future envelope cannot wire one derivation and miss
/// the other.
pub fn attach_audit_wire_attribution(value: &mut serde_json::Value) {
    attach_audit_styling_attribution(value);
    attach_audit_duplication_demotion_attribution(value);
    attach_audit_diff_risk_attribution(value);
}

/// Add `attribution.diff_risk_introduced`, the number of serialized
/// `diff_risk.findings[]` entries.
///
/// Every diff-risk finding is introduced by construction: the rules compare
/// the base and head text of the change. Always inserted when an
/// `attribution` object is present: an integer, `0` when the section is
/// absent. Wire-only, like the styling counts.
pub fn attach_audit_diff_risk_attribution(value: &mut serde_json::Value) {
    let introduced = value
        .get("diff_risk")
        .and_then(|section| section.get("findings"))
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    if let Some(attribution) = value
        .get_mut("attribution")
        .and_then(serde_json::Value::as_object_mut)
    {
        attribution.insert(
            "diff_risk_introduced".to_string(),
            serde_json::json!(introduced),
        );
    }
}

/// Add `attribution.duplication_demoted`, derived from serialized clone
/// regions.
///
/// Counts `duplication.clone_regions[]` entries carrying a `demotion_reason`
/// (set by the new-only gate when it demotes an introduced region to
/// inherited, issue #2220). Without `clone_regions`, it counts the
/// `duplication.clone_groups[]` entries. Always inserted when an `attribution` object is
/// present: an integer, `0` when the duplication section is absent. Wire-only,
/// mirroring [`attach_audit_styling_attribution`], so the public Rust
/// attribution struct stays source-compatible.
pub fn attach_audit_duplication_demotion_attribution(value: &mut serde_json::Value) {
    let duplication = value.get("duplication");
    let demoted = duplication
        .and_then(|duplication| {
            duplication
                .get("clone_regions")
                .or_else(|| duplication.get("clone_groups"))
        })
        .and_then(serde_json::Value::as_array)
        .map_or(0, |items| {
            items
                .iter()
                .filter(|item| item.get("demotion_reason").is_some())
                .count()
        });
    if let Some(attribution) = value
        .get_mut("attribution")
        .and_then(serde_json::Value::as_object_mut)
    {
        attribution.insert(
            "duplication_demoted".to_string(),
            serde_json::json!(demoted),
        );
    }
}

/// Add styling attribution totals derived from annotated styling findings.
///
/// This keeps the public Rust attribution and finding structs source-compatible
/// while extending audit-family JSON envelopes with the wire-only fields.
pub fn attach_audit_styling_attribution(value: &mut serde_json::Value) {
    let findings = value
        .get("complexity")
        .and_then(|complexity| complexity.get("styling_findings"))
        .and_then(serde_json::Value::as_array);
    let styling_introduced = findings.map_or(0, |items| {
        items
            .iter()
            .filter(|item| {
                item.get("introduced").and_then(serde_json::Value::as_bool) == Some(true)
            })
            .count()
    });
    let styling_inherited = findings.map_or(0, |items| {
        items
            .iter()
            .filter(|item| {
                item.get("introduced").and_then(serde_json::Value::as_bool) == Some(false)
            })
            .count()
    });
    if let Some(attribution) = value
        .get_mut("attribution")
        .and_then(serde_json::Value::as_object_mut)
    {
        attribution.insert(
            "styling_introduced".to_string(),
            serde_json::json!(styling_introduced),
        );
        attribution.insert(
            "styling_inherited".to_string(),
            serde_json::json!(styling_inherited),
        );
    }
}

/// Build the combined SARIF document for `fallow audit`.
#[must_use]
pub fn build_audit_sarif(input: AuditSarifOutputInput<'_>) -> serde_json::Value {
    let mut all_runs = Vec::new();

    let dead_code_before = all_runs.len();
    if let Some(sarif) = input.dead_code {
        crate::extend_sarif_runs_with_category(
            &mut all_runs,
            sarif,
            crate::SARIF_CATEGORY_AUDIT_DEAD_CODE,
        );
    }
    if all_runs.len() == dead_code_before && input.selected_runs.dead_code {
        all_runs.push(build_empty_audit_sarif_run(
            crate::SARIF_CATEGORY_AUDIT_DEAD_CODE,
        ));
    }

    let duplication_before = all_runs.len();
    if let Some(duplication) = input.duplication {
        crate::extend_sarif_runs_with_duplication(
            &mut all_runs,
            duplication,
            crate::SARIF_CATEGORY_AUDIT_DUPLICATION,
        );
    }
    if all_runs.len() == duplication_before && input.selected_runs.duplication {
        all_runs.push(build_empty_audit_sarif_run(
            crate::SARIF_CATEGORY_AUDIT_DUPLICATION,
        ));
    }

    let health_before = all_runs.len();
    if let Some(sarif) = input.health {
        crate::extend_sarif_runs_with_category(
            &mut all_runs,
            sarif,
            crate::SARIF_CATEGORY_AUDIT_HEALTH,
        );
    }
    if all_runs.len() == health_before && input.selected_runs.health {
        all_runs.push(build_empty_audit_sarif_run(
            crate::SARIF_CATEGORY_AUDIT_HEALTH,
        ));
    }

    if let Some(diff_risk) = input.diff_risk
        && !diff_risk.is_empty()
    {
        all_runs.push(build_audit_diff_risk_sarif_run(diff_risk));
    }

    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": all_runs,
    })
}

fn build_empty_audit_sarif_run(category: &str) -> serde_json::Value {
    serde_json::json!({
        "tool": {
            "driver": {
                "name": "fallow",
                "version": env!("CARGO_PKG_VERSION"),
                "informationUri": "https://github.com/fallow-rs/fallow",
                "rules": [],
            }
        },
        "automationDetails": { "id": category },
        "results": [],
    })
}

fn build_audit_diff_risk_sarif_run(report: &crate::DiffRiskReport) -> serde_json::Value {
    let mut rules: Vec<crate::DiffRiskRule> =
        report.findings.iter().map(|finding| finding.rule).collect();
    rules.sort();
    rules.dedup();
    let rule_defs: Vec<serde_json::Value> = rules
        .iter()
        .map(|rule| {
            serde_json::json!({
                "id": rule.sarif_rule_id(),
                "shortDescription": { "text": rule.description() },
                "helpUri": crate::rule_docs_url(&format!("rules/{}", rule.code())),
            })
        })
        .collect();
    let results: Vec<serde_json::Value> = report
        .findings
        .iter()
        .map(|finding| {
            let level = match finding.severity {
                crate::DiffRiskSeverity::Error => "error",
                crate::DiffRiskSeverity::Warn => "warning",
            };
            let mut physical = serde_json::json!({
                "artifactLocation": { "uri": crate::json_paths::encode_sarif_uri(&finding.path) },
            });
            if let Some(line) = finding.line {
                physical["region"] = serde_json::json!({ "startLine": line });
            }
            let mut result = serde_json::json!({
                "ruleId": finding.rule.sarif_rule_id(),
                "level": level,
                "message": { "text": crate::format_diff_risk_description(&finding.message, &finding.evidence) },
                "locations": [{ "physicalLocation": physical }],
            });
            if !finding.related.is_empty() {
                result["relatedLocations"] = finding
                    .related
                    .iter()
                    .map(|location| {
                        serde_json::json!({
                            "physicalLocation": {
                                "artifactLocation": {
                                    "uri": crate::json_paths::encode_sarif_uri(&location.path)
                                },
                                "region": { "startLine": location.line },
                            }
                        })
                    })
                    .collect();
            }
            result
        })
        .collect();
    serde_json::json!({
        "tool": {
            "driver": {
                "name": "fallow",
                "version": env!("CARGO_PKG_VERSION"),
                "informationUri": "https://github.com/fallow-rs/fallow",
                "rules": rule_defs,
            }
        },
        "automationDetails": { "id": crate::SARIF_CATEGORY_AUDIT_DIFF_RISK },
        "results": results,
    })
}

/// Build combined CodeClimate findings for `fallow audit`.
#[must_use]
pub fn build_audit_codeclimate_findings(
    input: AuditCodeClimateOutputInput,
) -> Vec<CodeClimateFinding> {
    let mut all_findings = input.dead_code;
    all_findings.extend(input.duplication);
    all_findings.extend(input.health);
    all_findings.extend(input.diff_risk);
    all_findings
}

/// Build CodeClimate findings for the diff-risk findings of an audit. Finding
/// paths are already root-relative.
#[must_use]
pub fn build_diff_risk_codeclimate(report: &crate::DiffRiskReport) -> Vec<CodeClimateFinding> {
    report
        .findings
        .iter()
        .map(|finding| {
            let check_name = finding.rule.sarif_rule_id();
            let line = finding.line.unwrap_or(1);
            let fingerprint = crate::codeclimate_fingerprint_hash(&[
                &check_name,
                &finding.path,
                &line.to_string(),
                &finding.evidence,
            ]);
            let description =
                crate::format_diff_risk_description(&finding.message, &finding.evidence);
            let mut cc = crate::build_codeclimate_finding(crate::CodeClimateFindingInput {
                check_name: &check_name,
                description: &description,
                severity: match finding.severity {
                    crate::DiffRiskSeverity::Error => crate::CodeClimateSeverity::Major,
                    crate::DiffRiskSeverity::Warn => crate::CodeClimateSeverity::Minor,
                },
                category: "Bug Risk",
                path: &finding.path,
                begin_line: finding.line,
                fingerprint: &fingerprint,
            });
            cc.diff_risk_config_locked =
                finding.rule == crate::DiffRiskRule::WeakenedTest && finding.actions.is_empty();
            cc
        })
        .collect()
}

/// Build the combined CodeClimate JSON array for `fallow audit`.
#[must_use]
pub fn build_audit_codeclimate(input: AuditCodeClimateOutputInput) -> serde_json::Value {
    codeclimate_findings_to_value(&build_audit_codeclimate_findings(input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::duplication::DuplicationReport;

    fn header_input() -> AuditJsonHeaderInput {
        AuditJsonHeaderInput {
            schema_version: SchemaVersion(7),
            version: ToolVersion("0.0.0-test".to_string()),
            verdict: AuditVerdict::Pass,
            changed_files_count: 5,
            base_ref: "abc123".to_string(),
            base_description: Some("merge-base with origin/main".to_string()),
            head_sha: Some("def456".to_string()),
            elapsed_ms: ElapsedMs(12),
            base_snapshot_skipped: Some(true),
            summary: AuditSummary {
                dead_code_findings: 0,
                dead_code_has_errors: false,
                dead_code_skipped: false,
                complexity_skipped: false,
                duplication_skipped: false,
                complexity_findings: 0,
                max_cyclomatic: None,
                duplication_clone_groups: 0,
                invalid_suppression_marker_findings: 0,
                invalid_threshold_override_findings: 0,
            },
            attribution: AuditAttribution {
                gate: AuditGate::NewOnly,
                ..AuditAttribution::default()
            },
        }
    }

    #[test]
    fn audit_header_json_uses_typed_contract_fields() {
        let value = build_audit_header_json(header_input()).expect("serialize audit header");

        assert_eq!(value["schema_version"], 7);
        assert_eq!(value["command"], "audit");
        assert_eq!(value["base_description"], "merge-base with origin/main");
        assert_eq!(value["head_sha"], "def456");
        assert_eq!(value["base_snapshot_skipped"], true);
    }

    #[test]
    fn audit_header_map_uses_typed_contract_fields() {
        let header = build_audit_header_map(header_input()).expect("serialize audit header");

        assert_eq!(header["schema_version"], 7);
        assert_eq!(header["command"], "audit");
        assert_eq!(header["base_description"], "merge-base with origin/main");
    }

    #[test]
    fn audit_json_serializer_applies_root_kind_and_sections() {
        let value = audit_render_model(
            AuditJsonOutputInput {
                gate_outcomes: None,
                guardrails: None,
                header: header_input(),
                meta: None,
                dead_code: Some(serde_json::json!({"total_findings": 0})),
                duplication: None::<serde_json::Value>,
                complexity: None::<serde_json::Value>,
                diff_risk: crate::DiffRiskReport::default(),
                cleared_complexity: None,
                workspace_changes: None,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                skipped: Vec::new(),
            },
            Some("run-1"),
        )
        .expect("serialize audit output");

        assert_eq!(value["kind"], "audit");
        assert_eq!(value["dead_code"]["total_findings"], 0);
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-1");
    }

    #[test]
    fn audit_json_sections_carry_their_own_schema_version() {
        let value = audit_render_model(
            AuditJsonOutputInput {
                gate_outcomes: None,
                guardrails: None,
                header: header_input(),
                meta: None,
                dead_code: None::<serde_json::Value>,
                duplication: Some(serde_json::json!({"clone_groups": []})),
                complexity: Some(serde_json::json!({"findings": []})),
                diff_risk: crate::DiffRiskReport::default(),
                cleared_complexity: None,
                workspace_changes: None,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                skipped: Vec::new(),
            },
            None,
        )
        .expect("serialize audit output");

        assert_eq!(
            value["duplication"]["schema_version"],
            crate::DUPLICATION_SCHEMA_VERSION
        );
        assert_eq!(
            value["complexity"]["schema_version"],
            crate::HEALTH_SCHEMA_VERSION
        );
        for section in ["duplication", "complexity"] {
            let first_key = value[section]
                .as_object()
                .and_then(|object| object.keys().next())
                .cloned();
            assert_eq!(first_key.as_deref(), Some("schema_version"), "{section}");
        }
    }

    #[test]
    fn audit_sarif_combines_runs_and_duplication_run() {
        let duplication = DuplicationReport {
            clone_groups: vec![fallow_types::duplication::CloneGroup {
                instances: vec![
                    fallow_types::duplication::CloneInstance {
                        is_symlink: false,
                        file: "src/a.ts".into(),
                        start_line: 1,
                        end_line: 12,
                        start_col: 1,
                        end_col: 1,
                        fragment: "duplicated();".to_string(),
                        added: None,
                        token_end: None,
                    },
                    fallow_types::duplication::CloneInstance {
                        is_symlink: false,
                        file: "src/b.ts".into(),
                        start_line: 1,
                        end_line: 12,
                        start_col: 1,
                        end_col: 1,
                        fragment: "duplicated();".to_string(),
                        added: None,
                        token_end: None,
                    },
                ],
                token_count: 40,
                line_count: 12,
                similarity: None,
                ..Default::default()
            }],
            ..DuplicationReport::default()
        };
        let dead_code = serde_json::json!({"runs": [{"automationDetails": {"id": "check"}}]});
        let health = serde_json::json!({"runs": [{"automationDetails": {"id": "health"}}]});

        let rule_builder = |id: &str, short: &str, level: &str| {
            serde_json::json!({
                "id": id,
                "shortDescription": { "text": short },
                "defaultConfiguration": { "level": level },
            })
        };

        let value = build_audit_sarif(AuditSarifOutputInput {
            dead_code: Some(&dead_code),
            duplication: Some(crate::DuplicationSarifInput {
                report: &duplication,
                root: std::path::Path::new(""),
                rule_builder: &rule_builder,
                audit: None,
            }),
            health: Some(&health),
            diff_risk: None,
            selected_runs: AuditSarifSelectedRuns {
                dead_code: true,
                duplication: true,
                health: true,
            },
        });

        assert_eq!(value["version"], "2.1.0");
        assert_eq!(value["runs"].as_array().expect("runs").len(), 3);
        let run = &value["runs"][1];
        assert_eq!(
            run["automationDetails"]["id"],
            crate::SARIF_CATEGORY_AUDIT_DUPLICATION
        );
        assert_eq!(
            run["tool"]["driver"]["rules"][0]["id"],
            "fallow/code-duplication"
        );
        let uris: Vec<&str> = run["results"]
            .as_array()
            .expect("results")
            .iter()
            .map(|result| {
                result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                    .as_str()
                    .expect("each result has a file location")
            })
            .collect();
        assert_eq!(uris, ["src/a.ts", "src/b.ts"]);
    }

    #[test]
    fn audit_sarif_emits_zero_result_runs_for_selected_empty_analyses() {
        let value = build_audit_sarif(AuditSarifOutputInput {
            dead_code: None,
            duplication: None,
            health: None,
            diff_risk: None,
            selected_runs: AuditSarifSelectedRuns {
                dead_code: true,
                duplication: true,
                health: true,
            },
        });

        assert_eq!(value["version"], "2.1.0");
        let runs = value["runs"].as_array().expect("runs");
        let ids: Vec<&str> = runs
            .iter()
            .map(|run| {
                assert_eq!(run["tool"]["driver"]["name"], "fallow");
                assert_eq!(run["tool"]["driver"]["version"], env!("CARGO_PKG_VERSION"));
                assert_eq!(
                    run["tool"]["driver"]["informationUri"],
                    "https://github.com/fallow-rs/fallow"
                );
                assert_eq!(run["tool"]["driver"]["rules"], serde_json::json!([]));
                assert_eq!(run["results"], serde_json::json!([]));
                run["automationDetails"]["id"]
                    .as_str()
                    .expect("automationDetails.id")
            })
            .collect();
        assert_eq!(
            ids,
            [
                crate::SARIF_CATEGORY_AUDIT_DEAD_CODE,
                crate::SARIF_CATEGORY_AUDIT_DUPLICATION,
                crate::SARIF_CATEGORY_AUDIT_HEALTH,
            ]
        );
    }

    #[test]
    fn audit_sarif_emits_zero_result_run_for_clean_selected_duplication_only() {
        let empty_duplication = fallow_types::duplication::DuplicationReport::default();
        let rule_builder = |id: &str, short: &str, level: &str| {
            serde_json::json!({
                "id": id,
                "shortDescription": { "text": short },
                "defaultConfiguration": { "level": level },
            })
        };

        let selected = build_audit_sarif(AuditSarifOutputInput {
            dead_code: None,
            duplication: Some(crate::DuplicationSarifInput {
                report: &empty_duplication,
                root: std::path::Path::new(""),
                rule_builder: &rule_builder,
                audit: None,
            }),
            health: None,
            diff_risk: None,
            selected_runs: AuditSarifSelectedRuns {
                dead_code: false,
                duplication: true,
                health: false,
            },
        });
        let runs = selected["runs"].as_array().expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0]["automationDetails"]["id"],
            crate::SARIF_CATEGORY_AUDIT_DUPLICATION
        );
        assert_eq!(runs[0]["tool"]["driver"]["name"], "fallow");
        assert_eq!(runs[0]["results"], serde_json::json!([]));

        let skipped = build_audit_sarif(AuditSarifOutputInput {
            dead_code: None,
            duplication: None,
            health: None,
            diff_risk: None,
            selected_runs: AuditSarifSelectedRuns::default(),
        });
        assert!(skipped["runs"].as_array().expect("runs").is_empty());
    }

    #[test]
    fn audit_codeclimate_combines_finding_sections() {
        let finding = CodeClimateFinding {
            kind: crate::CodeClimateFindingKind::Finding,
            check_name: "fallow/test".to_string(),
            description: "test".to_string(),
            severity: crate::CodeClimateSeverity::Minor,
            fingerprint: "abc".to_string(),
            location: crate::CodeClimateLocation {
                path: "src/a.ts".to_string(),
                lines: crate::CodeClimateLines {
                    begin: 1,
                    end: None,
                },
            },
            other_locations: Vec::new(),
            categories: vec!["Bug Risk".to_string()],
            owner: None,
            group: None,
            audit: None,
            diff_risk_config_locked: false,
        };

        let value = build_audit_codeclimate(AuditCodeClimateOutputInput {
            dead_code: vec![finding.clone()],
            duplication: vec![finding.clone()],
            health: vec![finding.clone()],
            diff_risk: vec![finding],
        });

        assert_eq!(value.as_array().expect("findings").len(), 4);
    }

    #[test]
    fn diff_risk_sarif_percent_encodes_primary_and_related_uris() {
        let report = crate::DiffRiskReport {
            findings: vec![crate::DiffRiskFinding {
                rule: crate::DiffRiskRule::AddedDependency,
                kind: None,
                severity: crate::DiffRiskSeverity::Warn,
                path: "src/a #.ts".to_owned(),
                line: Some(4),
                message: "Added dependency".to_owned(),
                evidence: "left-pad".to_owned(),
                introduced: true,
                related: vec![crate::DiffRiskLocation {
                    path: "src/other?.ts".to_owned(),
                    line: 2,
                }],
                actions: Vec::new(),
                suppression: None,
            }],
            approved_changes: Vec::new(),
            policy_changes: Vec::new(),
            policy_sources: crate::PolicySources::default(),
            lost_proof_rule: None,
            removed_uniques: Vec::new(),
        };
        let sarif = build_audit_sarif(AuditSarifOutputInput {
            dead_code: None,
            duplication: None,
            health: None,
            diff_risk: Some(&report),
            selected_runs: AuditSarifSelectedRuns::default(),
        });
        let result = &sarif["runs"][0]["results"][0];
        assert_eq!(
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "src/a%20%23.ts"
        );
        assert_eq!(
            result["relatedLocations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "src/other%3F.ts"
        );
    }

    #[test]
    fn diff_risk_codeclimate_and_sarif_do_not_duplicate_embedded_evidence() {
        let report = crate::DiffRiskReport {
            findings: vec![
                crate::DiffRiskFinding {
                    rule: crate::DiffRiskRule::WeakenedTest,
                    kind: Some(crate::WeakenedTestKind::RuleSeverity),
                    severity: crate::DiffRiskSeverity::Error,
                    path: ".fallowrc.json".to_owned(),
                    line: Some(3),
                    message: "The change makes a rule less strict (css-token-drift: warn -> off)"
                        .to_owned(),
                    evidence: "css-token-drift: warn -> off".to_owned(),
                    introduced: true,
                    related: Vec::new(),
                    actions: Vec::new(),
                    suppression: None,
                },
                crate::DiffRiskFinding {
                    rule: crate::DiffRiskRule::WeakenedTest,
                    kind: Some(crate::WeakenedTestKind::SkipOnly),
                    severity: crate::DiffRiskSeverity::Warn,
                    path: "src/a.test.ts".to_owned(),
                    line: Some(4),
                    message: "The change adds `it.skip`, so other tests or this test do not run"
                        .to_owned(),
                    evidence: "it.skip".to_owned(),
                    introduced: true,
                    related: Vec::new(),
                    actions: vec![crate::DiffRiskAction {
                        kind: crate::DiffRiskActionType::SuppressLine,
                        auto_fixable: false,
                        description: "Suppress this finding".to_owned(),
                        comment: Some("// fallow-ignore-next-line weakened-test".to_owned()),
                    }],
                    suppression: None,
                },
                crate::DiffRiskFinding {
                    rule: crate::DiffRiskRule::AddedDependency,
                    kind: None,
                    severity: crate::DiffRiskSeverity::Warn,
                    path: "package.json".to_owned(),
                    line: Some(5),
                    message: "The change adds the dependency `left-pad`".to_owned(),
                    evidence: "left-pad@^1.3.0 (dependencies)".to_owned(),
                    introduced: true,
                    related: Vec::new(),
                    actions: Vec::new(),
                    suppression: None,
                },
            ],
            approved_changes: Vec::new(),
            policy_changes: Vec::new(),
            policy_sources: crate::PolicySources::default(),
            lost_proof_rule: None,
            removed_uniques: Vec::new(),
        };

        let cc = build_diff_risk_codeclimate(&report);
        assert_eq!(
            cc[0].description,
            "The change makes a rule less strict (css-token-drift: warn -> off)"
        );
        assert!(cc[0].diff_risk_config_locked);
        assert!(
            serde_json::to_value(&cc[0])
                .expect("serialize CodeClimate finding")
                .get("diff_risk_config_locked")
                .is_none(),
            "internal flag must not appear in serialized CodeClimate JSON"
        );
        assert_eq!(
            cc[1].description,
            "The change adds `it.skip`, so other tests or this test do not run"
        );
        assert!(!cc[1].diff_risk_config_locked);
        assert_eq!(
            cc[2].description,
            "The change adds the dependency `left-pad` (left-pad@^1.3.0 (dependencies))"
        );
        assert!(!cc[2].diff_risk_config_locked);

        let sarif = build_audit_sarif(AuditSarifOutputInput {
            dead_code: None,
            duplication: None,
            health: None,
            diff_risk: Some(&report),
            selected_runs: AuditSarifSelectedRuns::default(),
        });
        let results = sarif["runs"][0]["results"].as_array().expect("results");
        assert_eq!(
            results[0]["message"]["text"],
            "The change makes a rule less strict (css-token-drift: warn -> off)"
        );
        assert_eq!(
            results[1]["message"]["text"],
            "The change adds `it.skip`, so other tests or this test do not run"
        );
        assert_eq!(
            results[2]["message"]["text"],
            "The change adds the dependency `left-pad` (left-pad@^1.3.0 (dependencies))"
        );
    }
}
