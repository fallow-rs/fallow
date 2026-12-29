//! The `parse-error` gate of an audit.

use super::AuditResult;

/// The audit's `parse-error` gate over its dead-code, duplication and health
/// sub-passes, shared by the exit path and the `gate_outcomes` entry. `None`
/// unless the flag or the config key armed it.
///
/// The gate reads every file the sub-passes parsed, not only the changed
/// files: a file that does not parse hides the imports of the whole run, and
/// each clone that it holds.
pub(super) fn audit_parse_error_outcome(
    result: &AuditResult,
) -> Option<fallow_output::GateOutcome> {
    let sections: Vec<_> = result
        .check
        .as_ref()
        .map(|check| (&check.config, check.workspace_diagnostics.as_slice()))
        .into_iter()
        .chain(result.duplication.as_ref().map(|duplication| {
            (
                &duplication.config,
                duplication.workspace_diagnostics.as_slice(),
            )
        }))
        .chain(
            result
                .health
                .as_ref()
                .map(|health| (&health.config, health.workspace_diagnostics.as_slice())),
        )
        .collect();
    crate::gates::sections_parse_error_outcome(&sections)
}
