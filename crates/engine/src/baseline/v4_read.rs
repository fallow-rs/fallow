//! Read a version 4 baseline file as the v3 file of one analysis.
//!
//! `fallow migrate v4 --write` writes baseline files in the v4 format. A v3
//! run with those files must give the same report as with the files before
//! the migration, so each reader converts the section of its analysis back.

use std::borrow::Cow;

use serde_json::{Map, Value, json};

use super::BaselineKind;

#[path = "v4_write.rs"]
mod write;
pub(super) use write::into_container;

/// The section names of an analysis: the v4 name first, then the name that an
/// earlier v3 build wrote.
fn section_names(kind: BaselineKind) -> [&'static str; 2] {
    match kind {
        BaselineKind::DeadCode => ["dead_code", "deadCode"],
        BaselineKind::Health => ["health", "health"],
        BaselineKind::Dupes => ["duplication", "dupes"],
    }
}

/// The v3 suppression codes that v4 renames, paired as `(v3, v4)`.
const RENAMED_SUPPRESSION_KINDS: [(&str, &str); 3] = [
    ("security-sink", "security-sinks"),
    ("security-client-server-leak", "server-leaks"),
    ("weakened-tests", "weakened-test"),
];

/// Direction of a suppression-kind rewrite in dead-code baseline keys.
#[derive(Clone, Copy)]
pub(super) enum SuppressionRewrite {
    ToV3,
    ToV4,
}

/// Rewrite renamed suppression kinds in a `stale_suppressions` array.
pub(super) fn rewrite_suppression_kinds(
    section: &mut Map<String, Value>,
    direction: SuppressionRewrite,
) -> bool {
    let Some(keys) = section
        .get_mut("stale_suppressions")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for key in keys {
        let Some(text) = key.as_str() else { continue };
        if !(text.starts_with("stale-suppression:")
            || text.starts_with("missing-suppression-reason:"))
        {
            continue;
        }
        let rewritten = RENAMED_SUPPRESSION_KINDS.iter().find_map(|&(v3, v4)| {
            let (from, to) = match direction {
                SuppressionRewrite::ToV3 => (v4, v3),
                SuppressionRewrite::ToV4 => (v3, v4),
            };
            ["line", "file"].iter().find_map(|scope| {
                text.strip_suffix(&format!(":comment:{from}:{scope}"))
                    .map(|head| format!("{head}:comment:{to}:{scope}"))
            })
        });
        if let Some(rewritten) = rewritten {
            *key = Value::String(rewritten);
            changed = true;
        }
    }
    changed
}

/// Return the v3 file of `kind` for a version 4 file, or `content` for any
/// other input. A version 4 file without a section for `kind` gives an
/// object with only the `kind` member of the analysis that the file holds,
/// which the readers report as a file of another analysis.
#[must_use]
pub fn v3_view(content: &str, kind: BaselineKind) -> Cow<'_, str> {
    if !is_container(content) {
        return Cow::Borrowed(content);
    }
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(content) else {
        return Cow::Borrowed(content);
    };
    let section = section_names(kind)
        .iter()
        .find_map(|name| root.remove(*name))
        .and_then(|section| match section {
            Value::Object(fields) => Some(fields),
            _ => None,
        });
    let Some(mut section) = section else {
        let other = [
            BaselineKind::DeadCode,
            BaselineKind::Health,
            BaselineKind::Dupes,
        ]
        .into_iter()
        .find(|other| {
            section_names(*other)
                .iter()
                .any(|name| root.contains_key(*name))
        })
        .unwrap_or(kind);
        return Cow::Owned(json!({ "kind": other.as_str() }).to_string());
    };
    let settings = section.remove("settings").unwrap_or(Value::Null);
    if !section.contains_key("scope_reasons") {
        let mut reasons = Vec::new();
        if settings["production"] == true {
            reasons.push(fallow_output::ScopeReason::Production.as_str());
        }
        let thresholds = &settings["thresholds"];
        if kind == BaselineKind::DeadCode
            && (thresholds["include_entry_exports"] == true
                || thresholds["includeEntryExports"] == true)
        {
            reasons.push(fallow_output::ScopeReason::IncludeEntryExports.as_str());
        }
        if !reasons.is_empty() {
            section.insert("scope_reasons".into(), json!(reasons));
        }
    }
    match kind {
        BaselineKind::DeadCode => {
            rewrite_suppression_kinds(&mut section, SuppressionRewrite::ToV3);
        }
        BaselineKind::Health => restore_health_counts(&mut section),
        BaselineKind::Dupes => shorten_fingerprints(&mut section),
    }
    section.insert("kind".into(), kind.as_str().into());
    Cow::Owned(Value::Object(section).to_string())
}

