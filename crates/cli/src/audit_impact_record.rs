//! Records a `fallow audit` run in the Fallow Impact store.

use std::path::Path;

use super::{AuditFlags, AuditOptions, AuditResult};
use crate::impact::AttributionInput;

/// Record the run in the Impact store of `host_root`. A run that does not see
/// every finding of the checkout adds its verdict and its gate, but leaves the
/// attribution frontier unchanged.
pub(super) fn record_audit_impact(
    opts: &AuditOptions<'_>,
    host_root: &Path,
    gate_marker: Option<&str>,
    result: &AuditResult,
) -> Result<(), String> {
    if !opts.analyses.records_impact() {
        return Ok(());
    }
    let attribution =
        sees_every_finding(opts, host_root).then(|| attribution_input(opts.root, result));
    let analysis_identity = result
        .check
        .as_ref()
        .and_then(|check| check.type_aware_meta.as_ref())
        .and_then(|meta| meta.identity.clone())
        .unwrap_or_default();
    crate::impact::record_audit_run(
        host_root,
        &result.summary,
        &crate::impact::AuditRunRecord {
            verdict: result.verdict,
            gate_source: gate_marker.map(crate::impact::GateSource::from_marker),
            git_sha: result.head_sha.as_deref(),
            version: env!("CARGO_PKG_VERSION"),
            timestamp: &crate::vital_signs::chrono_timestamp(),
            attribution: attribution.as_ref(),
            analysis_identity: &analysis_identity,
        },
    )
}

/// Whether the run reports every finding of its changed files in the checkout
/// `host_root`. Attribution reads a missing finding as a resolved one, so a
/// filter or the temporary tree of `--staged` must not reach it. The whole-run
/// counterpart is `combined::impact::is_whole_project_run`.
fn sees_every_finding(opts: &AuditOptions<'_>, host_root: &Path) -> bool {
    let same_checkout = opts.root == host_root;
    let no_diff_filter = crate::report::ci::diff_filter::shared_diff_index().is_none();
    let no_production = !opts.flags.contains(AuditFlags::PRODUCTION)
        && opts.production_dead_code != Some(true)
        && opts.production_health != Some(true)
        && opts.production_duplication != Some(true);
    let no_scope_narrowing =
        opts.workspace.is_none() && opts.changed_workspaces.is_none() && opts.scope.is_none();
    let no_baselines = opts.dead_code_baseline.is_none()
        && opts.health_baseline.is_none()
        && opts.duplication_baseline.is_none();
    same_checkout && no_diff_filter && no_production && no_scope_narrowing && no_baselines
}

fn attribution_input<'a>(root: &'a Path, result: &'a AuditResult) -> AttributionInput<'a> {
    let mut findings = result
        .check
        .as_ref()
        .map_or_default(|c| crate::impact::collect_dead_code_findings(&c.results));
    if let Some(health) = result.health.as_ref() {
        findings.extend(crate::impact::collect_complexity_findings(&health.report));
    }
    let clones = result
        .duplication
        .as_ref()
        .map(|d| crate::impact::collect_clone_findings(&d.report));
    let suppressions = result
        .check
        .as_ref()
        .map_or(&[][..], |c| c.results.active_suppressions.as_slice());
    AttributionInput {
        root,
        scope: crate::impact::Scope::ChangedFiles(&result.changed_files),
        findings,
        clones,
        suppressions,
    }
}

#[cfg(test)]
#[path = "audit_impact_record_tests.rs"]
mod tests;
