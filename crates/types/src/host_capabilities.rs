//! Rule selectors on the v3 hosts. A host can report a rule without a selector.

/// How a host accepts a rule selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCapability {
    /// The host accepts this flag, field, selector or diagnostic code.
    Supported(&'static str),
    /// The host accepts this deprecated alias.
    LegacyAlias(&'static str),
    /// The host has no separate selector for this rule. The value identifies the reason.
    Unavailable(&'static str),
}

impl HostCapability {
    /// Return the accepted name, including a deprecated alias.
    #[must_use]
    pub const fn binding(self) -> Option<&'static str> {
        match self {
            Self::Supported(name) | Self::LegacyAlias(name) => Some(name),
            Self::Unavailable(_) => None,
        }
    }
}

/// The individual rule selectors for one issue. Separate commands and section
/// switches do not constitute dead-code filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostCapabilities {
    /// The flag on `fallow dead-code`. Architecture has a separate command.
    pub cli: HostCapability,
    /// The Rust field on `DeadCodeFilters`, including the architecture inventory.
    pub api: HostCapability,
    /// The selector in `analyze.issue_types`. Only one row owns each shared selector.
    pub mcp: HostCapability,
    /// The diagnostic code in the response to `fallow/issueTypes`.
    pub lsp: HostCapability,
    /// The JavaScript property on the native `DeadCodeOptions` object.
    pub napi: HostCapability,
}
