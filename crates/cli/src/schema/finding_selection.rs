//! The command and the option that a rule row of the manifests names.

use fallow_types::rules::RuleDescriptor;

/// The command and the option that select one rule.
pub(super) struct RuleSelection<'a> {
    pub(super) command: &'a str,
    pub(super) only_rules: Option<&'static str>,
    pub(super) filter_flag: Option<&'static str>,
}

/// Select the public command and flag for a shared rule.
pub(super) fn rule_selection<'a>(
    command: &'a str,
    filter_flag: Option<&'static str>,
    shared: Option<&RuleDescriptor>,
) -> RuleSelection<'a> {
    let only_rules = shared
        .filter(|row| row.surface().is_some())
        .map(|row| row.code);
    match shared.and_then(|meta| meta.architecture_flag()) {
        Some(architecture_flag) if command == "dead-code" => RuleSelection {
            command: "architecture",
            only_rules,
            filter_flag: Some(architecture_flag),
        },
        _ => RuleSelection {
            command,
            only_rules,
            filter_flag,
        },
    }
}
