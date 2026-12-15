use fallow_config::{
    FallowConfig, PartialRulesConfig, closest_known_rule_name, is_known_rule_name,
};
use serde_json::{Map, Value, json};

use super::security::{remove_top_level_security_off, upgrade_security};

type Object = Map<String, Value>;

pub(super) fn upgrade(
    config: &mut Value,
    effective: &Value,
    settings: &FallowConfig,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let conflicts =
        fallow_engine::baseline::conflicting_audit_keys(&settings.baselines, &settings.audit);
    if !conflicts.is_empty() {
        return Err(conflicts.join("\n"));
    }
    if let Some(rules) = config.get_mut("rules") {
        correct_rules(rules, &effective["rules"], "rules", notes)?;
        remove_top_level_security_off(rules, notes);
    }
    if let Some(overrides) = config.get_mut("overrides").and_then(Value::as_array_mut) {
        for (index, item) in overrides.iter_mut().enumerate() {
            if let Some(rules) = item.get_mut("rules") {
                correct_rules(
                    rules,
                    &Value::Null,
                    &format!("overrides[{index}].rules"),
                    notes,
                )?;
            }
        }
    }
    if preserve {
        pin_severities(config, effective)?;
    } else {
        notes.push(
            "Rule defaults can change in v4. Use --preserve-v3-defaults to keep v3 defaults."
                .into(),
        );
    }
    upgrade_security(config, effective, preserve, notes)?;
    move_paths(config, notes)?;
    if let Some(baseline) = settings
        .regression
        .as_ref()
        .and_then(|r| r.baseline.as_ref())
    {
        let known = json!(baseline);
        if let Some(fields) = config["regression"]["baseline"].as_object()
            && let Some(key) = fields
                .keys()
                .find(|k| known.get(*k).is_none() && *k != "constantParameters")
        {
            return Err(format!(
                "Unknown count regression.baseline.{key}. Check this value before migration."
            ));
        }
        notes.push(
            "Use --regression-baseline fallow-regression.json with --fail-on-regression.".into(),
        );
    }
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .remove("regression");
    upgrade_duplicates(config, settings)?;
    Ok(())
}

fn correct_rules(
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
        .filter(|key| !is_known_rule_name(key))
        .cloned()
        .collect();
    for key in unknown {
        let suggested = closest_known_rule_name(&key).ok_or_else(|| {
            format!("Unknown rule {context}.{key}. Correct or remove it before migration.")
        })?;
        if rules.contains_key(suggested) || effective.get(suggested).is_some() {
            return Err(format!(
                "{context}.{key} conflicts with {suggested}. Choose one severity."
            ));
        }
        let severity = rules.remove(&key).ok_or("Missing rule")?;
        rules.insert(suggested.into(), severity);
        notes.push(format!("Unknown rule {context}.{key}. Suggested replacement: {suggested}. Check the severity before you write."));
    }
    // Serde also detects a collision between a suggestion and a valid alias.
    explicit_rules(rules, effective).map_err(|error| format!("{context}: {error}"))?;
    Ok(())
}

fn section<'a>(config: &'a mut Value, key: &str) -> Result<&'a mut Object, String> {
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{key} must be an object"))
}

fn explicit_rules(
    rules: &Object,
    effective: &Value,
) -> Result<PartialRulesConfig, serde_json::Error> {
    // `effective` names each rule by its key, `rules` as the user wrote it.
    let mut all = Map::new();
    for source in [effective.as_object(), Some(rules)].into_iter().flatten() {
        let partial = fallow_config::partial_rules_from_value(&Value::Object(source.clone()))
            .map_err(<serde_json::Error as serde::de::Error>::custom)?;
        if let Value::Object(keys) = json!(partial) {
            all.extend(keys);
        }
    }
    serde_json::from_value(Value::Object(all))
}

pub(super) fn pin_severities(config: &mut Value, effective: &Value) -> Result<(), String> {
    let rules = section(config, "rules")?;
    let explicit = json!(explicit_rules(rules, &effective["rules"]).map_err(|e| e.to_string())?);
    // The target binary can have different rule defaults.
    let defaults: Object = serde_json::from_str(include_str!("v3-severities.json"))
        .map_err(|error| error.to_string())?;
    for (name, severity) in defaults {
        // Skip dynamic or command-promoted rules:
        // - `private-type-leaks` changes with `--type-aware`.
        // - `security-sink` and `security-client-server-leak` are promoted from
        //   `off` to `warn` under `fallow security` in v3, while v4 keeps an
        //   explicit `off` disabled.
        let skipped = matches!(
            name.as_str(),
            "private-type-leaks" | "security-sink" | "security-client-server-leak"
        );
        if !skipped && explicit.get(&name).is_none() {
            rules.entry(name).or_insert(severity);
        }
    }
    Ok(())
}

