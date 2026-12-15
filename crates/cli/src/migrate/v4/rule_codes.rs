//! Rule keys of the v4 config. In v4 each rule key is the report code of the
//! rule, for example `unused-export` for the v3 key `unused-exports`.

use fallow_config::KNOWN_RULE_NAMES;
use fallow_types::issue_meta::ISSUE_KIND_META;
use serde_json::{Map, Value};

type Object = Map<String, Value>;

/// The v3 keys whose report code changes in v4.
const RENAMED_CODES: [(&str, &str); 2] = [
    ("coverage-gaps", "coverage-gap"),
    ("weakened-tests", "weakened-test"),
];

/// The v4 keys for one v3 key. The first key is the main one. A v3 key that
/// sets more rules, such as `boundary-violation`, gives one key per rule.
fn v4_keys(key: &str) -> Vec<&str> {
    if let Some((_, new)) = RENAMED_CODES.iter().find(|(old, _)| *old == key) {
        return vec![new];
    }
    let codes: Vec<&str> = ISSUE_KIND_META
        .iter()
        .filter(|meta| meta.config_key == Some(key))
        .map(|meta| meta.code)
        .collect();
    if codes.is_empty() { vec![key] } else { codes }
}

/// The v4 report code of a v3 report code.
pub(super) fn v4_code(code: &'static str) -> &'static str {
    RENAMED_CODES
        .iter()
        .find(|(old, _)| *old == code)
        .map_or(code, |(_, new)| new)
}

/// The report codes of the boundary rules, which share one v3 key.
pub(super) fn boundary_codes() -> Vec<&'static str> {
    v4_keys(BOUNDARY_KEY)
}

/// The v3 key that sets the severity of all three boundary rules.
const BOUNDARY_KEY: &str = "boundary-violation";

/// The main v4 key of a v3 rule key that v4 renames.
pub(super) fn v4_name(key: &str) -> Option<&'static str> {
    if let Some((_, new)) = RENAMED_CODES.iter().find(|(old, _)| *old == key) {
        return Some(new);
    }
    ISSUE_KIND_META
        .iter()
        .find(|meta| meta.config_key == Some(key) && meta.code != key)
        .map(|meta| meta.code)
}

/// How a v3 run reads a v4 key.
enum V3Key {
    Same,
    Renamed(&'static str),
    /// A key that a v3 key sets together with its main key.
    Extra,
}

fn v3_key(code: &str) -> V3Key {
    if let Some((old, _)) = RENAMED_CODES.iter().find(|(_, new)| *new == code) {
        return V3Key::Renamed(old);
    }
    for meta in ISSUE_KIND_META {
        let Some(key) = meta.config_key else { continue };
        if meta.code == code && key != code {
            return if v4_keys(key).first() == Some(&code) {
                V3Key::Renamed(key)
            } else {
                V3Key::Extra
            };
        }
    }
    V3Key::Same
}

/// Whether an extended config has keys that the v4 reader refuses or that
/// need a correction, so it must be migrated first.
pub(super) fn needs_upgrade(config: &Value) -> bool {
    let overrides = config["overrides"].as_array().into_iter().flatten();
    let mut rules = std::iter::once(&config["rules"]).chain(overrides.map(|item| &item["rules"]));
    let legacy = |key: &String| {
        v4_keys(key).first() != Some(&key.as_str())
            || (!KNOWN_RULE_NAMES.contains(&key.as_str()) && matches!(v3_key(key), V3Key::Same))
    };
    super::config_names::has_v3_names(config)
        || rules.any(|rules| {
            rules
                .as_object()
                .is_some_and(|rules| rules.keys().any(legacy))
        })
}

/// The rule objects of a config with their place: `rules` and each
/// `overrides[<index>].rules`.
fn rule_objects(config: &mut Value) -> Vec<(String, &mut Object)> {
    let Some(root) = config.as_object_mut() else {
        return Vec::new();
    };
    let mut objects = Vec::new();
    for (name, value) in root.iter_mut() {
        match name.as_str() {
            "rules" => objects.extend(value.as_object_mut().map(|o| (name.clone(), o))),
            "overrides" => objects.extend(
                value
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        let rules = item.get_mut("rules")?.as_object_mut()?;
                        Some((format!("overrides[{index}]"), rules))
                    }),
            ),
            _ => {}
        }
    }
    objects
}

/// The extra v4 keys of each rule object, which a v3 run does not read.
pub(super) type Extras = Vec<(String, Object)>;

