//! Accessor methods of `RuleDescriptor`.

use super::*;

impl RuleDescriptor {
    /// Return the filter flag as an MCP selector pair.
    #[must_use]
    pub const fn mcp_pair(self) -> Option<(&'static str, &'static str)> {
        let Some(selector) = self.selector else {
            return None;
        };
        match (self.hosts.mcp.binding(), selector.filter_flag()) {
            (Some(rule), Some(flag)) => Some((rule, flag)),
            _ => None,
        }
    }

    /// The public flag on the architecture command.
    #[must_use]
    pub const fn architecture_flag(self) -> Option<&'static str> {
        match self.selector {
            Some(selector) => selector.architecture_flag(),
            None => None,
        }
    }

    /// Whether this row owns a serialized dead-code result contract.
    #[must_use]
    pub fn has_result_contract(self) -> bool {
        finding_result_meta_by_code(self.code).is_some()
    }

    /// SARIF rule ids used by CI formatters for this finding row.
    #[must_use]
    pub fn sarif_rule_ids(self) -> Vec<String> {
        finding_sarif_rule_ids(self.code)
    }

    /// CodeClimate check names used by CI formatters for this issue row.
    #[must_use]
    pub fn codeclimate_check_names(self) -> Vec<String> {
        finding_codeclimate_check_names(self.code)
    }

    /// Documentation anchor under `/explanations/dead-code`.
    #[must_use]
    pub fn docs_anchor(self) -> Option<&'static str> {
        finding_docs_anchor(self.code)
    }
}
