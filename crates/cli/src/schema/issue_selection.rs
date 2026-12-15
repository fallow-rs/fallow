//! The command and the option that an issue type row of the manifests names.

use fallow_types::rules::RuleDescriptor;

/// The command and the option that select one issue type.
pub(super) struct IssueTypeSelection<'a> {
    pub(super) command: &'a str,
    pub(super) only_rules: Option<&'static str>,
    pub(super) filter_flag: Option<&'static str>,
}

/// Select the public command and flag for a shared issue type.
pub(super) fn issue_type_selection<'a>(
    command: &'a str,
    filter_flag: Option<&'static str>,
    shared: Option<&RuleDescriptor>,
) -> IssueTypeSelection<'a> {
    let only_rules = shared
        .filter(|row| row.surface().is_some())
        .map(|row| row.code);
    match shared.and_then(|meta| meta.architecture_flag()) {
        Some(architecture_flag) if command == "dead-code" => IssueTypeSelection {
            command: "architecture",
            only_rules,
            filter_flag: Some(architecture_flag),
        },
        _ => IssueTypeSelection {
            command,
            only_rules,
            filter_flag,
        },
    }
}
