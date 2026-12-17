//! One key for each rule in a `rules` object of one config file.
//!
//! A rule has a severity key and one or more other accepted names: the report
//! code (`unused-export`) next to the older key (`unused-exports`). This
//! module renames every accepted name to the severity key of the rule before
//! the `extends` merge. A file that names one rule twice with different
//! severities is an error. A later file then overrides an earlier file for one
//! rule, whichever name each file uses.
//!
//! V4 security rules (the 50 individual security codes plus the
//! `security-sinks` and `server-leaks` groups) expand to per-code entries
//! before the `extends` merge so specific codes beat groups within one object
//! and normal `extends` precedence applies across files. Mixing legacy v3
//! security settings (`security-sink`, `security-client-server-leak`,
//! `security.categories`) with v4 security settings is refused.

use std::collections::BTreeMap;
use std::path::Path;

use fallow_types::security_rules::{
    SECURITY_SINK_CODES, SECURITY_SINKS_GROUP, SERVER_LEAK_CODES, SERVER_LEAKS_GROUP,
    is_legacy_security_rule_key, is_security_opt_in_code, is_security_rule_code,
    is_security_rule_group, is_v4_security_rule_name,
};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use super::rules::{PartialRulesConfig, Severity};
pub(super) const V4_ONLY: &[&str] = &[
    "invalid-suppression-marker",
    "invalid-threshold-override",
    "code-duplication",
    "untested-file",
    "untested-export",
];

/// Add the v4 complexity aliases, security groups, and per-code security rules
/// to the `RulesConfig` JSON Schema.
#[cfg(feature = "schema")]
pub(super) fn rules_schema(schema: &mut schemars::Schema) {
    add_v4_rule_schema_properties(schema, false);
}

/// Add the v4 complexity aliases, security groups, and per-code security rules
/// to the `PartialRulesConfig` JSON Schema.
#[cfg(feature = "schema")]
pub(super) fn partial_rules_schema(schema: &mut schemars::Schema) {
    add_v4_rule_schema_properties(schema, true);
}

#[cfg(feature = "schema")]
fn add_v4_rule_schema_properties(schema: &mut schemars::Schema, nullable: bool) {
    let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    let severity_schema = |description: String| -> Value {
        if nullable {
            serde_json::json!({
                "description": description,
                "anyOf": [
                    { "$ref": "#/$defs/Severity" },
                    { "type": "null" }
                ]
            })
        } else {
            serde_json::json!({
                "description": description,
                "$ref": "#/$defs/Severity"
            })
        }
    };
    for &code in V4_ONLY {
        properties.insert(
            code.into(),
            severity_schema("Accepted for v4 compatibility. Has no effect in v3.".into()),
        );
    }
    for (v4_key, v3_key) in [
        ("high-cyclomatic-complexity", "complexity-cyclomatic"),
        ("high-cognitive-complexity", "complexity-cognitive"),
        ("high-crap-score", "complexity-crap"),
        ("long-file", "complexity-file-lines"),
    ] {
        properties.insert(
            v4_key.to_owned(),
            severity_schema(format!(
                "The v4 name of `{v3_key}`. It takes the same severity."
            )),
        );
    }
    properties.insert(
        SECURITY_SINKS_GROUP.to_owned(),
        severity_schema(
            "Group severity for all non-opt-in security sink rules. Explicit `off` stays `off` on every command, including `fallow security`. Does not enable opt-in rules (`hardcoded-secret`, `secret-to-network`).".to_owned(),
        ),
    );
    properties.insert(
        SERVER_LEAKS_GROUP.to_owned(),
        severity_schema(
            "Group severity for server-leak rules (`client-server-leak`, `server-only-import`). Explicit `off` stays `off` on every command, including `fallow security`.".to_owned(),
        ),
    );
    for &code in SECURITY_SINK_CODES {
        let note = if is_security_opt_in_code(code) {
            format!(
                "Per-code severity for opt-in security sink rule `{code}`. Must be named directly to enable."
            )
        } else {
            format!(
                "Per-code severity for security sink rule `{code}`. Overrides `security-sinks` within the same object."
            )
        };
        properties.insert(code.to_owned(), severity_schema(note));
    }
    for &code in SERVER_LEAK_CODES {
        properties.insert(
            code.to_owned(),
            severity_schema(format!(
                "Per-code severity for server-leak rule `{code}`. Overrides `server-leaks` within the same object."
            )),
        );
    }
}

