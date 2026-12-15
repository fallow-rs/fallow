//! Lookups over the finding metadata tables.

use super::{
    CODECLIMATE_RESULT_CODES, FINDING_RESULT_META, FindingResultMeta, RULES, Rule, RuleDescriptor,
};

/// SARIF rule ids used by CI formatters for a canonical rule.
#[must_use]
pub fn finding_sarif_rule_ids(code: &str) -> Vec<String> {
    let mut ids = vec![format!("fallow/{code}")];
    if code == "stale-suppression" {
        ids.push("fallow/missing-suppression-reason".to_string());
    }
    ids
}

/// CodeClimate check names used by CI formatters for a canonical issue code.
#[must_use]
pub fn finding_codeclimate_check_names(code: &str) -> Vec<String> {
    if !CODECLIMATE_RESULT_CODES.contains(&code) {
        return Vec::new();
    }
    finding_sarif_rule_ids(code)
}

/// Documentation anchor under `/explanations/dead-code` for a canonical finding
/// code.
#[must_use]
pub fn finding_docs_anchor(code: &str) -> Option<&'static str> {
    finding_result_meta_by_code(code).map(|meta| meta.docs_anchor)
}

/// Rows exposed by the LSP rule capability.
pub fn diagnostic_finding_metas() -> impl Iterator<Item = &'static RuleDescriptor> {
    RULES
        .iter()
        .filter(|meta| meta.hosts.lsp.binding().is_some())
}

/// Rows that map to a serialized `AnalysisResults` array.
pub fn result_finding_metas() -> impl Iterator<Item = &'static FindingResultMeta> {
    FINDING_RESULT_META.iter()
}

/// Rows whose serialized `AnalysisResults` array contributes to `total_findings`.
pub fn counted_result_finding_metas() -> impl Iterator<Item = &'static FindingResultMeta> {
    result_finding_metas().filter(|meta| meta.counts_in_total)
}

/// Lookup metadata by canonical code or alias.
#[must_use]
pub fn finding_meta_for_token(token: &str) -> Option<&'static RuleDescriptor> {
    Rule::from_token(token).map(Rule::descriptor)
}

/// Lookup metadata by any shared contract token: canonical code, alias,
/// config key, MCP selector, suppression token, or CLI filter flag.
#[must_use]
pub fn finding_meta_for_contract_token(token: &str) -> Option<&'static RuleDescriptor> {
    let normalized = token.trim().trim_start_matches("--").replace('_', "-");
    RULES
        .iter()
        .find(|meta| finding_meta_matches_contract_token(meta, &normalized))
}

/// Whether a metadata row owns the provided shared contract token.
#[must_use]
pub fn finding_meta_matches_contract_token(meta: &RuleDescriptor, token: &str) -> bool {
    let normalized = token.trim().trim_start_matches("--").replace('_', "-");
    meta.code == normalized
        || meta.aliases.contains(&normalized.as_str())
        || meta.config_key == Some(normalized.as_str())
        || meta.hosts.mcp.binding() == Some(normalized.as_str())
        || meta.suppress_token() == Some(normalized.as_str())
        || meta.filter_flag().map(|flag| flag.trim_start_matches("--")) == Some(normalized.as_str())
}

/// Lookup serialized result metadata by canonical rule.
#[must_use]
pub fn finding_result_meta_by_code(code: &str) -> Option<&'static FindingResultMeta> {
    FINDING_RESULT_META.iter().find(|meta| meta.code == code)
}

/// The rule that owns a saved result array.
pub fn rule_for_result_key(key: &str) -> Option<Rule> {
    let meta = FINDING_RESULT_META
        .iter()
        .find(|row| row.result_key == key)?;
    Rule::from_code(meta.code)
}