/// The raw section of `kind` in a version 4 file, or `None` for any other
/// input.
pub(super) fn raw_section(content: &str, kind: BaselineKind) -> Option<Map<String, Value>> {
    if !is_container(content) {
        return None;
    }
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(content) else {
        return None;
    };
    section_names(kind)
        .iter()
        .find_map(|name| match root.remove(*name) {
            Some(Value::Object(section)) => Some(section),
            _ => None,
        })
}

/// Whether `content` is a version 4 baseline file: version 4 and at least one
/// section of an analysis with its settings.
#[must_use]
pub fn is_container(content: &str) -> bool {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(content) else {
        return false;
    };
    root.get("version").and_then(Value::as_u64) == Some(4)
        && [
            BaselineKind::DeadCode,
            BaselineKind::Health,
            BaselineKind::Dupes,
        ]
        .into_iter()
        .flat_map(section_names)
        .any(|name| {
            root.get(name)
                .is_some_and(|section| section["settings"].is_object())
        })
}

/// The v3 view of a version 4 file, for the analysis of its first section.
/// A reader that does not know the analysis of the file, such as the scope
/// readers that `baselines prune` shares, uses it. Other input stays as it is.
#[must_use]
pub fn v3_view_of_any(content: &str) -> Cow<'_, str> {
    if !is_container(content) {
        return Cow::Borrowed(content);
    }
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(content) else {
        return Cow::Borrowed(content);
    };
    let kind = [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Dupes,
    ]
    .into_iter()
    .find(|kind| {
        section_names(*kind)
            .iter()
            .any(|name| root.contains_key(*name))
    });
    match kind {
        Some(kind) => Cow::Owned(v3_view(content, kind).into_owned()),
        None => Cow::Borrowed(content),
    }
}

/// The analysis of another section in a version 4 file, which a save of
/// `saving` in the v3 format would remove.
#[must_use]
pub fn other_sections(content: &str, saving: BaselineKind) -> Option<&'static str> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(content) else {
        return None;
    };
    if root.get("version").and_then(Value::as_u64) != Some(4) {
        return None;
    }
    [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Dupes,
    ]
    .into_iter()
    .filter(|kind| *kind != saving)
    .find(|kind| {
        section_names(*kind)
            .iter()
            .any(|name| root.contains_key(*name))
    })
    .map(BaselineKind::as_str)
}

/// A v4 clone key holds the full 64-bit fingerprint in 16 hex digits. This
/// build computes the low 32 bits, so keep the last 8 hex digits.
fn shorten_fingerprints(section: &mut Map<String, Value>) {
    let Some(keys) = section
        .get_mut("normalized_clone_fingerprints")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for key in keys {
        let Some(text) = key.as_str() else { continue };
        let mut parts = text.split(':');
        if let (Some("dup"), Some(hash), Some(count), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
            && hash.len() == 16
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            *key = Value::String(format!("dup:{}:{count}", &hash[8..]));
        }
    }
}