/// The severity key that the three boundary rules share.
const BOUNDARY_KEY: &str = "boundary-violation";

/// Report codes of the boundary rules that have no severity key of their own.
pub(super) const BOUNDARY_CODES: [&str; 2] = ["boundary-coverage", "boundary-call-violation"];

/// Rename the rule keys of a local config file.
///
/// # Errors
///
/// Returns an error when one `rules` object sets one rule to two severities,
/// uses an invalid severity for a v4 security rule, or mixes legacy v3 and v4
/// security settings.
pub(super) fn canonicalize_local_value(
    value: &mut Value,
    path: &Path,
    inside: bool,
) -> Result<(), miette::Report> {
    canonicalize_rule_keys(value).map_err(|msg| {
        if inside {
            miette::miette!("invalid config at {}: {msg}", path.display())
        } else {
            super::parsing::extends_entry::outside_extends_error(path)
        }
    })
}

/// Rename the rule keys of a remote config value.
///
/// # Errors
///
/// Returns an error when one `rules` object sets one rule to two severities,
/// uses an invalid severity for a v4 security rule, or mixes legacy v3 and v4
/// security settings.
pub(super) fn canonicalize_remote_value(
    value: &mut Value,
    display: &str,
) -> Result<(), miette::Report> {
    canonicalize_rule_keys(value)
        .map_err(|msg| miette::miette!("invalid remote config {display}: {msg}"))
}

/// Refuse a config object that mixes legacy v3 security settings with v4
/// security settings.
///
/// # Errors
///
/// Returns a message naming one legacy setting and one v4 setting when both
/// appear in `value`.
pub fn check_mixed_security_config(value: &Value) -> Result<(), String> {
    if let (Some(old), Some(new)) = (
        first_legacy_security_setting(value),
        first_v4_security_setting(value),
    ) {
        return Err(mixed_security_message(&old, &new));
    }
    Ok(())
}

/// Refuse an `extends` chain when any source uses a legacy v3 security setting
/// and any source uses a v4 security setting.
fn check_mixed_security_across_sources<'a>(
    sources: impl IntoIterator<Item = &'a Value>,
) -> Result<(), String> {
    let mut legacy = None;
    let mut v4 = None;
    for source in sources {
        if legacy.is_none() {
            legacy = first_legacy_security_setting(source);
        }
        if v4.is_none() {
            v4 = first_v4_security_setting(source);
        }
        if let (Some(old), Some(new)) = (&legacy, &v4) {
            return Err(mixed_security_message(old, new));
        }
    }
    Ok(())
}

