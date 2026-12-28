//! Settings that v3 could turn on even when the project wrote off.

use super::support::{group_member_codes, replacement_rule_code};
use serde_json::Value;

pub(super) const SELECTABLE: &[&str] = &[
    "absent-component-prop",
    "constant-parameter",
    "deprecated-export-in-use",
    "unused-protected-class-member",
    "namespace-escape",
    "test-only-export",
];

pub(super) const DEPRECATED_NOTE: &str = "deprecated-export-in-use was off unless selected in v3. It now warns even on unselected runs. Even --preserve-v3-defaults leaves it unset because off would also silence explicit selections. If you never select this rule, you can set it to off.";

pub(super) const LOW_SIGNAL_NOTE: &str = "low-signal-test was off unless selected in v3. It now warns for empty tests, discarded assertions and duplicate table rows. Even --preserve-v3-defaults leaves it unset because off would also silence explicit selections. If you never select this rule, you can set it to off.";

fn canonical(name: &str) -> &str {
    replacement_rule_code(name).unwrap_or(name)
}

pub(super) fn private_leak_off(config: &Value) -> bool {
    config["rules"]["private-type-leak"] == "off"
}

/// Removing a local off would reveal an inherited value, even across a rename.
pub(super) fn check_inherited(local: &Value, parent: &Value) -> Result<(), String> {
    for (key, level) in local["rules"].as_object().into_iter().flatten() {
        let code = canonical(key);
        if level != "off"
            || !(SELECTABLE.contains(&code)
                || matches!(
                    key.as_str(),
                    "coverage-gap"
                        | "coverage-gaps"
                        | "security-sink"
                        | "security-client-server-leak"
                ))
        {
            continue;
        }
        if parent["rules"].as_object().is_some_and(|rules| {
            rules.keys().any(|name| {
                let inherited = canonical(name);
                code == inherited || group_member_codes(code).any(|member| member == inherited)
            })
        }) {
            return Err(format!(
                "Removing rules.{key} would expose an inherited value. Resolve the inherited rule settings before migration."
            ));
        }
    }
    Ok(())
}

pub(super) fn upgrade(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let left_unset = |code: &str| {
        preserve
            && effective["rules"]
                .as_object()
                .is_none_or(|rules| !rules.keys().any(|name| canonical(name) == code))
    };
    let mut explain_deprecated = left_unset("deprecated-export-in-use");
    let explain_low_signal = left_unset("low-signal-test");
    if let Some(rules) = config.get_mut("rules").and_then(Value::as_object_mut) {
        let disabled: Vec<_> = rules
            .iter()
            .filter(|(_, level)| *level == "off")
            .map(|(key, _)| key.clone())
            .collect();
        for key in disabled {
            let code = canonical(&key);
            if code == "private-type-leak" {
                notes.push("Kept rules.private-type-leak off for --type-aware. In v4 this also disables the rule when explicitly selected.".into());
                continue;
            }
            if code == "low-signal-test" {
                notes.push(format!("Kept rules.{key} off. In v4 this also disables the rule when explicitly selected."));
                continue;
            }
            if code != "coverage-gaps" && !SELECTABLE.contains(&code) {
                continue;
            }
            if rules
                .keys()
                .any(|name| name != &key && canonical(name) == code && rules[name] != "off")
            {
                return Err(format!(
                    "rules.{key} conflicts with {code}. Choose one severity."
                ));
            }
            rules.remove(&key);
            if code == "coverage-gaps" {
                notes.push(format!("Removed top-level rules.{key} set to off so --coverage-gaps still reports gaps at warn. Path overrides stay in effect."));
            } else {
                notes.push(format!("Removed top-level rules.{key} set to off so --only-rules {code} still runs it. Path overrides stay in effect."));
                explain_deprecated |= code == "deprecated-export-in-use";
            }
        }
    }
    if explain_deprecated {
        notes.push(DEPRECATED_NOTE.into());
    }
    if explain_low_signal {
        notes.push(LOW_SIGNAL_NOTE.into());
    }
    Ok(())
}
