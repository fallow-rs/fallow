//! Upgrade rule severities directly to v4 codes, including per-file overrides.

use super::support::{
    closest_rule_name, explicit_v4_rules, group_member_codes, is_v4_rule_name,
    replacement_rule_code,
};
use serde_json::{Map, Value};
type Object = Map<String, Value>;

/// The three boundary rules. v3 gives them one suppression kind. v4 gives
/// each rule its own token.
pub(super) const BOUNDARY_CODES: [&str; 3] = [
    "boundary-violation",
    "boundary-coverage",
    "boundary-call-violation",
];

pub(super) fn correct_rules(
    value: &mut Value,
    effective: &Value,
    context: &str,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let rules = value
        .as_object_mut()
        .ok_or_else(|| format!("{context} must be an object"))?;
    let unknown: Vec<_> = rules
        .keys()
        .filter(|key| !is_v4_rule_name(key))
        .cloned()
        .collect();
    for key in unknown {
        let replacement = replacement_rule_code(&key);
        let suggested = replacement
            .or_else(|| closest_rule_name(&key))
            .ok_or_else(|| {
                format!("Unknown rule {context}.{key}. Correct or remove it before migration.")
            })?;
        if replacement.is_some() && rules.get(suggested) == rules.get(&key) {
            rules.remove(&key);
            continue;
        }
        if rules.contains_key(suggested)
            || (replacement.is_none() && effective.get(suggested).is_some())
        {
            return Err(format!(
                "{context}.{key} conflicts with {suggested}. Choose one severity."
            ));
        }
        let severity = rules.remove(&key).ok_or("Missing rule")?;
        rules.insert(suggested.into(), severity);
        if replacement.is_none() {
            notes.push(format!("Unknown rule {context}.{key}. Suggested replacement: {suggested}. Check the severity before you write."));
        }
    }
    // A v3 boundary severity applies to all three detectors. Preserve explicit
    // values when the project has already split its settings.
    if let Some(level) = rules.get("boundary-violation").cloned() {
        for code in BOUNDARY_CODES {
            rules.entry(code).or_insert_with(|| level.clone());
        }
    }
    explicit_v4_rules(rules, effective).map_err(|error| format!("{context}: {error}"))?;
    Ok(())
}

pub(super) fn pin_severities(config: &mut Value, effective: &Value) -> Result<(), String> {
    let rules = super::config::section(config, "rules")?;
    let explicit = explicit_v4_rules(rules, &effective["rules"])?;
    for (code, severity) in implicit_defaults(&explicit)? {
        rules.entry(code).or_insert(severity);
    }
    Ok(())
}

pub(super) fn note_lower_defaults(rules: &Value, notes: &mut Vec<String>) -> Result<(), String> {
    let explicit = explicit_v4_rules(&Object::new(), rules)?;
    // The v3 bridge and v4 must compare against the same target defaults.
    let v4: Object = serde_json::from_str(include_str!("v4-defaults.json"))
        .map_err(|error| error.to_string())?;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for (code, severity) in implicit_defaults(&explicit)? {
        match (severity.as_str(), v4.get(&code).and_then(Value::as_str)) {
            (Some("error"), Some("warn" | "off")) => errors.push(code),
            (Some("warn"), Some("off")) => warnings.push(code),
            _ => {}
        }
    }
    if !errors.is_empty() {
        errors.sort_unstable();
        notes.push(format!(
            "V4 lowers the default severity for {}. These findings no longer fail gates by default. Set the severity to error or use --preserve-v3-defaults.",
            errors.join(", ")
        ));
    }
    if !warnings.is_empty() {
        warnings.sort_unstable();
        notes.push(format!(
            "V4 disables {} by default. Set the severity to warn or use --preserve-v3-defaults to keep these warnings.",
            warnings.join(", ")
        ));
    }
    Ok(())
}

fn implicit_defaults(explicit: &Value) -> Result<Object, String> {
    let mut implicit = Object::new();
    // The target binary can have different rule defaults.
    let defaults: Object = serde_json::from_str(include_str!("v3-defaults.json"))
        .map_err(|error| error.to_string())?;
    for (name, severity) in defaults {
        let code = replacement_rule_code(&name).unwrap_or(&name);
        // A written off would also silence explicit selections and command defaults.
        if super::promoted::SELECTABLE.contains(&code)
            || matches!(
                code,
                "private-type-leak" | "coverage-gaps" | "security-sinks" | "server-leaks"
            )
        {
            continue;
        }
        let targets: &[&str] = if code == "boundary-violation" {
            &BOUNDARY_CODES
        } else {
            &[code]
        };
        for &target in targets {
            if explicit.get(target).is_none()
                && !group_member_codes(target).any(|member| explicit.get(member).is_some())
            {
                implicit.entry(target).or_insert_with(|| severity.clone());
            }
        }
    }
    Ok(implicit)
}