fn move_paths(config: &mut Value, notes: &mut Vec<String>) -> Result<(), String> {
    for (name, v4_name, command) in [
        ("deadCode", "dead_code", "fallow dead-code"),
        ("health", "health", "fallow health"),
        ("dupes", "duplication", "fallow dupes"),
    ] {
        let old = format!("{name}Baseline");
        let Some(path) = config
            .get_mut("audit")
            .and_then(Value::as_object_mut)
            .and_then(|audit| audit.remove(&old))
        else {
            continue;
        };
        if path.is_null() {
            continue;
        }
        let paths = section(config, "baselines")?;
        if paths
            .insert(name.into(), path.clone())
            .is_some_and(|prior| prior != path)
        {
            return Err(format!("Conflicting paths for baselines.{name}"));
        }
        let file = path.as_str().unwrap_or("the baseline file");
        notes.push(format!(
            "audit.{old} moves to baselines.{v4_name}. This changes reports: `{command}` and the bare `fallow` run now also compare against {file} and hide its findings, as `fallow audit` does."
        ));
    }
    if config["audit"].as_object().is_some_and(Object::is_empty)
        && let Some(root) = config.as_object_mut()
    {
        root.remove("audit");
    }
    Ok(())
}

fn upgrade_duplicates(config: &mut Value, settings: &FallowConfig) -> Result<(), String> {
    let dupes = &settings.duplicates;
    let mode = config["duplicates"]["mode"].as_str();
    let implicit = mode.is_none();
    if matches!(mode, Some("exact" | "structural" | "loose")) {
        return Ok(());
    }
    if let Some(section) = config.get_mut("duplicates").and_then(Value::as_object_mut)
        && section.get("threshold").and_then(Value::as_f64) == Some(0.0)
    {
        section.remove("threshold");
    }
    let pin = settings.baselines.dupes.is_some()
        || settings.audit.dupes_baseline.is_some()
        || config["duplicates"].get("ignoredClones").is_some()
        || !dupes.ignored_clones.is_empty()
        || dupes.threshold > 0.0;
    let identifiers = dupes.normalization.ignore_identifiers.unwrap_or(false);
    if implicit && !pin && !identifiers {
        return Ok(());
    }
    let old = dupes.mode;
    let new = match old {
        fallow_config::DetectionMode::Semantic => "loose",
        _ => "exact",
    };
    let section = section(config, "duplicates")?;
    section.insert("mode".into(), new.into());
    if pin {
        section.insert("ignoreSymlinks".into(), dupes.ignore_symlinks.into());
    }
    let resolved = fallow_config::ResolvedNormalization::resolve(old, &dupes.normalization);
    if old == fallow_config::DetectionMode::Weak || new == "loose" || resolved.ignore_identifiers {
        let flags = section
            .entry("normalization")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("Expected normalization settings")?;
        if old == fallow_config::DetectionMode::Weak || new == "loose" {
            flags.insert(
                "ignoreStringValues".into(),
                resolved.ignore_string_values.into(),
            );
        }
        if new == "loose" {
            flags.insert(
                "ignoreNumericValues".into(),
                resolved.ignore_numeric_values.into(),
            );
        }
        if resolved.ignore_identifiers {
            flags.insert(
                "consistentIdentifiers".into(),
                resolved.consistent_identifiers.into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrate(mut value: Value, preserve: bool) -> Result<Value, String> {
        let config = serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
        let effective = value.clone();
        upgrade(&mut value, &effective, &config, preserve, &mut Vec::new())?;
        Ok(value)
    }

    #[test]
    fn modes_preserve_v3_normalization_and_explicit_exceptions() {
        for (old, new) in [
            (json!({"mode":"strict"}), json!({"mode":"exact"})),
            (json!({"mode":"mild"}), json!({"mode":"exact"})),
            (
                json!({"mode":"weak"}),
                json!({"mode":"exact","normalization":{"ignoreStringValues":true}}),
            ),
            (
                json!({"mode":"weak","normalization":{"ignoreStringValues":false}}),
                json!({"mode":"exact","normalization":{"ignoreStringValues":false}}),
            ),
            (
                json!({"mode":"semantic"}),
                json!({"mode":"loose","normalization":{
                    "consistentIdentifiers":false,"ignoreNumericValues":true,"ignoreStringValues":true
                }}),
            ),
            (
                json!({"mode":"semantic","normalization":{"consistentIdentifiers":true,"ignoreNumericValues":false}}),
                json!({"mode":"loose","normalization":{"consistentIdentifiers":true,"ignoreNumericValues":false,"ignoreStringValues":true}}),
            ),
        ] {
            let upgraded = migrate(json!({"duplicates":old}), false).unwrap();
            assert_eq!(upgraded["duplicates"], new, "{old}");
        }
    }

    #[test]
    fn gates_pin_an_implicit_mode() {
        for value in [
            json!({"duplicates":{"ignoredClones":["dup:0123abcd:2"]}}),
            json!({"duplicates":{"threshold":0.1}}),
            json!({"baselines":{"dupes":"clones.json"}}),
            json!({"audit":{"dupesBaseline":"clones.json"}}),
        ] {
            assert_eq!(
                migrate(value, false).unwrap()["duplicates"]["mode"],
                "exact"
            );
        }
        assert!(
            migrate(json!({"duplicates":{"minLines":6}}), false).unwrap()["duplicates"]
                .get("mode")
                .is_none()
        );
    }

    #[test]
    fn disabled_v3_threshold_does_not_become_a_zero_gate() {
        let result = migrate(
            json!({"duplicates":{"threshold":0}, "regression":{}}),
            false,
        )
        .unwrap();
        assert_eq!(result, json!({"duplicates":{}}));
    }

    #[test]
    fn preserve_rules_respects_aliases_and_dynamic_defaults() {
        let value = json!({"rules":{"unused-export":"off","unused-files":"warn"}});
        let upgraded = migrate(value.clone(), true).unwrap();
        let rules = &upgraded["rules"];
        assert_eq!(rules["unused-export"], "off");
        assert!(rules.get("unused-exports").is_none());
        assert_eq!(rules["unused-files"], "warn");
        assert_eq!(rules["unused-types"], "error");
        assert_eq!(rules["unused-dev-dependencies"], "warn");
        assert!(rules.get("security-sink").is_none());
        assert!(rules.get("security-client-server-leak").is_none());
        assert!(rules.get("private-type-leaks").is_none());
        assert_eq!(
            upgraded["security"]["candidates"],
            json!(["security-sinks", "server-leaks"])
        );
        assert_eq!(migrate(value.clone(), false).unwrap(), value);
    }

    #[test]
    fn legacy_top_level_security_off_is_removed_while_overrides_and_enabled_rules_stay() {
        let mut value = json!({
            "rules": {
                "security-sink": "off",
                "security-client-server-leak": "warn"
            },
            "overrides": [{
                "files": ["src/gen/**"],
                "rules": {
                    "security-sink": "off",
                    "security-client-server-leak": "off"
                }
            }]
        });
        let config = serde_json::from_value(value.clone()).unwrap();
        let effective = value.clone();
        let mut notes = Vec::new();
        upgrade(&mut value, &effective, &config, true, &mut notes).unwrap();
        assert!(value["rules"].get("security-sink").is_none());
        assert_eq!(value["rules"]["security-client-server-leak"], "warn");
        assert_eq!(value["overrides"][0]["rules"]["security-sink"], "off");
        assert_eq!(
            value["overrides"][0]["rules"]["security-client-server-leak"],
            "off"
        );
        assert!(
            notes
                .iter()
                .any(|note| note.contains("Removed top-level rules.security-sink: \"off\"")),
            "{notes:?}"
        );
    }

    #[test]
    fn conflicting_or_unknown_keys_require_review() {
        for value in [
            json!({"rules":{"unused-exportss":"off","unused-exports":"error"}}),
            json!({"rules":{"unused-exportss":"off","unused-export":"error"}}),
            json!({"rules":{"no-such-rule-ever":"warn"}}),
            json!({"audit":{"healthBaseline":"a"},"baselines":{"health":"b"}}),
        ] {
            assert!(migrate(value.clone(), false).is_err(), "{value}");
        }
    }
}
