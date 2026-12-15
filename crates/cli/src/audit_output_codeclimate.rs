//! CodeClimate issues of an audit run. The CI comment and review renderers
//! take the typed issues.

use fallow_engine::duplicates::EngineCloneMetadata;
use std::process::ExitCode;

use fallow_output::audit_output::AuditCodeClimateOutputInput;

use super::AuditResult;
use crate::report;

pub(super) fn print_audit_codeclimate(result: &AuditResult) -> ExitCode {
    let mut issues = build_audit_codeclimate_issues(result);
    report::codeclimate::rebase_codeclimate_paths(&mut issues);
    let value = fallow_output::codeclimate_issues_to_value(&issues);
    report::emit_json(&value, "CodeClimate audit")
}

#[cfg(test)]
pub(super) fn build_audit_codeclimate(result: &AuditResult) -> serde_json::Value {
    fallow_output::codeclimate_issues_to_value(&build_audit_codeclimate_issues(result))
}

/// Typed audit CodeClimate issues. The CI comment and review renderers take
/// these, so the legacy fingerprint of a dead-code issue reaches them.
pub(super) fn build_audit_codeclimate_issues(
    result: &AuditResult,
) -> Vec<fallow_output::CodeClimateIssue> {
    fallow_output::audit_output::build_audit_codeclimate_issues(AuditCodeClimateOutputInput {
        dead_code: result.check.as_ref().map_or_else(Vec::new, |check| {
            let mut issues = fallow_output::build_dead_code_codeclimate(
                &check.results,
                &check.config.root,
                &check.config.rules,
            );
            if let Some(base) = result.base_snapshot.as_ref() {
                fallow_engine::audit::audit_keys::set_stale_suppression_audit_attribution(
                    &mut issues,
                    fallow_engine::audit::audit_keys::stale_suppression_introduced_flags(
                        &check.results,
                        &check.config.root,
                        &base.dead_code,
                    ),
                );
            }
            issues
        }),
        duplication: result.dupes.as_ref().map_or_else(Vec::new, |dupes| {
            let mut issues = fallow_output::dupes_output::build_duplication_codeclimate::<
                EngineCloneMetadata,
            >(&dupes.report, &dupes.config.root);
            if result.base_snapshot.is_some()
                && let Some(comparison) = result.comparison.as_ref()
            {
                fallow_output::dupes_output::set_duplication_audit_attribution(
                    &mut issues,
                    &dupes.report,
                    comparison.dupes.introduced(),
                );
            }
            if !dupes.report.clone_groups.is_empty() {
                fallow_output::dupes_output::set_duplication_audit_grades(
                    &mut issues,
                    &dupes.report,
                    &super::audit_clone_sarif_grades(result, dupes),
                );
            }
            issues
        }),
        health: result.health.as_ref().map_or_else(Vec::new, |health| {
            fallow_output::build_health_codeclimate(&health.report, &health.config.root)
        }),
        diff_risk: fallow_output::audit_output::build_diff_risk_codeclimate(&result.diff_risk),
    })
}