/// Give each v4 key its v3 name, so that a repeat run can read the config.
/// Return the extra keys, which [`to_v4`] writes back.
pub(super) fn to_v3(config: &mut Value) -> Result<Extras, String> {
    let mut extras = Vec::new();
    for (place, rules) in rule_objects(config) {
        let mut renamed = Object::new();
        let mut extra = Object::new();
        for (key, value) in std::mem::take(rules) {
            let name = match v3_key(&key) {
                V3Key::Extra => {
                    extra.insert(key, value);
                    continue;
                }
                V3Key::Renamed(old) => old.to_owned(),
                V3Key::Same => key,
            };
            if renamed
                .insert(name.clone(), value.clone())
                .is_some_and(|prior| prior != value)
            {
                return Err(format!("Conflicting severities for rule {name}"));
            }
        }
        *rules = renamed;
        extras.push((place, extra));
    }
    Ok(extras)
}

/// Write each rule key as its v4 report code. A v3 key that sets more rules
/// sets each of them, except a rule that has its own key.
pub(super) fn to_v4(config: &mut Value, mut extras: Extras) -> Result<(), String> {
    for (place, rules) in rule_objects(config) {
        let explicit = extras
            .iter()
            .position(|(name, _)| *name == place)
            .map(|index| extras.swap_remove(index).1)
            .unwrap_or_default();
        let mut keys = Object::new();
        for (key, value) in std::mem::take(rules) {
            for (index, code) in v4_keys(&key).into_iter().enumerate() {
                if index > 0 && explicit.contains_key(code) {
                    continue;
                }
                if keys
                    .insert(code.to_owned(), value.clone())
                    .is_some_and(|prior| prior != value)
                {
                    return Err(format!("Conflicting severities for rule {code}"));
                }
            }
        }
        keys.extend(explicit);
        *rules = keys;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn v3_keys_become_report_codes() {
        let mut config = json!({
            "rules": {"unused-exports":"warn","coverage-gaps":"error","weakened-tests":"off",
                "require-suppression-reason":"warn","boundary-violation":"error",
                "complexity-cyclomatic":"warn"},
            "overrides": [{"files":["a"],"rules":{"unused-files":"off","boundary-violation":"warn"}}]
        });
        let original = config.clone();
        to_v4(&mut config, Vec::new()).unwrap();
        assert_eq!(
            config,
            json!({
                "rules": {"unused-export":"warn","coverage-gap":"error","weakened-test":"off",
                    "missing-suppression-reason":"warn","boundary-violation":"error",
                    "boundary-coverage":"error","boundary-call-violation":"error",
                    "complexity-cyclomatic":"warn"},
                "overrides": [{"files":["a"],"rules":{"unused-file":"off","boundary-violation":"warn",
                    "boundary-coverage":"warn","boundary-call-violation":"warn"}}]
            })
        );
        let mut again = config.clone();
        let extras = to_v3(&mut again).unwrap();
        assert_eq!(again, original);
        to_v4(&mut again, extras).unwrap();
        assert_eq!(again, config);
    }

    #[test]
    fn an_explicit_boundary_code_keeps_its_severity() {
        let mut config = json!({"rules":{"boundary-violation":"error","boundary-coverage":"off"}});
        let extras = to_v3(&mut config).unwrap();
        assert_eq!(config, json!({"rules":{"boundary-violation":"error"}}));
        to_v4(&mut config, extras).unwrap();
        assert_eq!(
            config,
            json!({"rules":{"boundary-violation":"error","boundary-coverage":"off",
                "boundary-call-violation":"error"}})
        );
    }

    #[test]
    fn a_base_config_with_v3_keys_needs_an_upgrade() {
        for value in [
            json!({"rules":{"unused-exports":"off"}}),
            json!({"overrides":[{"files":["a"],"rules":{"coverage-gaps":"off"}}]}),
            json!({"rules":{"no-such-rule":"off"}}),
            json!({"baselines":{"deadCode":"a.json"}}),
            json!({"workspaces":{"packages":["a/*"]}}),
        ] {
            assert!(needs_upgrade(&value), "{value}");
        }
        for value in [
            json!({"rules":{"unused-export":"off","boundary-coverage":"warn","weakened-test":"off"}}),
            json!({"rules":{"complexity-cyclomatic":"warn","boundary-violation":"error"}}),
            json!({"baselines":{"dead_code":"a.json"},"workspaces":{"patterns":["a/*"]}}),
        ] {
            assert!(!needs_upgrade(&value), "{value}");
        }
    }

    #[test]
    fn two_spellings_with_different_severities_conflict() {
        let mut config = json!({"rules":{"unused-exports":"warn","unused-export":"error"}});
        assert!(to_v3(&mut config).is_err());
    }
}
