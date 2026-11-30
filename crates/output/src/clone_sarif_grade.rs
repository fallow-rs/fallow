//! The audit grade of clone group results in SARIF (issue #5016).
//!
//! `fallow audit` grades each clone group against the base. The SARIF level
//! of each clone instance result follows that grade:
//!
//! - A group that counts for the verdict takes the level of its
//!   `effective_severity`: `error` or `warning`. Under the `new-only` gate,
//!   only an introduced group counts. Under `all`, every group counts.
//! - In a group that counts, when an instance has `added: true`, only those
//!   instances take that level. The other instances, the old copies, are
//!   `note`.
//! - A group that does not count is `note`.
//! - A group without `effective_severity` (rule `off`, or a saved report of an
//!   older version) keeps `warning` on each instance.
//! - A group without `introduced` (no base) counts under each gate, because
//!   the audit cannot show that the change did not add it.
//!
//! Each result keeps its location and its fingerprints, so a code scanning
//! service keeps the alert of each instance.
//!
//! The grade reads the duplication section of the audit JSON. The direct run
//! and `fallow report --from` read the same fields, so both give the same
//! levels.

/// The SARIF grade of one clone group of an audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneGroupSarifGrade {
    /// The `introduced` value of the group, when the audit had a base.
    pub introduced: Option<bool>,
    /// The `added` mark of each instance, in instance order.
    pub added: Vec<Option<bool>>,
    /// The SARIF level of each instance result, in instance order.
    pub levels: Vec<&'static str>,
}

/// The SARIF grade of each clone group of an audit duplication section, in
/// `clone_groups[]` order.
///
/// `duplication` is the `duplication` object of `fallow audit --format
/// json`. `new_only` is `true` under the `new-only` gate.
#[must_use]
pub fn audit_clone_sarif_grades(
    duplication: &serde_json::Value,
    new_only: bool,
) -> Vec<CloneGroupSarifGrade> {
    duplication
        .get("clone_groups")
        .and_then(serde_json::Value::as_array)
        .map_or_else(Vec::new, |groups| {
            groups
                .iter()
                .map(|group| group_grade(group, new_only))
                .collect()
        })
}

/// Whether an audit gate value of the JSON `attribution.gate` field is the
/// `new-only` gate. An absent or unknown value is the default gate,
/// `new-only`.
#[must_use]
pub fn audit_gate_is_new_only(gate: Option<&str>) -> bool {
    gate != Some("all")
}

/// Put the audit grade of one clone instance result in the result: the
/// `introduced` and `added` values in the property bag, and the other
/// instances of the group as `relatedLocations`. The fingerprints do not
/// change.
pub fn set_audit_clone_properties(
    result: &mut serde_json::Value,
    grade: &CloneGroupSarifGrade,
    position: usize,
    related: serde_json::Value,
) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    if related
        .as_array()
        .is_some_and(|related| !related.is_empty())
    {
        object.insert("relatedLocations".to_owned(), related);
    }
    let added = grade.added.get(position).copied().flatten();
    if grade.introduced.is_none() && added.is_none() {
        return;
    }
    let props = object
        .entry("properties")
        .or_insert_with(|| serde_json::json!({}));
    let Some(props) = props.as_object_mut() else {
        return;
    };
    if let Some(introduced) = grade.introduced {
        props.insert("introduced".to_owned(), serde_json::Value::Bool(introduced));
    }
    if let Some(added) = added {
        props.insert("added".to_owned(), serde_json::Value::Bool(added));
    }
}

fn group_grade(group: &serde_json::Value, new_only: bool) -> CloneGroupSarifGrade {
    let introduced = group.get("introduced").and_then(serde_json::Value::as_bool);
    let added: Vec<Option<bool>> = group
        .get("instances")
        .and_then(serde_json::Value::as_array)
        .map_or_else(Vec::new, |instances| {
            instances
                .iter()
                .map(|instance| instance.get("added").and_then(serde_json::Value::as_bool))
                .collect()
        });
    let level = match group
        .get("effective_severity")
        .and_then(serde_json::Value::as_str)
    {
        Some("error") => Some("error"),
        Some("warn") => Some("warning"),
        _ => None,
    };
    let levels = match level {
        None => vec!["warning"; added.len()],
        Some(_) if new_only && introduced == Some(false) => vec!["note"; added.len()],
        Some(level) if added.contains(&Some(true)) => added
            .iter()
            .map(|mark| if *mark == Some(true) { level } else { "note" })
            .collect(),
        Some(level) => vec![level; added.len()],
    };
    CloneGroupSarifGrade {
        introduced,
        added,
        levels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(
        severity: Option<&str>,
        introduced: Option<bool>,
        added: &[Option<bool>],
    ) -> serde_json::Value {
        let mut value = serde_json::json!({
            "instances": added
                .iter()
                .map(|mark| match mark {
                    Some(mark) => serde_json::json!({"file": "a.ts", "added": mark}),
                    None => serde_json::json!({"file": "a.ts"}),
                })
                .collect::<Vec<_>>(),
        });
        if let Some(severity) = severity {
            value["effective_severity"] = serde_json::json!(severity);
        }
        if let Some(introduced) = introduced {
            value["introduced"] = serde_json::json!(introduced);
        }
        serde_json::json!({ "clone_groups": [value] })
    }

    fn levels(value: &serde_json::Value, new_only: bool) -> Vec<&'static str> {
        audit_clone_sarif_grades(value, new_only)[0].levels.clone()
    }

    #[test]
    fn new_copy_takes_the_rule_level_and_the_original_is_a_note() {
        let value = group(Some("error"), Some(true), &[Some(false), Some(true)]);
        assert_eq!(levels(&value, true), vec!["note", "error"]);
    }

    #[test]
    fn warn_rule_gives_warning_on_the_new_copy() {
        let value = group(Some("warn"), Some(true), &[Some(false), Some(true)]);
        assert_eq!(levels(&value, true), vec!["note", "warning"]);
    }

    #[test]
    fn inherited_group_is_a_note_under_new_only() {
        let value = group(Some("error"), Some(false), &[None, None]);
        assert_eq!(levels(&value, true), vec!["note", "note"]);
    }

    #[test]
    fn inherited_group_takes_the_rule_level_under_all() {
        let value = group(Some("error"), Some(false), &[None, None]);
        assert_eq!(levels(&value, false), vec!["error", "error"]);
    }

    #[test]
    fn group_without_a_mark_takes_the_rule_level_on_each_instance() {
        let value = group(Some("error"), Some(true), &[None, None]);
        assert_eq!(levels(&value, true), vec!["error", "error"]);
    }

    #[test]
    fn group_without_effective_severity_keeps_warning() {
        let value = group(None, Some(true), &[Some(false), Some(true)]);
        assert_eq!(levels(&value, true), vec!["warning", "warning"]);
    }

    #[test]
    fn unknown_severity_keeps_warning() {
        let value = group(Some("fatal"), Some(true), &[Some(true)]);
        assert_eq!(levels(&value, true), vec!["warning"]);
    }

    #[test]
    fn absent_gate_is_new_only() {
        assert!(audit_gate_is_new_only(None));
        assert!(audit_gate_is_new_only(Some("new-only")));
        assert!(!audit_gate_is_new_only(Some("all")));
    }
}
