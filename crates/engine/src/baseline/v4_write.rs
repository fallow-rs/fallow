//! Write a changed v3 baseline back into the version 4 file that it came from.
//!
//! A command that rewrites a baseline, such as `fallow baselines prune`, works
//! on the v3 view of a version 4 file (see `v4_read`). The new content must
//! keep the version 4 format, the settings and the sections of the other
//! analyses, or the next v4 run cannot read the file.

use serde_json::{Map, Value};

use super::super::{BaselineData, BaselineKind};

/// The v3 suppression codes that v4 renames, with the v4 code.
const RENAMED_SUPPRESSION_KINDS: [(&str, &str); 2] = [
    ("coverage-gaps", "coverage-gap"),
    ("weakened-tests", "weakened-test"),
];

/// Members that only the v3 view has.
const VIEW_ONLY: [&str; 4] = [
    "kind",
    "scope_reasons",
    "file_lines_categories",
    "finding_counts",
];

/// Put the changed v3 content of `kind` back into the version 4 file
/// `original`. Return `None` when `original` is not a version 4 file, so the
/// caller writes `changed` as it is.
///
/// # Errors
///
/// Returns an error when the content is not valid JSON.
pub fn into_container(
    original: &str,
    kind: BaselineKind,
    changed: &str,
) -> Result<Option<String>, String> {
    if !super::is_container(original) {
        return Ok(None);
    }
    let mut root: Map<String, Value> =
        serde_json::from_str(original).map_err(|error| error.to_string())?;
    let Value::Object(changed) =
        serde_json::from_str::<Value>(changed).map_err(|error| error.to_string())?
    else {
        return Err("Expected a baseline object".into());
    };
    let name = super::section_names(kind)
        .into_iter()
        .find(|name| root.contains_key(*name))
        .ok_or("The version 4 file has no section for this baseline")?;
    let Some(Value::Object(section)) = root.get_mut(name) else {
        return Err("Expected a baseline section object".into());
    };
    let saved = std::mem::take(section);
    let mut fields = changed;
    for member in VIEW_ONLY {
        fields.remove(member);
    }
    // The v3 struct writes some empty members that the v4 section does not
    // have, and the v4 reader refuses unknown members.
    fields.retain(|member, value| saved.contains_key(member) || !is_empty(value));
    match kind {
        BaselineKind::DeadCode => rename_suppression_kinds(&mut fields),
        BaselineKind::Dupes => restore_full_keys(&mut fields, &saved),
        BaselineKind::Health => {}
    }
    // The settings and any member that the v3 struct leaves out stay as
    // saved. A v3 member that the change emptied stays as an empty value,
    // because the v4 reader requires some of them.
    for (member, value) in saved {
        if member == "settings" {
            fields.insert(member, value);
        } else if !fields.contains_key(&member) {
            let value = match (is_v3_member(kind, &member), value) {
                (true, Value::Array(_)) => Value::Array(Vec::new()),
                (true, Value::Object(_)) => Value::Object(Map::new()),
                (_, value) => value,
            };
            fields.insert(member, value);
        }
    }
    *section = order(fields);
    serde_json::to_string_pretty(&root)
        .map(|text| Some(format!("{text}\n")))
        .map_err(|error| error.to_string())
}

