//! The v4 spellings of config keys that v3 also accepts.
//!
//! v4 renames `dupes` and `duplicates` to `duplication`, and
//! `baselines.deadCode` to `baselines.dead_code`. v3 reads both
//! spellings: each config source maps a v4 key to its v3 key before
//! `extends` merges the sources and before serde reads the result.

use serde_json::{Map, Value};

/// A config key with a v4 name. `parent` is the path of the object that
/// holds the key, from the config root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V4KeyName {
    /// The path of the object that holds the key.
    pub parent: &'static [&'static str],
    /// The v3 name of the key.
    pub v3: &'static str,
    /// The v4 name of the key.
    pub v4: &'static str,
}

/// Each config key that has a different name in v4.
pub const V4_KEY_NAMES: &[V4KeyName] = &[
    V4KeyName {
        parent: &["audit"],
        v3: "failOnWarnings",
        v4: "failOnFindings",
    },
    V4KeyName {
        parent: &[],
        v3: "duplicates",
        v4: "duplication",
    },
    V4KeyName {
        parent: &["audit"],
        v3: "dupes",
        v4: "duplication",
    },
    V4KeyName {
        parent: &["production"],
        v3: "dupes",
        v4: "duplication",
    },
    V4KeyName {
        parent: &["baselines"],
        v3: "dupes",
        v4: "duplication",
    },
    V4KeyName {
        parent: &["baselines"],
        v3: "deadCode",
        v4: "dead_code",
    },
];

impl V4KeyName {
    fn path(&self, name: &str) -> String {
        let mut parts = self.parent.to_vec();
        parts.push(name);
        parts.join(".")
    }
}

fn parent_ref<'a>(config: &'a Value, parent: &[&str]) -> Option<&'a Map<String, Value>> {
    parent
        .iter()
        .try_fold(config, |value, key| value.get(*key))?
        .as_object()
}

/// True when one config source uses a v4 key name.
#[must_use]
pub fn has_v4_key_names(config: &Value) -> bool {
    V4_KEY_NAMES.iter().any(|name| {
        parent_ref(config, name.parent).is_some_and(|object| object.contains_key(name.v4))
    })
}

fn parent_object<'a>(config: &'a mut Value, parent: &[&str]) -> Option<&'a mut Map<String, Value>> {
    parent
        .iter()
        .try_fold(config, |value, key| value.get_mut(*key))?
        .as_object_mut()
}

/// Map each v4 key name in one config source to its v3 name.
///
/// # Errors
///
/// Returns a message when the source sets a key in both spellings.
pub fn accept_v4_key_names(config: &mut Value, source: &str) -> Result<(), String> {
    // v4 moves each `audit.*Baseline` path to `baselines`. A v3 config that
    // sets both keys to different files gets a warning, and `baselines`
    // wins. A source that uses the v4 key has no such v3 history to keep.
    for (v4, audit) in [
        ("duplication", "dupesBaseline"),
        ("dead_code", "deadCodeBaseline"),
    ] {
        let new = config.pointer(&format!("/baselines/{v4}"));
        let old = config.pointer(&format!("/audit/{audit}"));
        if let (Some(new), Some(old)) = (new, old)
            && !old.is_null()
            && new != old
        {
            return Err(format!(
                "{source} sets `baselines.{v4}` and `audit.{audit}` to different files. Keep `baselines.{v4}` and remove `audit.{audit}`."
            ));
        }
    }
    for name in V4_KEY_NAMES {
        let Some(object) = parent_object(config, name.parent) else {
            continue;
        };
        let Some(value) = object.remove(name.v4) else {
            continue;
        };
        if name.v4 == "failOnFindings" && object.get(name.v3) == Some(&value) {
            continue;
        }
        if object.contains_key(name.v3) {
            return Err(format!(
                "{source} sets both `{}` and `{}`, which are the same setting. Keep `{}` to support every v3 version, or `{}` for v3.59 and later and v4.",
                name.path(name.v3),
                name.path(name.v4),
                name.path(name.v3),
                name.path(name.v4),
            ));
        }
        object.insert(name.v3.to_owned(), value);
    }
    Ok(())
}

