//! Config keys that version 4 removed, with the file that holds each key.

use std::path::Path;

use crate::config::outside_root::LocalValue;

/// A section, its removed key and the replacement. An empty section is the
/// top level.
const REMOVED: &[(&str, &str, &str)] = &[
    ("", "duplicates", "duplication"),
    ("audit", "dupes", "audit.duplication"),
    ("production", "dupes", "production.duplication"),
    ("baselines", "dupes", "baselines.duplication"),
    ("workspaces", "packages", "workspaces.patterns"),
    ("audit", "failOnWarnings", "audit.failOnFindings"),
    ("audit", "deadCodeBaseline", "baselines.dead_code"),
    ("audit", "healthBaseline", "baselines.health"),
    ("audit", "dupesBaseline", "baselines.duplication"),
    ("regression", "baseline", "the --regression-baseline option"),
    ("baselines", "deadCode", "baselines.dead_code"),
];

fn has(value: &serde_json::Value, section: &str, key: &str) -> bool {
    let holder = if section.is_empty() {
        Some(value)
    } else {
        value.get(section)
    };
    holder.is_some_and(|holder| holder.get(key).is_some())
}

fn has_removed_email_mode_hash(value: &serde_json::Value) -> bool {
    value
        .get("health")
        .and_then(|health| health.get("ownership"))
        .and_then(|ownership| ownership.get("emailMode"))
        .and_then(serde_json::Value::as_str)
        == Some("hash")
}

/// Refuse a merged config with a removed key. `path` is the project config.
pub(super) fn check(
    path: &Path,
    merged: &serde_json::Value,
    local_values: &[LocalValue],
) -> Result<(), miette::Report> {
    if let Some(&(section, key, replacement)) = REMOVED
        .iter()
        .find(|(section, key, _)| has(merged, section, key))
    {
        let name = if section.is_empty() {
            key.to_owned()
        } else {
            format!("{section}.{key}")
        };
        let advice = advice(path, local_values, |value| has(value, section, key));
        return Err(miette::miette!(
            "{name} was removed in v4. Use {replacement}. {advice}"
        ));
    }
    if has_removed_email_mode_hash(merged) {
        let advice = advice(path, local_values, has_removed_email_mode_hash);
        return Err(miette::miette!(
            "health.ownership.emailMode \"hash\" was removed in v4. Use \"anonymized\". {advice}"
        ));
    }
    Ok(())
}

/// The next step for the file that holds the key. The project config can be
/// correct while a file that it extends still has the old key.
fn advice(
    path: &Path,
    local_values: &[LocalValue],
    holds: impl Fn(&serde_json::Value) -> bool,
) -> String {
    // The first local file is the project config.
    let own = local_values.first().is_none_or(|first| holds(&first.value));
    if own {
        return fallow_types::MIGRATE_V4_HINT.to_owned();
    }
    let Some(source) = local_values.iter().find(|source| holds(&source.value)) else {
        return "The key comes from a remote config in extends. Update that config.".to_owned();
    };
    let base = path.parent().and_then(|dir| dunce::canonicalize(dir).ok());
    let shown = base
        .and_then(|base| source.path.strip_prefix(base).ok())
        .unwrap_or(&source.path)
        .display()
        .to_string()
        .replace('\\', "/");
    if in_package(&source.path) {
        return format!(
            "The key is in the extended package file {shown}. Update the npm package to a version with a v4 config."
        );
    }
    format!(
        "The key is in the extended file {shown}. {}",
        fallow_types::MIGRATE_V4_HINT
    )
}

/// Whether an npm package owns the file. The migration does not edit it.
pub(super) fn in_package(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "node_modules")
}

#[cfg(test)]
mod tests {
    use crate::{ConfigLoadOptions, FallowConfig};
    use std::path::Path;

    fn load_error(root: &Path) -> String {
        FallowConfig::load_for_root(
            &root.join(".fallowrc.json"),
            root,
            ConfigLoadOptions::new(false),
        )
        .unwrap_err()
        .to_string()
    }

    #[test]
    fn a_removed_key_names_the_extended_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let package = root.join("node_modules/@acme/fallow");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@acme/fallow","main":"c.json"}"#,
        )
        .unwrap();
        let old = r#"{"duplicates":{"minTokens":60}}"#;
        std::fs::write(package.join("c.json"), old).unwrap();
        std::fs::write(root.join("base.json"), old).unwrap();

        let config = root.join(".fallowrc.json");
        std::fs::write(&config, r#"{"extends":["npm:@acme/fallow"]}"#).unwrap();
        let message = load_error(&root);
        assert!(
            message.contains("node_modules/@acme/fallow/c.json")
                && message.contains("Update the npm package"),
            "{message}"
        );
        assert!(!message.contains("fallow migrate v4"), "{message}");

        std::fs::write(&config, r#"{"extends":"./base.json"}"#).unwrap();
        let message = load_error(&root);
        assert!(
            message.contains("extended file base.json")
                && message.contains(fallow_types::MIGRATE_V4_HINT),
            "{message}"
        );

        std::fs::write(&config, old).unwrap();
        assert_eq!(
            load_error(&root),
            format!(
                "duplicates was removed in v4. Use duplication. {}",
                fallow_types::MIGRATE_V4_HINT
            )
        );
    }

    #[test]
    fn removed_email_mode_hash_names_anonymized() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{"health":{"ownership":{"emailMode":"hash"}}}"#,
        )
        .unwrap();
        assert_eq!(
            load_error(&root),
            format!(
                "health.ownership.emailMode \"hash\" was removed in v4. Use \"anonymized\". {}",
                fallow_types::MIGRATE_V4_HINT
            )
        );
    }
}
