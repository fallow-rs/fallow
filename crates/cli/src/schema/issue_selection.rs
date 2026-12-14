//! The command and the option that an issue type row of the manifests names.

use fallow_types::issue_meta::IssueKindMeta;

/// The command and the option that select one issue type.
pub(super) struct IssueTypeSelection<'a> {
    pub(super) command: &'a str,
    pub(super) filter_flag: Option<&'static str>,
}

/// Select the public command and flag for a shared issue type.
pub(super) fn issue_type_selection<'a>(
    command: &'a str,
    filter_flag: Option<&'static str>,
    shared: Option<&IssueKindMeta>,
) -> IssueTypeSelection<'a> {
    match shared.and_then(|meta| meta.architecture_flag()) {
        Some(architecture_flag) if command == "dead-code" => IssueTypeSelection {
            command: "architecture",
            filter_flag: Some(architecture_flag),
        },
        _ => IssueTypeSelection {
            command,
            filter_flag,
        },
    }
}