/// A v4 health section keeps only the counts per function. A v3 run in count
/// mode compares counts per file, so add their sum for each file.
fn restore_health_counts(section: &mut Map<String, Value>) {
    // Version 3 uses the saved counts and does not apply version 4 anchor budgets.
    section.remove("anchors");
    section.insert("file_lines_categories".into(), true.into());
    if section.contains_key("finding_counts") {
        return;
    }
    let Some(Value::Object(identities)) = section.get("identity_finding_counts") else {
        return;
    };
    let mut files: Map<String, Value> = Map::new();
    for (bucket, categories) in identities {
        let path = bucket.split('\0').next().unwrap_or(bucket);
        let Value::Object(categories) = categories else {
            continue;
        };
        let file = files
            .entry(path.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        for (category, count) in categories {
            let add = count["count"].as_u64().unwrap_or(0);
            let entry = &mut file[category.as_str()];
            let total = entry["count"].as_u64().unwrap_or(0) + add;
            *entry = json!({ "count": total });
        }
    }
    section.insert("finding_counts".into(), Value::Object(files));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(value: &Value, kind: BaselineKind) -> Value {
        serde_json::from_str(&v3_view(&value.to_string(), kind)).unwrap()
    }

    #[test]
    fn a_v3_file_is_read_as_it_is() {
        let text = r#"{"kind":"dupes","clone_groups":[]}"#;
        assert!(matches!(
            v3_view(text, BaselineKind::Dupes),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn each_section_gives_the_v3_file_of_its_analysis() {
        let file = json!({"version":4,
            "dead_code":{"settings":{"mode":"dead-code","production":true,"type_aware":false,
                "thresholds":{"include_entry_exports":true}},"identity":"dc1",
                "unused_exports":["unused-export:a.ts:x"],
                "stale_suppressions":["stale-suppression:a:b.ts:comment:security-sinks:line",
                    "stale-suppression:a.ts:comment:server-leaks:file",
                    "stale-suppression:a.ts:comment:weakened-test:line",
                    "stale-suppression:a.ts:comment:coverage-gaps:file",
                    "stale-suppression:a.ts:comment:unused-export:file"]},
            "health":{"settings":{"mode":"identity","production":false,"type_aware":false,
                "thresholds":{}},"anchors":[],"identity_finding_counts":{
                    "a.ts\u{0}run":{"complexity_high":{"count":2}},
                    "a.ts\u{0}stop":{"complexity_high":{"count":1},"file_lines_high":{"count":1}}},
                "target_keys":[]},
            "duplication":{"settings":{"mode":"exact","production":true,"type_aware":false,
                "thresholds":{}},"normalized_clone_fingerprints":["dup:0123456789abcdef:2"]}});
        assert_eq!(
            view(&file, BaselineKind::DeadCode),
            json!({"kind":"dead-code","identity":"dc1","scope_reasons":["production","include-entry-exports"],
                "unused_exports":["unused-export:a.ts:x"],
                "stale_suppressions":["stale-suppression:a:b.ts:comment:security-sink:line",
                    "stale-suppression:a.ts:comment:security-client-server-leak:file",
                    "stale-suppression:a.ts:comment:weakened-tests:line",
                    "stale-suppression:a.ts:comment:coverage-gaps:file",
                    "stale-suppression:a.ts:comment:unused-export:file"]})
        );
        let health = view(&file, BaselineKind::Health);
        assert_eq!(health["kind"], "health");
        assert!(health.get("anchors").is_none());
        assert_eq!(health["file_lines_categories"], true);
        assert_eq!(
            health["finding_counts"],
            json!({"a.ts":{"complexity_high":{"count":3},"file_lines_high":{"count":1}}})
        );
        assert_eq!(
            view(&file, BaselineKind::Dupes),
            json!({"kind":"dupes","scope_reasons":["production"],
                "normalized_clone_fingerprints":["dup:89abcdef:2"]})
        );
    }

    #[test]
    fn only_a_file_with_an_analysis_section_is_a_container() {
        assert!(is_container(r#"{"version":4,"health":{"settings":{}}}"#));
        for other in [
            r#"{"version":4,"name":"x"}"#,
            r#"{"version":4,"health":{}}"#,
            r#"{"version":4,"health":{"settings":[]}}"#,
            r#"{"version":3,"health":{"settings":{}}}"#,
        ] {
            assert!(!is_container(other), "{other}");
        }
    }

    #[test]
    fn a_missing_section_names_the_analysis_of_the_file() {
        let file = json!({"version":4,"health":{"settings":{},"identity_finding_counts":{}}});
        let text = r#"{"version":4,"name":"x"}"#;
        assert!(matches!(
            v3_view(text, BaselineKind::Dupes),
            Cow::Borrowed(_)
        ));
        assert_eq!(view(&file, BaselineKind::Dupes), json!({"kind":"health"}));
    }
}
