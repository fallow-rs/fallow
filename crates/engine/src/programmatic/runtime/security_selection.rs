//! Select the report after the diff and reachability checks. The base snapshot
//! records which sinks were reachable, independent of the report selection.

use fallow_config::{ResolvedConfig, Severity};
use fallow_security::{report_security_finding, resolve_security_finding_severity};
use fallow_types::results::SecurityFinding;

use super::SecurityOptions;
use super::{SecurityFlags, input_error};

/// Stop if the v4 defaults alone would turn a failed v3 gate into a pass.
/// Return the number of matches that the evidence scope leaves out.
pub(super) fn select_findings(
    opts: &SecurityOptions<'_>,
    config: &ResolvedConfig,
    findings: &mut Vec<SecurityFinding>,
) -> super::ProgrammaticResult<usize> {
    let categories = fallow_types::rules::resolve_rule_names(
        config.security.candidates.iter().map(String::as_str),
        fallow_types::rules::RuleSurface::Security,
    )
    .map_err(input_error)?;
    let fail_on_any = opts.gate.is_some() || opts.flags.contains(SecurityFlags::FAIL_ON_FINDINGS);
    let check_severity = !fail_on_any && fallow_security::security_rules_can_error(config);
    let mut removed_failure = false;
    let mut retained_failure = false;
    let candidates = opts.flags.contains(SecurityFlags::CANDIDATES);
    let mut left_out = 0;
    findings.retain(|finding| {
        let keep = report_security_finding(finding, categories, candidates);
        // `--candidates` shows this match. `keep` implies it.
        let selectable = report_security_finding(finding, categories, true);
        if selectable && !keep {
            left_out += 1;
        }
        if !candidates
            && selectable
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
        return Err(input_error(
            "The v4 security defaults would omit all findings that fail this gate. Use --candidates to keep the v3 scan or set security.candidates to select categories.",
        ));
    }
    Ok(left_out)
}