/// Validate that migrating a child config does not silently alter inherited
/// security settings from an `extends` base config.
pub(super) fn check_migration_security_inheritance(
    local_values: &[super::outside_root::LocalValue],
    source: &super::outside_root::LocalValue,
    merged: &Value,
) -> Result<(), miette::Report> {
    let value = source.authored();
    for (v3_key, v4_key, codes) in [
        ("security-sink", SECURITY_SINKS_GROUP, SECURITY_SINK_CODES),
        (
            "security-client-server-leak",
            SERVER_LEAKS_GROUP,
            SERVER_LEAK_CODES,
        ),
    ] {
        if merged["rules"].get(v3_key).and_then(Value::as_str) != Some("off") {
            continue;
        }
        let inherited = value["rules"].as_object().and_then(|rules| {
            rules
                .get(v4_key)
                .map(|v| (v4_key, v))
                .or_else(|| rules.get(v3_key).map(|v| (v3_key, v)))
                .and_then(|(k, v)| {
                    v.as_str()
                        .filter(|sev| matches!(*sev, "warn" | "error"))
                        .map(|sev| (k, sev))
                })
                .or_else(|| {
                    codes.iter().find_map(|&code| {
                        rules
                            .get(code)
                            .and_then(Value::as_str)
                            .filter(|sev| matches!(*sev, "warn" | "error"))
                            .map(|sev| (code, sev))
                    })
                })
        });
        if let Some((inherited_key, severity)) = inherited {
            return Err(miette::miette!(
                "Cannot remove rules.{v3_key}: \"off\" because {} sets {inherited_key} to \
                 \"{severity}\". Update the extended config, set {v4_key} to \"warn\" \
                 or \"error\", or disable specific paths under overrides[].rules",
                source.path.display()
            ));
        }
    }
    let child_has_categories = local_values.first().is_some_and(|child| {
        child.authored()["security"]
            .get("categories")
            .is_some_and(|v| !v.is_null())
    });
    let base_has_security_settings = value["security"]
        .get("categories")
        .is_some_and(|v| !v.is_null())
        || value["security"]
            .get("candidates")
            .is_some_and(|v| !v.is_null())
        || value["rules"].as_object().is_some_and(|rules| {
            rules
                .keys()
                .any(|key| is_v4_security_rule_name(key) || is_legacy_security_rule_key(key))
        });
    if child_has_categories && base_has_security_settings {
        return Err(miette::miette!(
            "Cannot migrate security.categories while extended config {} also sets \
             security rules or categories. Resolve the inherited security settings before \
             migration",
            source.path.display()
        ));
    }
    Ok(())
}

/// Validate cross-file security mixing and populate per-code v4 security rules
/// on `config` from the canonicalized `merged` JSON value.
pub(super) fn populate_v4_security_rules(
    config: &mut super::FallowConfig,
    local_values: &[super::outside_root::LocalValue],
    merged: &Value,
    path: &Path,
) -> Result<(), miette::Report> {
    let sources = local_values
        .iter()
        .map(super::outside_root::LocalValue::authored)
        .chain(std::iter::once(merged));
    check_mixed_security_across_sources(sources)
        .map_err(|msg| miette::miette!("invalid config at {}: {msg}", path.display()))?;
    config.rules.security_codes = extract_security_codes(merged.get("rules"))
        .map_err(|msg| miette::miette!("invalid config at {}: {msg}", path.display()))?;
    if let Some(items) = merged.get("overrides").and_then(Value::as_array) {
        for (override_entry, item) in config.overrides.iter_mut().zip(items) {
            override_entry.rules.security_codes = extract_security_codes(item.get("rules"))
                .map_err(|msg| miette::miette!("invalid config at {}: {msg}", path.display()))?;
        }
    }
    config.rules.security_v4 = config.security.candidates.is_some()
        || !config.rules.security_codes.is_empty()
        || config
            .overrides
            .iter()
            .any(|entry| !entry.rules.security_codes.is_empty());
    Ok(())
}

fn mixed_security_message(old: &str, new: &str) -> String {
    format!(
        "Cannot mix legacy security setting `{old}` with v4 security setting `{new}`. \
         Use either the legacy v3 security settings (`security-sink`, \
         `security-client-server-leak`, `security.categories`) or the v4 security settings \
         (`security-sinks`, `server-leaks`, per-code security rules, `security.candidates`), \
         not both"
    )
}

fn first_legacy_security_setting(value: &Value) -> Option<String> {
    if value
        .get("security")
        .and_then(|s| s.get("categories"))
        .is_some_and(|v| !v.is_null())
    {
        return Some("security.categories".to_owned());
    }
    if let Some(rules) = value.get("rules").and_then(Value::as_object)
        && let Some(key) = rules.keys().find(|key| is_legacy_security_rule_key(key))
    {
        return Some(format!("rules.{key}"));
    }
    if let Some(overrides) = value.get("overrides").and_then(Value::as_array) {
        for (index, item) in overrides.iter().enumerate() {
            if let Some(rules) = item.get("rules").and_then(Value::as_object)
                && let Some(key) = rules.keys().find(|key| is_legacy_security_rule_key(key))
            {
                return Some(format!("overrides[{index}].rules.{key}"));
            }
        }
    }
    None
}

