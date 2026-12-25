//! The check of the rule names in `rules` and `overrides[].rules`.

use std::path::Path;

use crate::config::outside_root;

pub(super) fn check(
    path: &Path,
    merged: &serde_json::Value,
    local_values: &[outside_root::LocalValue],
) -> Result<(), miette::Report> {
    let Some(finding) = super::collect_unknown_rule_keys(merged).into_iter().next() else {
        return Ok(());
    };

    // Top-level rules merge by name. An override index belongs to the file
    // that supplied the entire array. Only show keys from project files.
    let holds = |value: &serde_json::Value| {
        if finding.context == "rules" {
            value
                .get("rules")
                .is_some_and(|rules| rules.get(&finding.key).is_some())
        } else {
            value.get("overrides") == merged.get("overrides")
        }
    };
    let v3_name = crate::config::rules::group_rule_codes(&finding.key)
        .map(|codes| format!("Set these rules separately: '{}'.", codes.join("', '")))
        .or_else(|| {
            crate::config::rules::replacement_rule_code(&finding.key)
                .map(|code| format!("Use '{code}'."))
        });
    let mut sources = local_values
        .iter()
        .filter(|value| value.inside)
        .filter(|value| holds(&value.value));
    let path = match (sources.next(), sources.next()) {
        (Some(value), None) => &value.path,
        (None, _) if outside_root::has_outside(local_values) => {
            return Err(outside_root::merged_error(path, local_values));
        }
        (None, _) => {
            if let Some(replacement) = v3_name {
                let advice = super::removed_keys::advice(path, local_values, holds);
                return Err(miette::miette!(
                    "unknown rule '{}' in {}. {replacement} {advice}",
                    finding.key.escape_debug(),
                    finding.context
                ));
            }
            path
        }
        _ => path,
    };
    let in_package = super::removed_keys::in_package(path);
    let hint = match (v3_name, finding.suggestion) {
        (Some(replacement), _) if in_package => format!(". {replacement}"),
        (Some(replacement), _) => format!(". {replacement} {}", fallow_types::MIGRATE_V4_HINT),
        (None, Some(name)) => format!(" (did you mean '{name}'?)"),
        (None, None) => ". Correct or remove the rule. If the rule needs a newer version of \
             fallow, set minimumVersion and upgrade fallow."
            .to_owned(),
    };
    let update = if in_package {
        " Update the npm package that has this file."
    } else {
        ""
    };
    Err(miette::miette!(
        "unknown rule '{}' in {} of {}{hint}{update}",
        finding.key.escape_debug(),
        finding.context,
        path.display()
    ))
}
