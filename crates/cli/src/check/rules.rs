use fallow_config::ResolvedConfig;

/// Remove findings whose effective severity is `Off` from the results.
///
/// The policy itself lives in `fallow_engine::dead_code` so every surface that
/// reports findings resolves rule severity through the same code.
pub fn apply_rules(results: &mut fallow_types::results::AnalysisResults, config: &ResolvedConfig) {
    fallow_engine::dead_code::apply_rule_severities(results, config);
}

pub use fallow_engine::error_severity::{count_error_severity_findings, strict_rules};

#[cfg(test)]
use fallow_engine::error_severity::promote_policy_finding_warns;

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