fn first_v4_security_setting(value: &Value) -> Option<String> {
    if value
        .get("security")
        .and_then(|s| s.get("candidates"))
        .is_some_and(|v| !v.is_null())
    {
        return Some("security.candidates".to_owned());
    }
    if let Some(rules) = value.get("rules").and_then(Value::as_object)
        && let Some(key) = rules.keys().find(|key| is_v4_security_rule_name(key))
    {
        return Some(format!("rules.{key}"));
    }
    if let Some(overrides) = value.get("overrides").and_then(Value::as_array) {
        for (index, item) in overrides.iter().enumerate() {
            if let Some(rules) = item.get("rules").and_then(Value::as_object)
                && let Some(key) = rules.keys().find(|key| is_v4_security_rule_name(key))
            {
                return Some(format!("overrides[{index}].rules.{key}"));
            }
        }
    }
    None
}

/// Rename each accepted rule name in `rules` and `overrides[].rules` to the
/// severity key of the rule, and expand v4 security groups to per-code entries.
///
/// # Errors
///
/// Returns a message for two names of one rule with different severities, a
/// boundary code without the other two boundary keys, an invalid severity on a
/// v4 security rule, or mixed legacy and v4 security settings.
pub fn canonicalize_rule_keys(value: &mut Value) -> Result<(), String> {
    check_mixed_security_config(value)?;
    if let Some(rules) = value.get_mut("rules") {
        canonicalize_rules_object(rules, "rules")?;
    }
    if let Some(overrides) = value.get_mut("overrides").and_then(Value::as_array_mut) {
        for (index, item) in overrides.iter_mut().enumerate() {
            if let Some(rules) = item.get_mut("rules") {
                canonicalize_rules_object(rules, &format!("overrides[{index}].rules"))?;
            }
        }
    }
    Ok(())
}

/// Extract canonical per-code v4 security severities from a canonicalized
/// `rules` JSON object.
///
/// # Errors
///
/// Returns a message when a security code entry has an invalid severity value.
pub fn extract_security_codes(rules: Option<&Value>) -> Result<BTreeMap<String, Severity>, String> {
    let mut codes = BTreeMap::new();
    let Some(map) = rules.and_then(Value::as_object) else {
        return Ok(codes);
    };
    for (name, value) in map {
        if !is_security_rule_code(name) {
            continue;
        }
        let severity = serde_json::from_value::<Severity>(value.clone()).map_err(|_| {
            format!("invalid severity for rules.{name}: expected \"error\", \"warn\", or \"off\"")
        })?;
        codes.insert(name.clone(), severity);
    }
    Ok(codes)
}

/// Read one `rules` object. Each accepted name of a rule sets that rule.
///
/// # Errors
///
/// Returns a message for two names of one rule with different severities, a
/// boundary code without the other two boundary keys, mixed legacy and v4
/// security keys, or an invalid value.
pub fn partial_rules_from_value(rules: &Value) -> Result<PartialRulesConfig, String> {
    let mut rules = rules.clone();
    canonicalize_rules_object(&mut rules, "rules")?;
    let security_codes = extract_security_codes(Some(&rules))?;
    let mut partial: PartialRulesConfig =
        serde_json::from_value(rules).map_err(|e| e.to_string())?;
    partial.security_codes = security_codes;
    Ok(partial)
}

/// The severity key of an accepted rule name, or `None` for an unknown name.
#[must_use]
pub fn rule_severity_key(name: &str) -> Option<String> {
    if BOUNDARY_CODES.contains(&name) {
        return Some(BOUNDARY_KEY.to_owned());
    }
    // Serde knows every alias of a field. A round trip through the partial
    // rules gives the field name, so this list never drifts from the struct.
    let mut probe = Map::new();
    probe.insert(name.to_owned(), Value::String("off".to_owned()));
    let partial: PartialRulesConfig = serde_json::from_value(Value::Object(probe)).ok()?;
    let Value::Object(fields) = serde_json::to_value(partial).ok()? else {
        return None;
    };
    let mut keys = fields.into_iter().map(|(key, _)| key);
    let key = keys.next()?;
    keys.next().is_none().then_some(key)
}

