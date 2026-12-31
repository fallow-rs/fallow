//! Compare a v4 baseline with a base file that Fallow 3 saved.
//!
//! The pull request that migrates a project has a v4 baseline, and its base
//! branch still has the v3 file. The keys of the two formats differ, but a v4
//! key holds all data of its v3 key. The comparison therefore reduces the v4
//! keys to the v3 form and needs no source files.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::{BaselineGrowth, GrownKey, add_grown_counts, add_new_occurrences, key_counts, object};
use crate::baseline::{BaselineFile, BaselineKind};

const CLONES: &str = "normalized_clone_fingerprints";
const FILE_COUNTS: &str = "finding_counts";
const FUNCTION_COUNTS: &str = "identity_finding_counts";

/// The error for a v3 base file that the gate cannot compare. A migration
/// changes only the current branch, so the step is about the pull request.
#[must_use]
pub fn v3_base_error(reason: &str) -> String {
    format!(
        "the base has a Fallow 3 baseline that this version cannot compare ({reason}). In this \
         pull request, remove --fail-on-baseline-growth and --baseline-base, and review the \
         changes of the baseline. Add the options again after the merge."
    )
}

/// Compare a v4 duplication baseline with a v3 base file.
///
/// # Errors
///
/// Returns an error if `head` is not a v4 duplication baseline, if the scopes
/// differ, or if the base file has no normalized clone fingerprints.
pub fn compare_v3_duplication(base: &Value, head: &str) -> Result<BaselineGrowth, String> {
    let head = v4_section(BaselineKind::Duplication, base, head)?;
    let base = object(base);
    if !has_entries(base, CLONES)
        && (has_entries(base, "clone_groups") || has_entries(base, "clone_fingerprints"))
    {
        return Err(v3_base_error("no normalized clone fingerprints"));
    }
    let mut known: BTreeMap<String, usize> = BTreeMap::new();
    for (key, count) in key_counts(base, CLONES) {
        let key = short_clone_key(key, 8).unwrap_or_else(|| key.to_owned());
        *known.entry(key).or_insert(0) += count;
    }
    let mut take = |key: &str| {
        known
            .get_mut(key)
            .filter(|left| **left > 0)
            .map(|left| *left -= 1)
            .is_some()
    };
    let mut added = Vec::new();
    for (key, count) in key_counts(object(&head), CLONES) {
        let short = short_clone_key(key, 16);
        for _ in 0..count {
            if !take(key) && !short.as_deref().is_some_and(&mut take) {
                added.push(GrownKey::occurrence(key));
            }
        }
    }
    Ok(BaselineGrowth::from_map(BTreeMap::from([(
        CLONES.to_owned(),
        added,
    )])))
}

/// Compare a v4 health baseline with a v3 base file.
///
/// Fallow 3 counts findings for each file by default, and for each function
/// only on request. For a base file without functions, the counts of the v4
/// functions are added for each file.
///
/// # Errors
///
/// Returns an error if `head` is not a v4 health baseline, if the scopes
/// differ, or if the base file has no counts for each finding category.
pub fn compare_v3_health(base: &Value, head: &str) -> Result<BaselineGrowth, String> {
    let head = v4_section(BaselineKind::Health, base, head)?;
    let (base, head) = (object(base), object(&head));
    let has_functions = has_entries(base, FUNCTION_COUNTS);
    let has_counts = has_functions || has_entries(base, FILE_COUNTS);
    if !has_counts && has_entries(base, "findings") {
        return Err(v3_base_error("no counts for each finding category"));
    }
    if has_counts && base.get("file_lines_categories") != Some(&Value::Bool(true)) {
        return Err(v3_base_error(
            "file length findings are counted as complexity",
        ));
    }
    let mut grown = BTreeMap::new();
    for category in [
        "runtime_coverage_findings",
        "runtime_coverage_source_hashes",
        "target_keys",
    ] {
        add_new_occurrences(&mut grown, category, base, head);
    }
    if has_functions {
        add_grown_counts(&mut grown, FUNCTION_COUNTS, base, head);
    } else {
        let files = counts_for_each_file(head);
        add_grown_counts(&mut grown, FILE_COUNTS, base, &files);
    }
    Ok(BaselineGrowth::from_map(grown))
}

/// The section of the v4 file. A v3 file records its production scope and no
/// other settings, so the scope is the only setting that can differ.
fn v4_section(kind: BaselineKind, base: &Value, head: &str) -> Result<Value, String> {
    let head = BaselineFile::parse(head)?.section(kind)?;
    let base_production = base["scope_reasons"]
        .as_array()
        .is_some_and(|reasons| reasons.iter().any(|reason| reason == "production"));
    if head["settings"]["production"] != Value::Bool(base_production) {
        return Err(
            "incompatible baseline settings at the base and head (production). Save the \
             baseline with the production setting of the base."
                .to_owned(),
        );
    }
    Ok(head)
}

fn has_entries(object: &Map<String, Value>, category: &str) -> bool {
    match object.get(category) {
        Some(Value::Array(entries)) => !entries.is_empty(),
        Some(Value::Object(entries)) => !entries.is_empty(),
        _ => false,
    }
}

