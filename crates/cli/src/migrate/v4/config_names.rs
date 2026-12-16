//! Rename v3 config members before validating the v4 document.

use serde_json::Value;

/// The parent object (empty for the root), the v3 name and the v4 name.
const RENAMED: [(&str, &str, &str); 7] = [
    ("", "duplicates", "duplication"),
    ("baselines", "deadCode", "dead_code"),
    ("baselines", "dupes", "duplication"),
    ("audit", "dupes", "duplication"),
    ("audit", "failOnWarnings", "failOnFindings"),
    ("production", "dupes", "duplication"),
    ("workspaces", "packages", "patterns"),
];

fn rename(config: &mut Value, parent: &str, from: &str, to: &str) -> Result<(), String> {
    let object = if parent.is_empty() {
        config.as_object_mut()
    } else {
        config.get_mut(parent).and_then(Value::as_object_mut)
    };
    if let Some(fields) = object
        && let Some(value) = fields.remove(from)
        && fields
            .insert(to.into(), value.clone())
            .is_some_and(|prior| prior != value)
    {
        let name = |key: &str| {
            if parent.is_empty() {
                key.to_owned()
            } else {
                format!("{parent}.{key}")
            }
        };
        return Err(format!(
            "Conflicting {} and {} values",
            name(from),
            name(to)
        ));
    }
    Ok(())
}

/// Give each renamed member its v4 name.
pub(super) fn to_v4(config: &mut Value) -> Result<(), String> {
    for (parent, old, new) in RENAMED {
        rename(config, parent, old, new)?;
    }
    Ok(())
}

/// The v4 name of a member that v4 renames.
pub(super) fn v4_name(key: &str) -> Option<&'static str> {
    RENAMED
        .iter()
        .find(|(_, old, _)| *old == key)
        .map(|(_, _, new)| *new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // These are the v4 member names after the duplication rename.
    #[test]
    fn v4_names_are_pinned() {
        let mut config = json!({
            "duplicates":{"mode":"exact"},
            "baselines":{"deadCode":"d.json","dupes":"c.json","health":"h.json"},
            "audit":{"dupes":false},
            "production":{"dupes":true,"health":true},
            "workspaces":{"packages":["a/*"]}
        });
        to_v4(&mut config).unwrap();
        let expected = json!({
            "duplication":{"mode":"exact"},
            "baselines":{"dead_code":"d.json","duplication":"c.json","health":"h.json"},
            "audit":{"duplication":false},
            "production":{"duplication":true,"health":true},
            "workspaces":{"patterns":["a/*"]}
        });
        assert_eq!(config, expected);
        to_v4(&mut config).unwrap();
        assert_eq!(config, expected);
    }

    #[test]
    fn two_names_with_different_values_conflict() {
        let mut config = json!({"baselines":{"dupes":"a.json","duplication":"b.json"}});
        assert!(to_v4(&mut config).is_err());
    }
}
