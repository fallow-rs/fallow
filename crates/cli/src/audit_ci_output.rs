//! The pull request comment and the review envelope of an audit.

use std::process::ExitCode;

use fallow_output::PrDecisionConclusion;

use super::codeclimate::{audit_gate_policy, build_audit_codeclimate_findings};
use super::{AuditResult, AuditVerdict, audit_gate_outcomes};
use crate::report::{self, ci::pr_comment::RunEvidence};

pub(super) fn audit_decision_conclusion(verdict: AuditVerdict) -> PrDecisionConclusion {
    match verdict {
        AuditVerdict::Pass => PrDecisionConclusion::Success,
        AuditVerdict::Warn => PrDecisionConclusion::Neutral,
        AuditVerdict::Fail => PrDecisionConclusion::Failure,
    }
}

/// The status note of the pull request comment and the review envelope.
fn audit_ci_status_note(
    result: &AuditResult,
    incomplete: bool,
    gates: Option<&fallow_output::GateOutcomes>,
) -> Option<String> {
    report::ci_status_note(
        incomplete.then_some(report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE),
        audit_baseline_advisory(result).as_deref(),
        gates,
        // Audit publishes no `request_outcomes`: it exits 2 rather than widen
        // when its base ref will not resolve, and it states its own scope
        // through `base_ref` and `base_description`. It has no `--group-by`
        // either.
        None,
        None,
    )
}

pub(super) fn print_audit_pr_comment(
    result: &AuditResult,
    provider: report::ci::pr_comment::Provider,
) -> ExitCode {
    let issues = build_audit_codeclimate_findings(result);
    let incomplete = report::ci::required_type_aware_incomplete(
        result
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref()),
    );
    let conclusion = if incomplete {
        PrDecisionConclusion::Failure
    } else {
        audit_decision_conclusion(result.verdict)
    };
    let gates = audit_gate_outcomes(result);
    let note = audit_ci_status_note(result, incomplete, gates.as_ref());
    report::ci::pr_comment::print_pr_comment_from_codeclimate_findings(
        "audit",
        provider,
        &issues,
        Some(conclusion),
        report::ci::pr_comment::PrCommentStatus {
            message: note.as_deref(),
            gates: &report::gate_outcome_text::gate_rows_for_gates(gates.as_ref()),
            config_patterns: audit_config_patterns(result),
            audit_gate: Some(audit_gate_policy(result)),
            evidence: RunEvidence::of_run(result.changed_files_count == 0, 0),
            approved_changes: &result.diff_risk.approved_changes,
        },
    )
}

pub(super) fn print_audit_review(
    result: &AuditResult,
    provider: report::ci::pr_comment::Provider,
    exit_code: u8,
) -> ExitCode {
    let issues = build_audit_codeclimate_findings(result);
    let incomplete = report::ci::required_type_aware_incomplete(
        result
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref()),
    );
    let conclusion = if incomplete {
        PrDecisionConclusion::Failure
    } else {
        audit_decision_conclusion(result.verdict)
    };
    let gates = audit_gate_outcomes(result);
    let note = audit_ci_status_note(result, incomplete, gates.as_ref());
    report::ci::review::print_review_envelope_from_codeclimate_findings_with_conclusion(
        "audit",
        provider,
        &issues,
        conclusion,
        report::ci::review::ReviewSummaryNotes {
            message: note.as_deref(),
            config_patterns: audit_config_patterns(result),
            audit_gate: Some(audit_gate_policy(result)),
            gates: &report::gate_outcome_text::gate_rows_for_gates(gates.as_ref()),
            exit_code,
        },
    )
}

/// The dead-code diagnostics of an audit, which hold its unmatched config
/// patterns. Empty when the dead-code section did not run.
fn audit_config_patterns(result: &AuditResult) -> &[fallow_config::WorkspaceDiagnostic] {
    result
        .check
        .as_ref()
        .map_or(&[], |check| check.workspace_diagnostics.as_slice())
}

/// The advisory for the baselines this audit loaded, rendered off the same
/// section shape its JSON envelope publishes.
///
/// Built as that shape rather than passed object by object, because
/// `fallow report --from` renders the saved audit envelope through the shared
/// reader and the two must not each decide how three baselines read. Every
/// audit narrows to the files that changed against its base, so in practice
/// all three objects are change-scoped and this stays silent; building the
/// shape rather than trusting that keeps the two paths identical if one ever
/// is not.
fn audit_baseline_advisory(result: &AuditResult) -> Option<String> {
    let mut sections = serde_json::Map::new();
    if let Some(staleness) = result
        .check
        .as_ref()
        .and_then(|check| check.baseline_staleness.as_ref())
    {
        sections.insert(
            "dead_code".to_owned(),
            serde_json::json!({ "baseline_staleness": staleness.to_envelope(0) }),
        );
    }
    if let Some(staleness) = result
        .duplication
        .as_ref()
        .and_then(|duplication| duplication.baseline_staleness.as_ref())
    {
        sections.insert(
            "duplication".to_owned(),
            serde_json::json!({ "baseline_staleness": staleness.to_envelope(0) }),
        );
    }
    if let Some(staleness) = result
        .health
        .as_ref()
        .and_then(|health| health.report.summary.baseline_staleness.as_ref())
    {
        sections.insert(
            "complexity".to_owned(),
            serde_json::json!({ "summary": { "baseline_staleness": staleness } }),
        );
    }
    report::baseline_advisory_text::advisory_line(&serde_json::Value::Object(sections))
}
