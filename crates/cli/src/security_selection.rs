//! Select the report after the diff and reachability checks. The base snapshot
//! records which sinks were reachable, independent of the report selection.

use std::process::ExitCode;

use fallow_config::{ResolvedConfig, Severity};
use fallow_security::{report_security_finding, resolve_security_finding_severity};
use fallow_types::results::SecurityFinding;

use super::SecurityOptions;
use crate::error::emit_input_error;

/// Stop if the v4 defaults alone would turn a failed v3 gate into a pass.
pub(super) fn select_findings(
    opts: &SecurityOptions<'_>,
    config: &ResolvedConfig,
    findings: &mut Vec<SecurityFinding>,
) -> Result<(), ExitCode> {
    let categories = config.security.categories.as_ref();
    let fail_on_any = opts.gate.is_some() || opts.fail_on_issues;
    let check_severity = !fail_on_any && fallow_security::security_rules_can_error(config);
    let mut removed_failure = false;
    let mut retained_failure = false;
    findings.retain(|finding| {
        let keep = report_security_finding(finding, categories, opts.candidates);
        if !opts.candidates
            && (keep || report_security_finding(finding, categories, true))
            && (fail_on_any
                || (check_severity
                    && resolve_security_finding_severity(config, finding) == Severity::Error))
        {
            removed_failure |= !keep;
            retained_failure |= keep;
        }
        keep
    });
    if removed_failure && !retained_failure {
        return Err(emit_input_error(
            "The v4 security defaults would omit all findings that fail this gate. Use --candidates to keep the v3 scan or set security.categories.include to select categories.",
            opts.output,
        ));
    }
    Ok(())
}
