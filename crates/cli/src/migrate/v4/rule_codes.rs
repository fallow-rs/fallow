//! Upgrade rule severities directly to v4 codes, including per-file overrides.

use fallow_config::{
    KNOWN_RULE_NAMES, PartialRulesConfig, closest_known_rule_name, replacement_rule_code,
};
use serde_json::{Map, Value, json};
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
        .filter(|key| !KNOWN_RULE_NAMES.contains(&key.as_str()))
        .cloned()
        .collect();
    for key in unknown {
        let suggested = replacement_rule_code(&key)
            .or_else(|| closest_known_rule_name(&key))
            .ok_or_else(|| {
                format!("Unknown rule {context}.{key}. Correct or remove it before migration.")
            })?;
        if replacement_rule_code(&key).is_some() && rules.get(suggested) == rules.get(&key) {
            rules.remove(&key);
            continue;
        }
        if rules.contains_key(suggested) || effective.get(suggested).is_some() {
            return Err(format!(
                "{context}.{key} conflicts with {suggested}. Choose one severity."
            ));
        }
        let severity = rules.remove(&key).ok_or("Missing rule")?;
        rules.insert(suggested.into(), severity);
        notes.push(format!("Unknown rule {context}.{key}. Suggested replacement: {suggested}. Check the severity before you write."));
    }
    // A v3 boundary severity applies to all three detectors. Preserve explicit
    // values when the project has already split its settings.
    if let Some(level) = rules.get("boundary-violation").cloned() {
        for code in BOUNDARY_CODES {
            rules.entry(code).or_insert_with(|| level.clone());
        }
    }
    explicit_rules(rules, effective).map_err(|error| format!("{context}: {error}"))?;
    Ok(())
}

fn explicit_rules(
    rules: &Object,
    effective: &Value,
) -> Result<PartialRulesConfig, serde_json::Error> {
    let mut all = effective.as_object().cloned().unwrap_or_default();
    // The merged input still contains the original spellings of corrected local rules.
    all.retain(|key, _| KNOWN_RULE_NAMES.contains(&key.as_str()));
    all.extend(rules.clone());
    serde_json::from_value::<fallow_config::ConfigOverride>(json!({"files":["**"],"rules":all}))
        .map(|item| item.rules)
}

pub(super) fn pin_severities(config: &mut Value, effective: &Value) -> Result<(), String> {
    let rules = super::config::section(config, "rules")?;
    let explicit = json!(explicit_rules(rules, &effective["rules"]).map_err(|e| e.to_string())?);
    // The target binary can have different rule defaults.
    let defaults: Object = serde_json::from_str(include_str!("v3-defaults.json"))
        .map_err(|error| error.to_string())?;
    for (name, severity) in defaults {
        let code = replacement_rule_code(&name).unwrap_or(&name);
        // An implicit private-type-leak setting changes with --type-aware.
        if matches!(
            code,
            "private-type-leak" | "coverage-gaps" | "security-sinks" | "server-leaks"
        ) {
            continue;
        }
        let targets: &[&str] = if code == "boundary-violation" {
            &BOUNDARY_CODES
        } else {
            &[code]
        };
        for &target in targets {
            if explicit.get(target).is_none()
                && !fallow_types::rules::rule_group(target).is_some_and(|members| {
                    members
                        .iter()
                        .any(|rule| explicit.get(rule.descriptor().code).is_some())
                })
            {
                rules.entry(target).or_insert_with(|| severity.clone());
            }
        }
    }
    Ok(())
}
