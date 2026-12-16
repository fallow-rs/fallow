//! Preserve the v3 coverage flag when upgrading top-level rule settings.

use serde_json::Value;

/// In v3 an off severity prevented automatic detection but allowed an
/// explicit `--coverage-gaps`. In v4 only an unset rule has that behavior.
pub(super) fn remove_top_level_coverage_off(value: &mut Value, notes: &mut Vec<String>) {
    let Some(rules) = value.as_object_mut() else {
        return;
    };
    for key in ["coverage-gaps", "coverage-gap"] {
        if rules.get(key).and_then(Value::as_str) == Some("off") {
            rules.remove(key);
            notes.push(format!(
                "Removed top-level rules.{key} set to off so --coverage-gaps still reports gaps at warn. Path overrides stay in effect."
            ));
        }
    }
}
