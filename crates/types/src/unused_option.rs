//! The error text for an option that a report does not use.
//!
//! The MCP tools and the Node API refuse such an option, as the CLI does. The
//! caller passes the option in the form of its own surface, for example
//! `fail_on_findings` or `failOnFindings`. A CLI test compares these texts
//! with the texts of the global option table.

/// `fallow flags` has no findings gate that can promote a finding. `usable`
/// names the options that the other commands accept.
#[must_use]
pub fn flags_findings_promotion(option: &str, usable: &str) -> String {
    format!(
        "{option} is not valid with `fallow flags`. Use {usable} with dead-code, architecture, duplication, health, audit, security, or bare invocation."
    )
}

/// A report without a default findings gate cannot turn that gate off.
#[must_use]
pub fn findings_gate_off(option: &str) -> String {
    format!(
        "Use `{option}` with dead-code, architecture, duplication, health, security, audit or bare fallow."
    )
}

/// `command` does not read `option`.
#[must_use]
pub fn not_read(command: &str, option: &str) -> String {
    format!("`fallow {command}` does not read `{option}`, so the option has no effect.")
}

/// The group filter of a health report needs a grouping.
#[must_use]
pub fn group_without_grouping(group_by: &str) -> String {
    format!("Parameter 'group' requires '{group_by}'.")
}