/// Whether the v3 struct of `kind` writes `member`. A member that it skips
/// because it is empty was emptied by the change, so its saved value must not
/// come back.
fn is_v3_member(kind: BaselineKind, member: &str) -> bool {
    match kind {
        BaselineKind::DeadCode => BaselineData::FINDING_FIELDS.contains(&member),
        BaselineKind::Health => matches!(
            member,
            "identity_finding_counts" | "runtime_coverage_source_hashes"
        ),
        BaselineKind::Dupes => matches!(member, "clone_groups" | "clone_fingerprints"),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// `settings` first, as the migration writes it.
fn order(mut fields: Map<String, Value>) -> Map<String, Value> {
    let mut ordered = Map::new();
    if let Some(settings) = fields.remove("settings") {
        ordered.insert("settings".into(), settings);
    }
    ordered.extend(fields);
    ordered
}

fn rename_suppression_kinds(fields: &mut Map<String, Value>) {
    let Some(keys) = fields
        .get_mut("stale_suppressions")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for key in keys {
        let Some(text) = key.as_str() else { continue };
        if !(text.starts_with("stale-suppression:")
            || text.starts_with("missing-suppression-reason:"))
        {
            continue;
        }
        let renamed = RENAMED_SUPPRESSION_KINDS.iter().find_map(|(old, new)| {
            ["line", "file"].iter().find_map(|scope| {
                text.strip_suffix(&format!(":comment:{old}:{scope}"))
                    .map(|head| format!("{head}:comment:{new}:{scope}"))
            })
        });
        if let Some(renamed) = renamed {
            *key = Value::String(renamed);
        }
    }
}

/// The v3 view holds the short clone keys. A change only removes keys and
/// keeps the order, so match each kept short key to the next saved full key
/// that ends with it.
fn restore_full_keys(fields: &mut Map<String, Value>, saved: &Map<String, Value>) {
    let Some(full) = saved
        .get("normalized_clone_fingerprints")
        .and_then(Value::as_array)
    else {
        return;
    };
    let Some(kept) = fields
        .get_mut("normalized_clone_fingerprints")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut saved_keys = full.iter().filter_map(Value::as_str);
    for key in kept.iter_mut() {
        let Some(short) = key.as_str().and_then(|text| text.strip_prefix("dup:")) else {
            continue;
        };
        if let Some(found) = saved_keys.by_ref().find(|candidate| {
            candidate
                .strip_prefix("dup:")
                .is_some_and(|rest| rest.ends_with(short))
        }) {
            *key = Value::String(found.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn back(original: &Value, kind: BaselineKind, changed: &Value) -> Value {
        let text = into_container(&original.to_string(), kind, &changed.to_string())
            .unwrap()
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn a_v3_file_is_left_to_the_caller() {
        assert!(
            into_container(r#"{"kind":"dupes"}"#, BaselineKind::Dupes, "{}")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_change_keeps_the_v4_format_and_the_other_sections() {
        let original = json!({"version":4,
            "dead_code":{"settings":{"production":true},"identity":"dc1",
                "unused_files":["unused-file:a.ts","unused-file:b.ts"],
                "stale_suppressions":["stale-suppression:a:b.ts:comment:coverage-gap:line"]},
            "duplication":{"settings":{"production":true},
                "normalized_clone_fingerprints":["dup:0123456789abcdef:2","dup:fedcba9876543210:2"]},
            "health":{"settings":{},"identity_finding_counts":{"a.ts\u{0}x":{"complexity_high":{"count":1}}},
                "target_keys":["a.ts:size"]}});
        let dead = back(
            &original,
            BaselineKind::DeadCode,
            &json!({"kind":"dead-code","scope_reasons":["production"],"identity":"dc1",
                "unused_files":["unused-file:a.ts"],
                "stale_suppressions":["stale-suppression:a:b.ts:comment:coverage-gaps:line"]}),
        );
        assert_eq!(
            dead["dead_code"],
            json!({"settings":{"production":true},"identity":"dc1",
                "unused_files":["unused-file:a.ts"],
                "stale_suppressions":["stale-suppression:a:b.ts:comment:coverage-gap:line"]})
        );
        assert_eq!(dead["duplication"], original["duplication"]);
        assert_eq!(dead["health"], original["health"]);
        let dupes = back(
            &original,
            BaselineKind::Dupes,
            &json!({"kind":"dupes","clone_groups":[],"clone_fingerprints":[],
                "normalized_clone_fingerprints":["dup:76543210:2"]}),
        );
        assert_eq!(
            dupes["duplication"],
            json!({"settings":{"production":true},
                "normalized_clone_fingerprints":["dup:fedcba9876543210:2"]})
        );
        let health = back(
            &original,
            BaselineKind::Health,
            &json!({"kind":"health","file_lines_categories":true,
                "finding_counts":{},"target_keys":["a.ts:size"]}),
        );
        assert_eq!(
            health["health"],
            json!({"settings":{},"target_keys":["a.ts:size"],"identity_finding_counts":{}})
        );
    }
}
