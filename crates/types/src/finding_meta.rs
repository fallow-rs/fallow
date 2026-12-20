//! Shared rule contract metadata.

use std::sync::LazyLock;

pub use crate::host_capabilities::{HostCapabilities, HostCapability};
use crate::rules::{RULES, Rule, RuleDescriptor};
#[path = "finding_meta_derived.rs"]
mod derived;
use derived::{
    codeclimate_result_codes_from_meta, dead_code_filter_flags_from_meta,
    known_finding_kind_names_from_meta, mcp_rule_flags_from_meta,
};

#[path = "finding_meta_kind_methods.rs"]
mod kind_methods;

/// Shared contract facts for serialized `AnalysisResults` arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FindingResultMeta {
    /// Canonical rule that owns this result array.
    pub code: &'static str,
    /// Short SARIF rule description.
    pub sarif_description: &'static str,
    /// Explanation emitted in dead-code `_meta.rules`.
    pub meta_description: &'static str,
    /// Documentation path of the rule page, `rules/<code>`, emitted in
    /// dead-code `_meta.rules`.
    pub meta_docs_path: &'static str,
    /// Human-readable name emitted in dead-code `_meta.rules`.
    pub meta_name: &'static str,
    /// Label used by CI summary tables.
    pub summary_label: &'static str,
    /// Documentation anchor under `/explanations/dead-code`.
    pub docs_anchor: &'static str,
    /// Serialized `AnalysisResults` array key that carries this finding row.
    pub result_key: &'static str,
    /// Whether `result_key` can contribute to `AnalysisResults::total_findings()`.
    /// Prop-drilling contributes only when its saved severity is `error`.
    pub counts_in_total: bool,
}

#[path = "finding_meta_results.rs"]
mod results;
pub use results::FINDING_RESULT_META;

/// Report codes accepted by `Rule::parse`.
pub static KNOWN_FINDING_KIND_NAMES: LazyLock<Vec<&'static str>> =
    LazyLock::new(known_finding_kind_names_from_meta);

/// Internal filter keys for the shared analysis, including architecture.
pub static DEAD_CODE_FILTER_FLAGS: LazyLock<Vec<&'static str>> =
    LazyLock::new(dead_code_filter_flags_from_meta);

/// MCP finding selector names mapped to shared analysis filter keys.
pub static MCP_RULE_FLAGS: LazyLock<Vec<(&'static str, &'static str)>> =
    LazyLock::new(mcp_rule_flags_from_meta);

/// Result issue codes emitted by the dead-code CodeClimate formatter.
pub static CODECLIMATE_RESULT_CODES: LazyLock<Vec<&'static str>> =
    LazyLock::new(codeclimate_result_codes_from_meta);

/// Lookup metadata by canonical code.
#[must_use]
pub fn finding_meta_by_code(code: &str) -> Option<&'static RuleDescriptor> {
    Rule::from_code(code).map(Rule::descriptor)
}

/// Short SARIF rule description for a rule id emitted by dead-code output.
#[must_use]
pub fn finding_sarif_rule_description(rule_id: &str) -> Option<&'static str> {
    let code = rule_id.strip_prefix("fallow/")?;
    if code == "missing-suppression-reason" {
        return Some("Suppression comment omits a required reason");
    }
    finding_result_meta_by_code(code).map(|meta| meta.sarif_description)
}

#[path = "finding_meta_lookup.rs"]
mod lookup;
pub use lookup::*;

/// Canonical rules `fallow fix` can rewrite automatically. Shared by the
/// `fallow schema` `rules` rows (`fixable`) and the `fallow://rules`
/// MCP resource so the two surfaces never disagree on fixability.
pub const FIXABLE_FINDING_CODES: &[&str] = &[
    "unused-export",
    "unused-type",
    "unused-enum-member",
    "unused-dependency",
    "unused-dev-dependency",
    "unused-optional-dependency",
    "unused-catalog-entry",
];

/// Whether `fallow fix` can rewrite findings of a canonical rule.
#[must_use]
pub fn finding_is_fixable(code: &str) -> bool {
    FIXABLE_FINDING_CODES.contains(&code)
}

#[cfg(test)]
#[path = "finding_meta_tests.rs"]
mod tests;
