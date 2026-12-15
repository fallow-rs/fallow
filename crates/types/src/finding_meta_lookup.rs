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
