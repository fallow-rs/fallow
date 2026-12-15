//! Resolve group levels independently in each object before inheritance.
use serde_json::{Map, Value};

pub(super) fn apply_sink_group(
    base_map: &mut Map<String, Value>,
    overlay_map: &Map<String, Value>,
) {
    if let Some(level) = overlay_map.get("security-sinks") {
        for code in ["hardcoded-secret", "secret-to-network"] {
            if base_map
                .get(code)
                .is_some_and(|level| level == "warn" || level == "error")
                && !overlay_map.contains_key(code)
            {
                base_map.insert(code.to_owned(), level.clone());
            }
        }
    }
}

pub(super) fn prepare(value: &mut Value, migrating: bool) -> miette::Result<()> {
    // The migrator needs the unexpanded keys and legacy category lists.
    if migrating {
        return Ok(());
    }
    if value
        .get("security")
        .is_some_and(|security| security.get("categories").is_some())
    {
        return Err(miette::miette!(
            "security.categories has been removed. Run fallow migrate v4 to move security selection into rules."
        ));
    }
    if let Some(rules) = value.get_mut("rules") {
        // Keep the group while merging so it can also set the severity
        // of opt-in rules enabled by a lower-priority config.
        let sinks = rules.get("security-sinks").cloned();
        super::rules::expand_groups(rules);
        if let Some(level) = sinks {
            rules["security-sinks"] = level;
        }
    }
    Ok(())
}

/// Dropping a promoted v3 off must not expose a parent severity.
pub(super) fn check_legacy_off(local: &Value, value: &Value) -> miette::Result<()> {
    for (legacy, group) in [
        ("coverage-gap", "coverage-gaps"),
        ("coverage-gaps", "coverage-gaps"),
        ("security-sink", "security-sinks"),
        ("security-client-server-leak", "server-leaks"),
    ] {
        if local["rules"][legacy] == "off"
            && value["rules"].as_object().is_some_and(|rules| {
                rules.keys().any(|key| {
                    key == legacy
                        || key == group
                        || (group == "coverage-gaps" && key == "coverage-gap")
                        || fallow_types::rules::Rule::from_code(key).is_some_and(|rule| {
                            fallow_types::rules::rule_group(group)
                                .is_some_and(|set| set.contains(rule))
                        })
                })
            })
        {
            return Err(miette::miette!(
                "Removing rules.{legacy} would expose an inherited value. Resolve the inherited rule settings before migration."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{ConfigOverride, FallowConfig, Severity};
    use fallow_types::rules::{RULE_GROUPS, Rule};
    use serde_json::json;

    #[test]
    fn code_beats_group_in_projects_and_overrides() -> serde_json::Result<()> {
        for &(name, members) in RULE_GROUPS {
            assert!(Rule::from_code(name).is_none());
            let first = members.iter().next().expect("group member");
            let code = first.descriptor().code;
            for rules in [
                json!({name:"error",code:"warn"}),
                json!({code:"warn",name:"error"}),
            ] {
                let project: FallowConfig = serde_json::from_value(json!({"rules":rules}))?;
                let overlay: ConfigOverride =
                    serde_json::from_value(json!({"files":["**"],"rules":rules}))?;
                let mut applied = crate::RulesConfig::default();
                applied.apply_partial(&overlay.rules);
                for member in members.iter() {
                    let expected = if member == first {
                        Severity::Warn
                    } else if member.requires_explicit_enable() {
                        Severity::Off
                    } else {
                        Severity::Error
                    };
                    for config in [&project.rules, &applied] {
                        assert_eq!(
                            config.severity_for_kind(member),
                            expected,
                            "{name} {member:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn group_changes_only_enabled_opt_ins() -> serde_json::Result<()> {
        let mut project: FallowConfig =
            serde_json::from_value(json!({"rules":{"hardcoded-secret":"warn"}}))?;
        for (level, expected) in [
            ("error", Severity::Error),
            ("off", Severity::Off),
            ("warn", Severity::Off),
        ] {
            let overlay: ConfigOverride =
                serde_json::from_value(json!({"files":["**"],"rules":{"security-sinks":level}}))?;
            project.rules.apply_partial(&overlay.rules);
            assert_eq!(
                project.rules.severity_for_kind(Rule::HardcodedSecret),
                expected
            );
            assert_eq!(
                project.rules.severity_for_kind(Rule::SecretToNetwork),
                Severity::Off
            );
        }
        Ok(())
    }
}