/// Remove settings for v4 features that v3 cannot enforce.
pub fn ignore_v4_settings(config: &mut Value, warn: bool) {
    if let Some(audit) = config.get_mut("audit").and_then(Value::as_object_mut) {
        audit.remove("worsenedTolerance");
    }
    let mut ignored = std::collections::BTreeSet::new();
    let mut remove = |item: &mut Value| {
        if let Some(rules) = item.get_mut("rules").and_then(Value::as_object_mut) {
            for &code in super::rule_keys::V4_ONLY {
                if rules.remove(code).is_some() {
                    ignored.insert(code);
                }
            }
        }
    };
    remove(config);
    if let Some(items) = config.get_mut("overrides").and_then(Value::as_array_mut) {
        for item in items {
            remove(item);
        }
    }
    if warn && !ignored.is_empty() {
        tracing::warn!(
            "These rules apply only in Fallow v4 and have no effect in v3: {}",
            ignored.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
}

/// Map a v4 `duplicates.mode` value of a merged config to the v3 mode with
/// the same result.
///
/// v4 `exact` is v3 `mild`, and v4 `loose` is v3 `semantic`. In v4, an
/// unset `normalization.consistentIdentifiers` means `true`. The map sets it
/// only when the mode of the config ignores identifiers, so a `--mode` flag
/// that overrides the config keeps the v3 default. The map runs after
/// `extends` merges the sources, so an inherited explicit value stays.
pub fn accept_v4_duplication_mode(config: &mut Value) {
    let Some(duplicates) = config.get_mut("duplicates").and_then(Value::as_object_mut) else {
        return;
    };
    let (v3_mode, ignores_identifiers_by_default) =
        match duplicates.get("mode").and_then(Value::as_str) {
            Some("exact") => ("mild", false),
            Some("loose") => ("semantic", true),
            _ => return,
        };
    duplicates.insert("mode".into(), v3_mode.into());
    let flags = duplicates
        .entry("normalization")
        .or_insert_with(|| Value::Object(Map::new()));
    let ignores_identifiers = flags
        .get("ignoreIdentifiers")
        .and_then(Value::as_bool)
        .unwrap_or(ignores_identifiers_by_default);
    if ignores_identifiers && let Some(flags) = flags.as_object_mut() {
        // serde reads `null` as unset, like an absent key.
        let consistent = flags.entry("consistentIdentifiers").or_insert(Value::Null);
        if consistent.is_null() {
            *consistent = Value::Bool(true);
        }
    }
}

/// Add the v4 mode names to the schema of the v3 detection mode.
#[cfg(feature = "schema")]
pub(super) fn detection_mode_schema(schema: &mut schemars::Schema) {
    if let Some(modes) = schema.get_mut("oneOf").and_then(Value::as_array_mut) {
        modes.push(serde_json::json!({
            "description": "The v4 name of `mild`. An unset `normalization.consistentIdentifiers` means `true`.",
            "type": "string",
            "const": "exact"
        }));
        modes.push(serde_json::json!({
            "description": "The v4 name of `semantic`. An unset `normalization.consistentIdentifiers` means `true`.",
            "type": "string",
            "const": "loose"
        }));
    }
}

/// Add a schema property for each v4 key name of the object at `parent`.
/// The property has the schema of the v3 key.
#[cfg(feature = "schema")]
fn add_v4_properties(schema: &mut schemars::Schema, parent: &[&str]) {
    let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    for name in V4_KEY_NAMES.iter().filter(|name| name.parent == parent) {
        let Some(mut property) = properties.get(name.v3).cloned() else {
            continue;
        };
        if let Some(fields) = property.as_object_mut() {
            // A tool that writes schema defaults must not set both keys.
            fields.remove("default");
            fields.insert(
                "description".into(),
                format!(
                    "The v4 name of `{}`. It takes the same value. Set one of the two keys: a config source that sets both fails to load.",
                    name.path(name.v3)
                )
                .into(),
            );
        }
        properties.insert(name.v4.to_owned(), property);
    }
}

#[cfg(feature = "schema")]
pub(super) fn root_schema(schema: &mut schemars::Schema) {
    add_v4_properties(schema, &[]);
}

#[cfg(feature = "schema")]
pub(super) fn audit_schema(schema: &mut schemars::Schema) {
    add_v4_properties(schema, &["audit"]);
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert("worsenedTolerance".into(),serde_json::json!({
            "description":"Version 4 margins for worsened health findings. Version 3 ignores these settings.",
            "type":["object","null"],
            "properties":{
                "cyclomatic":{"type":"integer","minimum":0,"maximum":u16::MAX},
                "cognitive":{"type":"integer","minimum":0,"maximum":u16::MAX},
                "lines":{"type":"integer","minimum":0,"maximum":u32::MAX}
            },
            "additionalProperties":false
        }));
    }
}

#[cfg(feature = "schema")]
pub(super) fn production_schema(schema: &mut schemars::Schema) {
    add_v4_properties(schema, &["production"]);
}

#[cfg(feature = "schema")]
pub(super) fn baselines_schema(schema: &mut schemars::Schema) {
    add_v4_properties(schema, &["baselines"]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn v4_names_map_to_v3_names() {
        let mut config = json!({
            "duplication": {"minLines": 6},
            "audit": {"duplication": false},
            "production": {"duplication": true},
            "baselines": {"duplication": "b.json", "dead_code": "d.json"},
        });
        assert!(has_v4_key_names(&config));
        accept_v4_key_names(&mut config, "config").unwrap();
        assert!(!has_v4_key_names(&config));
        assert_eq!(
            config,
            json!({
                "duplicates": {"minLines": 6},
                "audit": {"dupes": false},
                "production": {"dupes": true},
                "baselines": {"dupes": "b.json", "deadCode": "d.json"},
            })
        );
    }

    #[test]
    fn both_spellings_in_one_source_are_refused() {
        for mut config in [
            json!({"duplicates": {}, "duplication": {}}),
            json!({"audit": {"dupes": true, "duplication": false}}),
            json!({"production": {"dupes": true, "duplication": true}}),
        ] {
            let error = accept_v4_key_names(&mut config, "fallow.json").unwrap_err();
            assert!(error.contains("sets both"), "{error}");
        }
    }

    #[test]
    fn v4_modes_map_to_v3_modes_with_the_v4_default() {
        let map = |duplicates: Value| {
            let mut config = json!({ "duplicates": duplicates });
            accept_v4_duplication_mode(&mut config);
            config["duplicates"].take()
        };
        assert_eq!(
            map(json!({"mode": "loose"})),
            json!({"mode": "semantic", "normalization": {"consistentIdentifiers": true}})
        );
        assert_eq!(
            map(json!({"mode": "exact", "normalization": {"ignoreIdentifiers": true}})),
            json!({"mode": "mild", "normalization": {"ignoreIdentifiers": true, "consistentIdentifiers": true}})
        );
        // A `--mode` flag can turn identifiers on later. It keeps the v3 default.
        assert_eq!(
            map(json!({"mode": "exact"})),
            json!({"mode": "mild", "normalization": {}})
        );
        assert_eq!(
            map(json!({"mode": "loose", "normalization": {"consistentIdentifiers": false}})),
            json!({"mode": "semantic", "normalization": {"consistentIdentifiers": false}})
        );
        assert_eq!(
            map(json!({"mode": "loose", "normalization": {"consistentIdentifiers": null}})),
            json!({"mode": "semantic", "normalization": {"consistentIdentifiers": true}})
        );
        assert_eq!(map(json!({"mode": "weak"})), json!({"mode": "weak"}));
    }

    #[test]
    fn a_v4_baseline_key_and_a_different_audit_path_are_refused() {
        let mut config =
            json!({"baselines": {"duplication": "a.json"}, "audit": {"dupesBaseline": "b.json"}});
        let error = accept_v4_key_names(&mut config, "fallow.json").unwrap_err();
        assert!(error.contains("different files"), "{error}");
        let mut config =
            json!({"baselines": {"dead_code": "a.json"}, "audit": {"deadCodeBaseline": "b.json"}});
        assert!(accept_v4_key_names(&mut config, "fallow.json").is_err());
        let mut config =
            json!({"baselines": {"duplication": "a.json"}, "audit": {"dupesBaseline": "a.json"}});
        accept_v4_key_names(&mut config, "fallow.json").unwrap();
        assert_eq!(config["baselines"]["dupes"], "a.json");
        // The v3 spelling keeps its v3 warning.
        let mut config =
            json!({"baselines": {"dupes": "a.json"}, "audit": {"dupesBaseline": "b.json"}});
        accept_v4_key_names(&mut config, "fallow.json").unwrap();
    }

    #[test]
    fn the_boolean_production_form_is_kept() {
        let mut config = json!({"production": true});
        accept_v4_key_names(&mut config, "config").unwrap();
        assert_eq!(config, json!({"production": true}));
    }
}
