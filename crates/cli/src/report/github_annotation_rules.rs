//! Rule IDs that depend on the contents of a finding.

use super::{EnvelopeKind, Rule, Value, arr, s};
use serde::Deserialize;

pub(super) fn complexity(row: &Value) -> Option<&'static str> {
    Deserialize::deserialize(&row["exceeded"])
        .ok()
        .map(fallow_output::complexity_check_name)
}

pub(super) fn styling(row: &Value) -> Option<Rule> {
    Rule::from_code(s(row, "code")).filter(|rule| rule.descriptor().code.starts_with("css-"))
}

pub(super) fn runtime(row: &Value) -> Option<&'static str> {
    Deserialize::deserialize(&row["verdict"])
        .ok()
        .map(fallow_output::runtime_coverage_check_name)
}

pub(super) fn recommendation(row: &Value) -> Option<&'static str> {
    Deserialize::deserialize(&row["recommendation"])
        .ok()
        .map(fallow_output::coverage_intelligence_check_name)
}

pub(super) fn diff_risk(row: &Value) -> Option<Rule> {
    Rule::from_code(s(row, "rule")).filter(|rule| rule.descriptor().docs_category == "audit")
}

fn require<T>(row: &Value, field: &str, resolve: fn(&Value) -> Option<T>) -> Result<(), String> {
    if resolve(row).is_none() {
        let value = &row[field];
        return Err(format!(
            "saved report has unsupported `{field}` value {value}. Use the Fallow version that wrote the report."
        ));
    }
    Ok(())
}

fn health(section: &Value) -> Result<(), String> {
    for row in arr(section, "findings") {
        require(row, "exceeded", complexity)?;
    }
    for row in arr(section, "styling_findings") {
        require(row, "code", styling)?;
    }
    for row in arr(&section["runtime_coverage"], "findings") {
        require(row, "verdict", runtime)?;
    }
    for row in arr(&section["coverage_intelligence"], "findings") {
        if !matches!(s(row, "verdict"), "clean" | "unknown") {
            require(row, "recommendation", recommendation)?;
        }
    }
    Ok(())
}

/// Reject unknown rules before a saved renderer can omit a finding.
pub fn validate_saved_rules(kind: EnvelopeKind, envelope: &Value) -> Result<(), String> {
    let section = match kind {
        EnvelopeKind::Audit => {
            for row in arr(&envelope["diff_risk"], "findings") {
                require(row, "rule", diff_risk)?;
            }
            &envelope["complexity"]
        }
        EnvelopeKind::Combined => &envelope["health"],
        EnvelopeKind::Health => envelope,
        EnvelopeKind::Security => {
            for row in arr(envelope, "security_findings") {
                require(row, "category", fallow_output::wire::security_rule)?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    health(section)?;
    for group in arr(section, "groups") {
        health(group)?;
    }
    Ok(())
}
