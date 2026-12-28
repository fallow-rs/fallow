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

/// The rules that v4 lowers and that the config does not set.
#[derive(Default)]
struct LowerDefaults {
    /// From `error` to `warn` or `off`.
    errors: Vec<String>,
    /// From `warn` to `off`.
    warnings: Vec<String>,
}

fn lower_defaults(rules: &Value) -> Result<LowerDefaults, String> {
    let explicit = explicit_v4_rules(&Object::new(), rules)?;
    // The v3 bridge and v4 must compare against the same target defaults.
    let v4: Object = serde_json::from_str(include_str!("v4-defaults.json"))
        .map_err(|error| error.to_string())?;
    let mut lower = LowerDefaults::default();
    for (code, severity) in implicit_defaults(&explicit)? {
        match (severity.as_str(), v4.get(&code).and_then(Value::as_str)) {
            (Some("error"), Some("warn" | "off")) => lower.errors.push(code),
            (Some("warn"), Some("off")) => lower.warnings.push(code),
            _ => {}
        }
    }
    lower.errors.sort_unstable();
    lower.warnings.sort_unstable();
    Ok(lower)
}

/// The rules that failed a gate in v3 and that only warn in v4.
pub(super) fn lowered_errors(rules: &Value) -> Result<Vec<String>, String> {
    Ok(lower_defaults(rules)?.errors)
}

/// `audit.worsened: error` is the choice of a gate that fails, and only a
/// complexity rule at `error` can fail it. Set the rules that v3 had there.
pub(super) fn pin_worsened_gate(
    config: &mut Value,
    effective: &Value,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    if config
        .pointer("/audit/worsened")
        .or_else(|| effective.pointer("/audit/worsened"))
        != Some(&"error".into())
    {
        return Ok(());
    }
    let own = config["rules"].as_object().cloned().unwrap_or_default();
    let explicit = explicit_v4_rules(&own, &effective["rules"])?;
    let measures_files = [&*config, effective]
        .into_iter()
        .any(super::gates::checks_file_length);
    let mut pinned: Vec<String> = implicit_defaults(&explicit)?
        .into_iter()
        .filter(|(code, severity)| {
            severity == "error"
                && super::health_gates::COMPLEXITY_RULE_KEYS.contains(&code.as_str())
                && (code != "long-file" || measures_files)
        })
        .map(|(code, _)| code)
        .collect();
    if pinned.is_empty() {
        return Ok(());
    }
    pinned.sort_unstable();
    let rules = super::config::section(config, "rules")?;
    for code in &pinned {
        rules.insert(code.clone(), "error".into());
    }
    notes.push(format!(
        "Set {} to error, because audit.worsened is error. V4 lowers these rules to warn, and `fallow audit` then passes on new and worsened complexity. `fallow health` and a run without a command also fail on these rules, as in v3.",
        pinned.join(", ")
    ));
    Ok(())
}

pub(super) fn note_lower_defaults(rules: &Value, notes: &mut Vec<String>) -> Result<(), String> {
    let LowerDefaults { errors, warnings } = lower_defaults(rules)?;
    if !errors.is_empty() {
        notes.push(format!(
            "V4 lowers the default severity for {}. These findings no longer fail gates by default. Set the severity to error or use --preserve-v3-defaults.",
            errors.join(", ")
        ));
    }
    if !warnings.is_empty() {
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
                "private-type-leak"
                    | "low-signal-test"
                    | "coverage-gaps"
                    | "security-sinks"
                    | "server-leaks"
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