/// The v3 form of a clone key: the low 32 bits of the fingerprint and the
/// number of instances. The `-d<8hex>` and `-rN` suffixes are not part of it. `None` when
/// the fingerprint does not have `digits` hexadecimal digits.
fn short_clone_key(key: &str, digits: usize) -> Option<String> {
    let (id, instances) = key.strip_prefix("dup:")?.rsplit_once(':')?;
    let (hex, ordinal) = id.split_once("-r").unwrap_or((id, "1"));
    if ordinal.is_empty() || !ordinal.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let hex = hex.split_once("-d").map_or(hex, |(hex, _)| hex);
    if hex.len() != digits || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("dup:{}:{instances}", &hex[digits - 8..]))
}

/// Add the function counts of a v4 health section for each file.
fn counts_for_each_file(health: &Map<String, Value>) -> Map<String, Value> {
    let mut files: BTreeMap<&str, BTreeMap<&str, u64>> = BTreeMap::new();
    for (function, categories) in health
        .get(FUNCTION_COUNTS)
        .map(object)
        .into_iter()
        .flatten()
    {
        let path = function
            .split_once('\0')
            .map_or(function.as_str(), |(path, _)| path);
        let file = files.entry(path).or_default();
        for (category, bucket) in object(categories) {
            let count = file.entry(category).or_insert(0);
            *count = count.saturating_add(super::bucket_count(Some(bucket)));
        }
    }
    let files: Map<String, Value> = files
        .into_iter()
        .map(|(path, categories)| {
            let counts: Map<String, Value> = categories
                .into_iter()
                .map(|(category, count)| (category.to_owned(), json!({ "count": count })))
                .collect();
            (path.to_owned(), Value::Object(counts))
        })
        .collect();
    Map::from_iter([(FILE_COUNTS.to_owned(), Value::Object(files))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(section: &str, field: &str, value: &Value) -> String {
        let mode = if section == "health" {
            "identity"
        } else {
            "exact"
        };
        let settings =
            json!({"mode": mode, "production": false, "type_aware": false, "thresholds": {}});
        json!({"version": 4, section: {"settings": settings, field: value}}).to_string()
    }

    fn grown(result: Result<BaselineGrowth, String>) -> Vec<String> {
        let categories = result.expect("comparable files").categories;
        categories
            .into_iter()
            .flat_map(|grown| grown.keys)
            .map(|key| key.to_string())
            .collect()
    }

    #[test]
    fn a_v3_clone_key_covers_one_v4_key_with_its_low_digits() {
        let base = json!({"kind": "dupes", "normalized_clone_fingerprints": ["dup:952a87e5:2"]});
        let compare = |keys: Value| {
            grown(compare_v3_duplication(
                &base,
                &head("duplication", CLONES, &keys),
            ))
        };

        assert!(compare(json!(["dup:48602c93952a87e5:2"])).is_empty());
        assert!(compare(json!(["dup:48602c93952a87e5-d0a1b2c3d-r2:2"])).is_empty());
        for added in [
            "dup:952a87e548602c93:2",
            "dup:48602c93952a87e5:3",
            "dup:11111111952a87e5:2",
        ] {
            let keys = json!(["dup:48602c93952a87e5:2", added]);
            assert_eq!(compare(keys).len(), 1, "{added}");
        }
    }

    #[test]
    fn a_key_with_an_unknown_suffix_covers_no_clone() {
        for (suffix, added) in [("-r2", 0), ("-2", 1), ("-r", 1), ("-rx", 1)] {
            let base = json!({
                "kind": "dupes",
                "normalized_clone_fingerprints": [format!("dup:952a87e5{suffix}:2")]
            });
            let head = head("duplication", CLONES, &json!(["dup:48602c93952a87e5:2"]));
            let grown = grown(compare_v3_duplication(&base, &head));
            assert_eq!(grown.len(), added, "{suffix}");
        }
    }

    #[test]
    fn a_v3_file_count_covers_the_functions_of_that_file() {
        let base = json!({
            "kind": "health",
            "finding_counts": {"src/a.ts": {"complexity_high": {"count": 2}}},
            "file_lines_categories": true
        });
        let one = json!({"complexity_high": {"count": 1}});
        let compare = |counts: Value| {
            grown(compare_v3_health(
                &base,
                &head("health", FUNCTION_COUNTS, &counts),
            ))
        };

        assert!(compare(json!({"src/a.ts\0f": one, "src/a.ts\0g": one})).is_empty());
        assert_eq!(
            compare(json!({"src/a.ts\0f": one, "src/a.ts\0g": one, "src/a.ts\0h": one})),
            ["src/a.ts complexity_high (count 2 -> 3)"]
        );
        assert_eq!(
            compare(json!({"src/b.ts\0f": one})),
            ["src/b.ts complexity_high (count 1)"]
        );
    }

    #[test]
    fn a_v3_file_with_another_production_scope_is_not_comparable() {
        let base = json!({"kind": "dupes", "scope_reasons": ["production"]});
        let error = compare_v3_duplication(&base, &head("duplication", CLONES, &json!([])))
            .expect_err("the scopes differ");
        assert!(error.contains("production"), "{error}");
    }
}
