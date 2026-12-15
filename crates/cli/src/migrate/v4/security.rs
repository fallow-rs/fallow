//! Security config migration for `fallow migrate v4`.
//!
//! Converts legacy v3 `security.categories` (`include`/`exclude`) and top-level
//! `"off"` settings on `security-sink` / `security-client-server-leak` into v4
//! per-code `rules` entries, and writes `security.candidates` only when
//! `--preserve-v3-defaults` is requested.

use fallow_types::security_rules::{
    SECURITY_SINKS_GROUP, SERVER_LEAKS_GROUP, is_security_opt_in_code, is_security_sink_code,
    is_server_leak_code, is_v4_security_rule_name,
};
use rustc_hash::FxHashSet;
use serde_json::{Map, Value, json};

type Object = Map<String, Value>;

/// Remove legacy v3 top-level `"off"` settings for the two security rules.
///
/// In v3, `fallow security` promotes top-level `"off"` to `"warn"`, while v4
/// keeps explicit `"off"` disabled. Removing a legacy top-level `"off"`
/// preserves the v3 command default. Path-level `overrides[].rules` stay.
pub(super) fn remove_top_level_security_off(value: &mut Value, notes: &mut Vec<String>) {
    let Some(rules) = value.as_object_mut() else {
        return;
    };
    for (v3_key, v4_key) in [
        ("security-sink", SECURITY_SINKS_GROUP),
        ("security-client-server-leak", SERVER_LEAKS_GROUP),
    ] {
        if rules.get(v3_key).and_then(Value::as_str) == Some("off") {
            rules.remove(v3_key);
            notes.push(format!(
                "Removed top-level rules.{v3_key}: \"off\". In v3, `fallow security` promotes \
                 top-level \"off\" to \"warn\", while v4 keeps \"off\" disabled. Removing it \
                 restores the command default; use `overrides[].rules.{v4_key}: \"off\"` to \
                 disable specific paths."
            ));
        }
    }
}

/// Migrate `security.categories` into v4 `rules` entries and, when `preserve`
/// is true, write `security.candidates` to pin v3 detection scope.
pub(super) fn upgrade_security(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(candidates) = config
        .get("security")
        .and_then(|s| s.get("candidates"))
        .and_then(Value::as_array)
    {
        for entry in candidates {
            let Some(name) = entry.as_str() else {
                return Err("security.candidates entries must be strings.".into());
            };
            if !is_v4_security_rule_name(name) {
                return Err(format!(
                    "Unknown security rule name `{name}` in security.candidates. Correct or remove it before migration."
                ));
            }
        }
    }

    let categories = config
        .get("security")
        .and_then(|s| s.get("categories"))
        .filter(|v| !v.is_null())
        .cloned();

    let surviving_included = if let Some(categories) = categories {
        let migrated = migrate_categories(config, effective, &categories, notes)?;
        remove_categories_field(config);
        migrated
    } else {
        None
    };

    if preserve && !has_candidates(config, effective) {
        let candidates = match surviving_included {
            Some(mut ids) => {
                ids.push(SERVER_LEAKS_GROUP.to_owned());
                ids
            }
            None => vec![
                SECURITY_SINKS_GROUP.to_owned(),
                SERVER_LEAKS_GROUP.to_owned(),
            ],
        };
        let security = ensure_object(config, "security")?;
        security.insert("candidates".into(), json!(candidates));
    }

    Ok(())
}

/// Build the `.fallowrc.json` object created when no config file exists and
/// `--preserve-v3-defaults` is passed.
pub(super) fn default_preserved_config() -> Result<Value, String> {
    let mut config = json!({
        "rules": {},
        "security": {
            "candidates": [SECURITY_SINKS_GROUP, SERVER_LEAKS_GROUP]
        }
    });
    let effective = config.clone();
    super::config::pin_severities(&mut config, &effective)?;
    super::rule_codes::to_v4(&mut config, Vec::new())?;
    Ok(config)
}

fn has_candidates(config: &Value, effective: &Value) -> bool {
    config
        .get("security")
        .and_then(|s| s.get("candidates"))
        .is_some_and(|v| !v.is_null())
        || effective
            .get("security")
            .and_then(|s| s.get("candidates"))
            .is_some_and(|v| !v.is_null())
}

fn migrate_categories(
    config: &mut Value,
    effective: &Value,
    categories: &Value,
    notes: &mut Vec<String>,
) -> Result<Option<Vec<String>>, String> {
    let map = categories
        .as_object()
        .ok_or("security.categories must be an object.")?;
    let include = read_category_list(map.get("include"), "security.categories.include")?;
    let exclude = read_category_list(map.get("exclude"), "security.categories.exclude")?;

    if let Some(include_list) = include {
        migrate_include_categories(config, effective, include_list, exclude.as_deref(), notes)
    } else if let Some(exclude_list) = exclude {
        migrate_exclude_categories(config, exclude_list, notes)?;
        Ok(None)
    } else {
        Ok(None)
    }
}

