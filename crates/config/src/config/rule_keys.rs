//! One key for each rule in a `rules` object of one config file.
//!
//! A rule has a severity key and one or more other accepted names: the report
//! code (`unused-export`) next to the older key (`unused-exports`). This
//! module renames every accepted name to the severity key of the rule before
//! the `extends` merge. A file that names one rule twice with different
//! severities is an error. A later file then overrides an earlier file for one
//! rule, whichever name each file uses.

use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use super::rules::{PartialRulesConfig, Severity};

/// The severity key that the three boundary rules share.
const BOUNDARY_KEY: &str = "boundary-violation";

/// Report codes of the boundary rules that have no severity key of their own.
pub(super) const BOUNDARY_CODES: [&str; 2] = ["boundary-coverage", "boundary-call-violation"];

/// Rename the rule keys of a local config file.
///
/// # Errors
///
/// Returns an error when one `rules` object sets one rule to two severities.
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
/// Returns an error when one `rules` object sets one rule to two severities.
pub(super) fn canonicalize_remote_value(
    value: &mut Value,
    display: &str,
) -> Result<(), miette::Report> {
    canonicalize_rule_keys(value)
        .map_err(|msg| miette::miette!("invalid remote config {display}: {msg}"))
}

/// Rename each accepted rule name in `rules` and `overrides[].rules` to the
/// severity key of the rule.
///
/// # Errors
///
/// Returns a message for two names of one rule with different severities, or
/// for a boundary code without the other two boundary keys.
pub(super) fn canonicalize_rule_keys(value: &mut Value) -> Result<(), String> {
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

/// The severity key of an accepted rule name, or `None` for an unknown name.
#[must_use]
fn rule_severity_key(name: &str) -> Option<String> {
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
    let mut renamed = Map::with_capacity(map.len());
    // Severity key -> (first name, severity) for the conflict message.
    let mut seen: FxHashMap<String, (String, Option<Severity>)> = FxHashMap::default();
    let mut boundary_names = Vec::new();
    for (name, severity) in std::mem::take(map) {
        let Some(key) = rule_severity_key(&name) else {
            renamed.insert(name, severity);
            continue;
        };
        if key == BOUNDARY_KEY {
            boundary_names.push(name.clone());
        }
        let parsed = serde_json::from_value::<Severity>(severity.clone()).ok();
        if let Some((first, first_severity)) = seen.get(&key) {
            if parsed.is_none() || *first_severity != parsed {
                return Err(conflict_message(context, first, &name, &key));
            }
            continue;
        }
        seen.insert(key.clone(), (name, parsed));
        renamed.insert(key, severity);
    }
    check_boundary_set(context, &boundary_names)?;
    *map = renamed;
    Ok(())
}

fn conflict_message(context: &str, first: &str, second: &str, key: &str) -> String {
    if key == BOUNDARY_KEY {
        return format!(
            "{context}.{first} and {context}.{second} set different severities. \
             In this version, boundary-violation, boundary-coverage and \
             boundary-call-violation share one severity. Set all three to the same value"
        );
    }
    format!(
        "{context}.{first} and {context}.{second} name the same rule with different \
         severities. Keep one key"
    )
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
        "{context}.{code} needs boundary-violation, boundary-coverage and \
         boundary-call-violation with the same severity. In this version the three \
         boundary rules share one severity"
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
            error.contains("rules.unused-exports and rules.unused-export"),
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
        assert!(error.contains("share one severity"), "{error}");
        let error = canonical(json!({"rules": {"boundary-call-violation": "off"}})).unwrap_err();
        assert!(error.contains("needs boundary-violation"), "{error}");
        assert_eq!(
            canonical(json!({"rules": {"boundary-violations": "off"}})).unwrap(),
            json!({"rules": {"boundary-violation": "off"}})
        );
    }

    #[test]
    fn every_known_rule_name_has_a_severity_key() {
        for name in super::super::rules::KNOWN_RULE_NAMES {
            assert!(rule_severity_key(name).is_some(), "{name}");
        }
    }
}
