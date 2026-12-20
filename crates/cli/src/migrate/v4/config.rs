use super::rule_codes::{correct_rules, pin_severities};
use super::support;
use serde_json::{Map, Value, json};

type Object = Map<String, Value>;

pub(super) fn embedded_baseline(mut value: Value) -> Result<support::RegressionBaseline, String> {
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
    }
    super::promoted::upgrade(config, effective, preserve, notes)?;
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
    upgrade_duplication(config, effective)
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

pub(super) fn move_paths(config: &mut Value, notes: &mut Vec<String>) -> Result<(), String> {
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

/// Pin the v3 duplication settings that a gate or a saved result depends on.
/// `effective` also has the inherited settings.
fn upgrade_duplication(config: &mut Value, effective: &Value) -> Result<(), String> {
    const V4_MODES: [&str; 3] = ["exact", "structural", "loose"];
    let v4_mode = |section: &Value| {
        let mode = section["mode"].as_str()?;
        V4_MODES.into_iter().find(|name| *name == mode)
    };
    if v4_mode(&config["duplication"]).is_some() {
        return Ok(());
    }
    if let Some(section) = config.get_mut("duplication").and_then(Value::as_object_mut)
        && section.get("threshold").and_then(Value::as_f64) == Some(0.0)
    {
        section.remove("threshold");
    }
    let mut inherited = effective.clone();
    super::config_names::to_v4(&mut inherited)?;
    let baseline = [&*config, &inherited]
        .iter()
        .any(|value| value.pointer("/baselines/duplication").is_some());
    let mut current = inherited["duplication"].take();
    let ignored = current.get("ignoredClones").is_some();
    // Strict v4 deserialization accepts only full keys. The caller has already
    // taken the short keys out of `config`, but not out of `effective`.
    if let Some(section) = current.as_object_mut().filter(|_| ignored) {
        let own = config.pointer("/duplication/ignoredClones").cloned();
        section.insert("ignoredClones".into(), own.unwrap_or_else(|| json!([])));
    }
    let settings = support::duplication_settings((!current.is_null()).then_some(&current))?;
    let unset = config.pointer("/duplication/mode").is_none()
        && config.pointer("/duplication/normalization/ignoreIdentifiers") != Some(&true.into());
    let pin = baseline || ignored || current["threshold"].as_f64().is_some_and(|v| v > 0.0);
    if !pin && unset {
        return Ok(());
    }
    let section = section(config, "duplication")?;
    if let Some(mode) = v4_mode(&current) {
        section.insert("mode".into(), mode.into());
    } else {
        pin_mode(section, &settings)?;
    }
    if pin && current["ignoreSymlinks"].is_null() {
        section.insert("ignoreSymlinks".into(), false.into());
    }
    Ok(())
}

fn pin_mode(
    section: &mut Object,
    duplication: &support::DuplicationSettings,
) -> Result<(), String> {
    let new = if duplication.mode == "loose" {
        "loose"
    } else {
        "exact"
    };
    let pin_strings = matches!(duplication.mode, "weak" | "loose");
    section.insert("mode".into(), new.into());
    let resolved = &duplication.resolved;
    if pin_strings || resolved.ignore_identifiers {
        let flags = section
            .entry("normalization")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("Expected normalization settings")?;
        if pin_strings {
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
                duplication.consistent_identifiers.into(),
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
    fn a_child_config_keeps_the_inherited_duplication_settings() {
        let upgrade = |mut child: Value, effective: Value| {
            upgrade_duplication(&mut child, &effective).unwrap();
            child["duplication"].take()
        };
        let child = json!({"duplication":{"threshold":5}});
        let merged = json!({"duplicates":{
            "threshold":5,"mode":"semantic","ignoreSymlinks":true
        }});
        let result = upgrade(child.clone(), merged);
        assert_eq!(result["mode"], "loose");
        assert!(result.get("ignoreSymlinks").is_none());
        let merged = json!({"duplication":{"threshold":5,"mode":"structural"}});
        assert_eq!(upgrade(child, merged)["mode"], "structural");
        // A gate in the parent config pins the settings of the child.
        for merged in [
            json!({"baselines":{"duplication":"clones.json"}}),
            json!({"duplication":{"ignoredClones":["dup:0123abcd0123abcd:2"]}}),
        ] {
            assert_eq!(upgrade(json!({}), merged)["ignoreSymlinks"], false);
        }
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