fn canonicalize_rules_object(rules: &mut Value, context: &str) -> Result<(), String> {
    let Some(map) = rules.as_object_mut() else {
        return Ok(());
    };
    if let (Some(old), Some(new)) = (
        map.keys().find(|key| is_legacy_security_rule_key(key)),
        map.keys().find(|key| is_v4_security_rule_name(key)),
    ) {
        return Err(mixed_security_message(
            &format!("{context}.{old}"),
            &format!("{context}.{new}"),
        ));
    }

    let mut renamed = Map::with_capacity(map.len());
    // Severity key -> (first name, its value) for the conflict message.
    let mut seen: FxHashMap<String, (String, Value)> = FxHashMap::default();
    let mut boundary_names = Vec::new();
    let mut security_groups: Vec<(String, Severity)> = Vec::new();
    let mut security_codes: Vec<(String, Severity)> = Vec::new();

    for (name, value) in std::mem::take(map) {
        if is_security_rule_group(&name) || is_security_rule_code(&name) {
            let severity = serde_json::from_value::<Severity>(value).map_err(|_| {
                format!(
                    "invalid severity for {context}.{name}: expected \"error\", \"warn\", or \"off\""
                )
            })?;
            if is_security_rule_group(&name) {
                security_groups.push((name, severity));
            } else {
                security_codes.push((name, severity));
            }
            continue;
        }
        let key = rule_severity_key(&name);
        // Serde reports an invalid severity with the name that the user wrote.
        let parsed = serde_json::from_value::<Severity>(value.clone()).ok();
        let (Some(key), Some(severity)) = (key, parsed) else {
            renamed.insert(name, value);
            continue;
        };
        if key == BOUNDARY_KEY {
            boundary_names.push(name.clone());
        }
        if let Some((first, first_value)) = seen.get(&key) {
            let same =
                serde_json::from_value::<Severity>(first_value.clone()).ok() == Some(severity);
            if !same {
                return Err(conflict_message(
                    context,
                    (first, first_value),
                    (&name, &value),
                    &key,
                ));
            }
            continue;
        }
        seen.insert(key.clone(), (name, value.clone()));
        renamed.insert(key, value);
    }

    // Expand security groups before specific security codes so a specific code
    // always beats a group within the same object.
    expand_v4_security_rules(&mut renamed, security_groups, security_codes);

    check_boundary_set(context, &boundary_names)?;
    *map = renamed;
    Ok(())
}

fn expand_v4_security_rules(
    renamed: &mut Map<String, Value>,
    security_groups: Vec<(String, Severity)>,
    security_codes: Vec<(String, Severity)>,
) {
    for (group, severity) in security_groups {
        let severity_value = Value::String(severity.to_string());
        match group.as_str() {
            SECURITY_SINKS_GROUP => {
                for &code in SECURITY_SINK_CODES {
                    if severity == Severity::Off || !is_security_opt_in_code(code) {
                        renamed.insert(code.to_owned(), severity_value.clone());
                    }
                }
            }
            SERVER_LEAKS_GROUP => {
                for &code in SERVER_LEAK_CODES {
                    renamed.insert(code.to_owned(), severity_value.clone());
                }
            }
            _ => {}
        }
    }
    for (code, severity) in security_codes {
        renamed.insert(code, Value::String(severity.to_string()));
    }
}

fn conflict_message(
    context: &str,
    (first, first_value): (&str, &Value),
    (second, second_value): (&str, &Value),
    key: &str,
) -> String {
    let both =
        format!("{context}.{first} ({first_value}) and {context}.{second} ({second_value}) set");
    if key == BOUNDARY_KEY {
        return format!(
            "{both} different severities. In this version one severity covers \
             boundary-violation, boundary-coverage and boundary-call-violation. Set all three \
             to one value, or use a suppression comment to silence one boundary rule"
        );
    }
    format!("{both} one rule to two severities. Remove one of the two keys")
}

