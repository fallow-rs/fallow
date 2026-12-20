//! CodeClimate findings of an audit run. The CI comment and review renderers
//! take the typed findings.

use fallow_engine::duplication::EngineCloneMetadata;
use std::process::ExitCode;

use fallow_output::audit_output::AuditCodeClimateOutputInput;

use super::AuditResult;
use crate::report;

pub(super) fn print_audit_codeclimate(result: &AuditResult) -> ExitCode {
    let mut cc_rows = build_audit_codeclimate_findings(result);
    report::codeclimate::rebase_codeclimate_paths(&mut cc_rows);
    let value = fallow_output::codeclimate_findings_to_value(&cc_rows);
    report::emit_json(&value, "CodeClimate audit")
}

#[cfg(test)]
pub(super) fn build_audit_codeclimate(result: &AuditResult) -> serde_json::Value {
    fallow_output::codeclimate_findings_to_value(&build_audit_codeclimate_findings(result))
}

/// Typed audit CodeClimate findings. The CI comment and review renderers take
/// these, so the legacy fingerprint of a dead-code finding reaches them.
pub(super) fn build_audit_codeclimate_findings(
    result: &AuditResult,
) -> Vec<fallow_output::CodeClimateFinding> {
    fallow_output::audit_output::build_audit_codeclimate_findings(AuditCodeClimateOutputInput {
        dead_code: result.check.as_ref().map_or_else(Vec::new, |check| {
            let mut cc_rows = fallow_output::build_dead_code_codeclimate(
                &check.results,
                &check.config.root,
                &check.config.rules,
            );
            if let Some(base) = result.base_snapshot.as_ref() {
                fallow_engine::audit::audit_keys::set_stale_suppression_audit_attribution(
                    &mut cc_rows,
                    fallow_engine::audit::audit_keys::stale_suppression_introduced_flags(
                        &check.results,
                        &check.config.root,
                        &base.dead_code,
                    ),
                );
            }
            cc_rows
        }),
        duplication:
            result
                .duplication
                .as_ref()
                .map_or_else(Vec::new, |duplication| {
                    let mut cc_rows =
                        fallow_output::duplication_output::build_duplication_codeclimate::<
                            EngineCloneMetadata,
                        >(&duplication.report, &duplication.config.root);
                    if result.base_snapshot.is_some()
                        && let Some(comparison) = result.comparison.as_ref()
                    {
                        fallow_output::duplication_output::set_duplication_audit_attribution(
                            &mut cc_rows,
                            &duplication.report,
                            comparison.duplication.introduced(),
                        );
                    }
                    if !duplication.report.clone_groups.is_empty() {
                        fallow_output::duplication_output::set_duplication_audit_grades(
                            &mut cc_rows,
                            &duplication.report,
                            &super::audit_clone_sarif_grades(result, duplication),
                        );
                    }
                    cc_rows
                }),
        health: result.health.as_ref().map_or_else(Vec::new, |health| {
            fallow_output::build_health_codeclimate(&health.report, &health.config.root)
        }),
        diff_risk: fallow_output::audit_output::build_diff_risk_codeclimate(&result.diff_risk),
    })
}

pub(super) fn audit_gate_policy(result: &AuditResult) -> report::ci::review::AuditGatePolicy {
    report::ci::review::AuditGatePolicy {
        new_only: matches!(result.attribution.gate, fallow_config::AuditGate::NewOnly),
        worsened: result.attribution.worsened,
    }
}