fn migrate_include_categories(
    config: &mut Value,
    effective: &Value,
    include_list: Vec<String>,
    exclude: Option<&[String]>,
    notes: &mut Vec<String>,
) -> Result<Option<Vec<String>>, String> {
    let exclude_set: FxHashSet<&str> = exclude.unwrap_or(&[]).iter().map(String::as_str).collect();
    let mut surviving = Vec::new();
    let mut seen = FxHashSet::default();
    for id in include_list {
        if !exclude_set.contains(id.as_str()) && seen.insert(id.clone()) {
            surviving.push(id);
        }
    }
    if surviving.is_empty() {
        return Err(
            "security.categories.include leaves no active security-sinks rules. Remove \
             security.categories and set `rules.security-sinks: \"off\"` explicitly if you \
             intend to disable all sink rules."
                .into(),
        );
    }
    let enabled_severity = if effective["rules"]
        .get("security-sink")
        .and_then(Value::as_str)
        == Some("error")
    {
        "error"
    } else {
        "warn"
    };
    let rules = ensure_object(config, "rules")?;
    rules.remove("security-sink");
    rules.insert(SECURITY_SINKS_GROUP.into(), Value::String("off".into()));
    for id in &surviving {
        rules.insert(id.clone(), Value::String(enabled_severity.into()));
    }
    rewrite_override_sinks_for_include(config, &surviving);
    notes.push(
        "Migrated security.categories to per-code `rules` entries (`security-sinks: \"off\"` \
         plus the included sink codes)."
            .into(),
    );
    Ok(Some(surviving))
}

fn migrate_exclude_categories(
    config: &mut Value,
    exclude_list: Vec<String>,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let mut non_opt_in_excluded = Vec::new();
    let mut seen = FxHashSet::default();
    for id in exclude_list {
        if !is_security_opt_in_code(&id) && seen.insert(id.clone()) {
            non_opt_in_excluded.push(id);
        }
    }
    if !non_opt_in_excluded.is_empty() {
        let rules = ensure_object(config, "rules")?;
        for id in &non_opt_in_excluded {
            rules.insert(id.clone(), Value::String("off".into()));
        }
        rewrite_override_sinks_for_exclude(config, &non_opt_in_excluded);
    }
    notes.push(
        "Migrated security.categories.exclude to per-code `\"off\"` entries under `rules`.".into(),
    );
    Ok(())
}

fn read_category_list(value: Option<&Value>, field: &str) -> Result<Option<Vec<String>>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let items = value
        .as_array()
        .ok_or_else(|| format!("{field} must be an array of security sink rule codes."))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .as_str()
            .ok_or_else(|| format!("{field} entries must be strings."))?;
        if id == SERVER_LEAKS_GROUP || is_server_leak_code(id) {
            return Err(format!(
                "{field} only filters security-sinks rules, not `{id}`. Remove `{id}` from \
                 security.categories and configure `rules.{id}` directly before migration."
            ));
        }
        if !is_security_sink_code(id) {
            return Err(format!(
                "Unknown security category `{id}` in {field}. Correct or remove it before migration."
            ));
        }
        out.push(id.to_owned());
    }
    Ok(Some(out))
}

fn rewrite_override_sinks_for_include(config: &mut Value, surviving: &[String]) {
    let Some(overrides) = config.get_mut("overrides").and_then(Value::as_array_mut) else {
        return;
    };
    for item in overrides {
        let Some(rules) = item.get_mut("rules").and_then(Value::as_object_mut) else {
            continue;
        };
        if let Some(sev) = rules
            .get("security-sink")
            .and_then(Value::as_str)
            .filter(|sev| matches!(*sev, "warn" | "error"))
            .map(str::to_owned)
        {
            rules.remove("security-sink");
            for id in surviving {
                rules.insert(id.clone(), Value::String(sev.clone()));
            }
        }
    }
}

fn rewrite_override_sinks_for_exclude(config: &mut Value, excluded: &[String]) {
    let Some(overrides) = config.get_mut("overrides").and_then(Value::as_array_mut) else {
        return;
    };
    for item in overrides {
        let Some(rules) = item.get_mut("rules").and_then(Value::as_object_mut) else {
            continue;
        };
        let enables_sink = rules
            .get("security-sink")
            .and_then(Value::as_str)
            .is_some_and(|sev| matches!(sev, "warn" | "error"));
        if enables_sink {
            for id in excluded {
                rules.insert(id.clone(), Value::String("off".into()));
            }
        }
    }
}

fn remove_categories_field(config: &mut Value) {
    if let Some(security) = config.get_mut("security").and_then(Value::as_object_mut) {
        security.remove("categories");
        if security.is_empty()
            && let Some(root) = config.as_object_mut()
        {
            root.remove("security");
        }
    }
}

fn ensure_object<'a>(config: &'a mut Value, key: &str) -> Result<&'a mut Object, String> {
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{key} must be an object"))
}