/// A boundary code changes the severity of all three boundary rules in this
/// version. Require all three keys, so that a config never changes a boundary
/// rule that it does not name.
fn check_boundary_set(context: &str, names: &[String]) -> Result<(), String> {
    let Some(code) = names
        .iter()
        .find(|name| BOUNDARY_CODES.contains(&name.as_str()))
    else {
        return Ok(());
    };
    let has = |wanted: &str| names.iter().any(|name| rule_of(name) == wanted);
    if has(BOUNDARY_KEY) && BOUNDARY_CODES.iter().all(|code| has(code)) {
        return Ok(());
    }
    Err(format!(
        "{context}.{code} is set, but in this version one severity covers \
         boundary-violation, boundary-coverage and boundary-call-violation. Set all three \
         to one value, or use a suppression comment to silence one boundary rule"
    ))
}

/// The boundary rule that a boundary name sets: its code, or
/// `boundary-violation` for the older key names.
fn rule_of(name: &str) -> &str {
    if BOUNDARY_CODES.contains(&name) {
        name
    } else {
        BOUNDARY_KEY
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn canonical(mut value: Value) -> Result<Value, String> {
        canonicalize_rule_keys(&mut value).map(|()| value)
    }

    #[test]
    fn report_codes_become_severity_keys() {
        let value = json!({
            "rules": {"unused-export": "off", "coverage-gap": "warn", "weakened-test": "error",
                      "missing-suppression-reason": "warn", "no-such-rule": "warn"},
            "overrides": [{"files": ["a.ts"], "rules": {"unused-file": "off"}}]
        });
        assert_eq!(
            canonical(value).unwrap(),
            json!({
                "rules": {"unused-exports": "off", "coverage-gaps": "warn", "weakened-tests": "error",
                          "require-suppression-reason": "warn", "no-such-rule": "warn"},
                "overrides": [{"files": ["a.ts"], "rules": {"unused-files": "off"}}]
            })
        );
    }

    #[test]
    fn two_names_with_one_severity_merge() {
        let value = json!({"rules": {"unused-exports": "warn", "unused-export": "warn"}});
        assert_eq!(
            canonical(value).unwrap(),
            json!({"rules": {"unused-exports": "warn"}})
        );
    }

    #[test]
    fn two_names_with_different_severities_fail() {
        let error = canonical(json!({"rules": {"unused-exports": "warn", "unused-export": "off"}}))
            .unwrap_err();
        assert!(
            error.contains(r#"rules.unused-exports ("warn") and rules.unused-export ("off")"#),
            "{error}"
        );
        let error = canonical(
            json!({"overrides": [{"rules": {"coverage-gaps": "warn", "coverage-gap": "off"}}]}),
        )
        .unwrap_err();
        assert!(
            error.starts_with("overrides[0].rules.coverage-gaps"),
            "{error}"
        );
    }

    #[test]
    fn boundary_codes_need_all_three_keys_with_one_severity() {
        let all = json!({"rules": {"boundary-violation": "warn", "boundary-coverage": "warn",
                                   "boundary-call-violation": "warn"}});
        assert_eq!(
            canonical(all).unwrap(),
            json!({"rules": {"boundary-violation": "warn"}})
        );
        let error = canonical(
            json!({"rules": {"boundary-violation": "warn", "boundary-coverage": "off",
                                               "boundary-call-violation": "warn"}}),
        )
        .unwrap_err();
        assert!(error.contains("one severity covers"), "{error}");
        let error = canonical(json!({"rules": {"boundary-call-violation": "off"}})).unwrap_err();
        assert!(error.contains("boundary-call-violation is set"), "{error}");
        assert_eq!(
            canonical(json!({"rules": {"boundary-violations": "off"}})).unwrap(),
            json!({"rules": {"boundary-violation": "off"}})
        );
    }

    #[test]
    fn a_partial_rules_object_reads_two_names_of_one_rule() {
        let rules = partial_rules_from_value(&json!({
            "unused-export": "off", "unused-exports": "off", "unused-files": "off",
            "boundary-violation": "warn", "boundary-coverage": "warn",
            "boundary-call-violation": "warn"
        }))
        .unwrap();
        assert_eq!(rules.unused_exports, Some(Severity::Off));
        assert_eq!(rules.unused_files, Some(Severity::Off));
        assert_eq!(rules.boundary_violation, Some(Severity::Warn));
    }

    #[test]
    fn an_invalid_severity_keeps_its_name_for_the_serde_error() {
        let value = json!({"rules": {"unused-exports": "warning", "unused-export": "warning"}});
        assert_eq!(canonical(value.clone()).unwrap(), value);
    }

    #[test]
    fn every_known_rule_name_has_a_severity_key() {
        for name in super::super::rules::KNOWN_RULE_NAMES {
            assert!(rule_severity_key(name).is_some(), "{name}");
        }
    }

    #[test]
    fn v4_complexity_aliases_canonicalize_and_check_conflicts() {
        let value = json!({
            "rules": {
                "high-cyclomatic-complexity": "warn",
                "high-cognitive-complexity": "off",
                "high-crap-score": "warn",
                "long-file": "off"
            },
            "overrides": [{
                "files": ["src/gen/**"],
                "rules": { "long-file": "warn" }
            }]
        });
        assert_eq!(
            canonical(value).unwrap(),
            json!({
                "rules": {
                    "complexity-cyclomatic": "warn",
                    "complexity-cognitive": "off",
                    "complexity-crap": "warn",
                    "complexity-file-lines": "off"
                },
                "overrides": [{
                    "files": ["src/gen/**"],
                    "rules": { "complexity-file-lines": "warn" }
                }]
            })
        );

        let conflict = canonical(json!({
            "rules": {
                "complexity-cyclomatic": "warn",
                "high-cyclomatic-complexity": "error"
            }
        }))
        .unwrap_err();
        assert!(
            conflict.contains("set one rule to two severities"),
            "{conflict}"
        );
    }

    #[test]
    fn v4_security_groups_expand_without_enabling_opt_in_and_specific_code_wins() {
        let expanded = canonical(json!({
            "rules": {
                "security-sinks": "warn",
                "sql-injection": "error",
                "dangerous-html": "off",
                "server-leaks": "warn",
                "server-only-import": "off"
            }
        }))
        .unwrap();
        let rules = expanded["rules"].as_object().unwrap();
        assert_eq!(rules["sql-injection"], "error");
        assert_eq!(rules["dangerous-html"], "off");
        assert_eq!(rules["ssrf"], "warn");
        assert_eq!(rules["client-server-leak"], "warn");
        assert_eq!(rules["server-only-import"], "off");
        // Group `security-sinks: "warn"` never enables opt-in rules.
        assert!(!rules.contains_key("hardcoded-secret"));
        assert!(!rules.contains_key("secret-to-network"));

        // Explicit `security-sinks: "off"` disables all 48 sink codes, while a
        // specific code in the same object still overrides it.
        let off_group = canonical(json!({
            "rules": {
                "security-sinks": "off",
                "hardcoded-secret": "error"
            }
        }))
        .unwrap();
        let off_rules = off_group["rules"].as_object().unwrap();
        assert_eq!(off_rules["sql-injection"], "off");
        assert_eq!(off_rules["secret-to-network"], "off");
        assert_eq!(off_rules["hardcoded-secret"], "error");
    }

    #[test]
    fn mixing_legacy_and_v4_security_settings_is_refused() {
        for config in [
            json!({"rules": {"security-sink": "warn", "security-sinks": "warn"}}),
            json!({"rules": {"security-sink": "warn", "sql-injection": "error"}}),
            json!({"rules": {"security-client-server-leak": "warn", "server-leaks": "warn"}}),
            json!({"rules": {"security-sinks": "warn"}, "security": {"categories": {"exclude": ["ssrf"]}}}),
            json!({"rules": {"security-sink": "warn"}, "security": {"candidates": ["security-sinks"]}}),
            json!({"security": {"categories": {"exclude": ["ssrf"]}, "candidates": ["security-sinks"]}}),
            json!({"rules": {"security-sink": "warn"}, "overrides": [{"files": ["a.ts"], "rules": {"sql-injection": "off"}}]}),
        ] {
            let err = canonical(config.clone()).unwrap_err();
            assert!(
                err.contains("Cannot mix legacy security setting"),
                "{config}: {err}"
            );
        }
    }
}
