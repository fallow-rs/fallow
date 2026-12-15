use super::rule_codes::{correct_rules, pin_severities};
use fallow_config::DuplicationConfig;
use serde_json::{Map, Value, json};

type Object = Map<String, Value>;

pub(super) fn embedded_baseline(
    mut value: Value,
) -> Result<fallow_config::RegressionBaseline, String> {
    if let Some(counts) = value.as_object_mut()
        && let Some(total) = counts.remove("totalIssues")
        && counts.insert("totalFindings".into(), total).is_some()
    {
        return Err("Conflicting totalIssues and totalFindings regression counts".into());
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

pub(super) fn upgrade(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(rules) = config.get_mut("rules") {
        super::security::remove_top_level_security_off(rules, notes);
        super::coverage::remove_top_level_coverage_off(rules, notes);
    }
    super::security::upgrade_security(config, effective, preserve, notes)?;
    if let Some(rules) = config.get_mut("rules") {
        correct_rules(rules, &effective["rules"], "rules", notes)?;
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
    super::config_names::to_v4(config)?;
    move_paths(config, notes)?;
    if let Some(value) = config
        .pointer("/regression/baseline")
        .filter(|v| !v.is_null())
    {
        let baseline = embedded_baseline(value.clone())?;
        let known = json!(baseline);
        if let Some(fields) = config["regression"]["baseline"].as_object()
            && let Some(key) = fields.keys().find(|k| {
                known.get(*k).is_none()
                    && !matches!(k.as_str(), "constantParameters" | "totalIssues")
            })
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
    upgrade_duplication(config, effective)?;
    Ok(())
}

pub(super) fn section<'a>(config: &'a mut Value, key: &str) -> Result<&'a mut Object, String> {
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{key} must be an object"))
}

fn move_paths(config: &mut Value, notes: &mut Vec<String>) -> Result<(), String> {
    for name in ["deadCode", "health", "dupes"] {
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
        let name = match name {
            "deadCode" => "dead_code",
            "dupes" => "duplication",
            _ => name,
        };
        if paths
            .insert(name.into(), path.clone())
            .is_some_and(|prior| prior != path)
        {
            return Err(format!("Conflicting paths for baselines.{name}"));
        }
        let command = if name == "dead_code" {
            "dead-code"
        } else {
            name
        };
        let file = path.as_str().unwrap_or("the baseline file");
        notes.push(format!(
            "audit.{old} moves to baselines.{name}. Both `fallow {command}` and bare `fallow` will compare against {file} and hide matching findings, as `fallow audit` does."
        ));
    }
    if config["audit"].as_object().is_some_and(Object::is_empty)
        && let Some(root) = config.as_object_mut()
    {
        root.remove("audit");
    }
    Ok(())
}

fn upgrade_duplication(config: &mut Value, effective: &Value) -> Result<(), String> {
    let mode = config["duplication"]["mode"].as_str();
    let implicit = mode.is_none();
    if matches!(mode, Some("exact" | "structural" | "loose")) {
        return Ok(());
    }
    if let Some(section) = config.get_mut("duplication").and_then(Value::as_object_mut)
        && section.get("threshold").and_then(Value::as_f64) == Some(0.0)
    {
        section.remove("threshold");
    }
    let duplication: DuplicationConfig = config
        .get("duplication")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let pin = effective
        .get("duplication")
        .unwrap_or_else(|| &effective["duplicates"])["threshold"]
        .as_f64()
        .is_some_and(|v| v > 0.0)
        || config.pointer("/baselines/duplication").is_some()
        || config["duplication"].get("ignoredClones").is_some()
        || !duplication.ignored_clones.is_empty()
        || duplication.threshold.is_some();
    let identifiers = duplication
        .normalization
        .ignore_identifiers
        .unwrap_or(false);
    if implicit && !pin && !identifiers {
        return Ok(());
    }
    let old = duplication.mode;
    let new = match old {
        fallow_config::DetectionMode::Loose => "loose",
        _ => "exact",
    };
    let section = section(config, "duplication")?;
    section.insert("mode".into(), new.into());
    if pin {
        section.entry("ignoreSymlinks").or_insert(false.into());
    }
    let resolved = fallow_config::ResolvedNormalization::resolve(old, &duplication.normalization);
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
                duplication
                    .normalization
                    .consistent_identifiers
                    .unwrap_or(false)
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrate(mut value: Value, preserve: bool) -> Result<Value, String> {
        let effective = value.clone();
        upgrade(&mut value, &effective, preserve, &mut Vec::new())?;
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
            let upgraded = migrate(json!({"duplication":old}), false).unwrap();
            assert_eq!(upgraded["duplication"], new, "{old}");
        }
    }

    #[test]
    fn gates_pin_an_implicit_mode() {
        for value in [
            json!({"duplication":{"ignoredClones":["dup:0123abcd0123abcd:2"]}}),
            json!({"duplication":{"threshold":0.1}}),
            json!({"baselines":{"duplication":"clones.json"}}),
            json!({"audit":{"dupesBaseline":"clones.json"}}),
        ] {
            assert_eq!(
                migrate(value, false).unwrap()["duplication"]["mode"],
                "exact"
            );
        }
        assert!(
            migrate(json!({"duplication":{"minLines":6}}), false).unwrap()["duplication"]
                .get("mode")
                .is_none()
        );
    }

    #[test]
    fn disabled_v3_threshold_does_not_become_a_zero_gate() {
        let result = migrate(
            json!({"duplication":{"threshold":0}, "regression":{}}),
            false,
        )
        .unwrap();
        assert_eq!(result, json!({"duplication":{}}));
    }

    #[test]
    fn preserve_rules_upgrades_keys_and_keeps_dynamic_defaults() {
        let value = json!({"rules":{"unused-export":"off","unused-files":"warn"}});
        let upgraded = migrate(value.clone(), true).unwrap();
        let rules = &upgraded["rules"];
        assert_eq!(rules["unused-export"], "off");
        assert!(rules.get("unused-exports").is_none());
        assert_eq!(rules["unused-file"], "warn");
        assert_eq!(rules["unused-type"], "error");
        assert_eq!(rules["unused-dev-dependency"], "warn");
        assert!(rules.get("security-sinks").is_none());
        assert!(rules.get("coverage-gaps").is_none());
        assert_eq!(
            upgraded["security"]["candidates"],
            json!(["security-sinks", "server-leaks"])
        );
        assert!(rules.get("private-type-leak").is_none());
        assert_eq!(
            migrate(value, false).unwrap(),
            json!({"rules":{"unused-export":"off","unused-file":"warn"}})
        );
    }

    #[test]
    fn migrate_boundary_severity_in_each_scope() {
        let config = json!({"rules":{"boundary-violation":"off"},
            "overrides":[{"files":["src/**"],"rules":{"boundary-violations":"error"}}]});
        let upgraded = migrate(config, false).unwrap();
        for code in [
            "boundary-violation",
            "boundary-coverage",
            "boundary-call-violation",
        ] {
            assert_eq!(upgraded["rules"][code], "off");
            assert_eq!(upgraded["overrides"][0]["rules"][code], "error");
        }
        assert_eq!(migrate(upgraded.clone(), false).unwrap(), upgraded);
    }

    #[test]
    fn conflicting_or_unknown_keys_require_review() {
        for value in [
            json!({"duplication":{"ignoredClones":["dup:12345678:2"]}}),
            json!({"rules":{"unused-exportss":"off","unused-exports":"error"}}),
            json!({"rules":{"unused-exportss":"off","unused-export":"error"}}),
            json!({"rules":{"no-such-rule-ever":"warn"}}),
            json!({"audit":{"healthBaseline":"a"},"baselines":{"health":"b"}}),
        ] {
            assert!(migrate(value.clone(), false).is_err(), "{value}");
        }
    }
}
