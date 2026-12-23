use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::{
    ConfigLoadOptions, ConfigResourceId, ExtendsResolver, FallowConfig, OLD_DUPLICATION_KEYS,
    deep_merge_json, removed_keys::in_package,
};

/// Canonicalize unambiguous v3 aliases within a single config source before
/// merging it into an `extends` chain during migration.
///
/// Only renames an alias when the canonical key is absent from the same source
/// document so same-document conflicts stay intact for validation.
pub(super) fn canonicalize_source_aliases(value: &mut serde_json::Value) {
    const RENAMED: [(&str, &str, &str); 7] = [
        ("", "duplicates", "duplication"),
        ("baselines", "dead_code", "deadCode"),
        ("baselines", "dupes", "duplication"),
        ("audit", "dupes", "duplication"),
        ("audit", "failOnWarnings", "failOnFindings"),
        ("production", "dupes", "duplication"),
        ("workspaces", "packages", "patterns"),
    ];
    for (parent, old, new) in RENAMED {
        let obj = if parent.is_empty() {
            value.as_object_mut()
        } else {
            value
                .get_mut(parent)
                .and_then(serde_json::Value::as_object_mut)
        };
        if let Some(map) = obj
            && !map.contains_key(new)
            && let Some(entry) = map.remove(old)
        {
            map.insert(new.into(), entry);
        }
    }
    canonicalize_audit_baseline_paths(value);
    canonicalize_rule_aliases(value);
    if let Some(email_mode) = value.pointer_mut("/health/ownership/emailMode")
        && email_mode.as_str() == Some("hash")
    {
        *email_mode = serde_json::Value::String("anonymized".into());
    }
}

fn has_removed_email_mode_hash(value: &serde_json::Value) -> bool {
    value
        .pointer("/health/ownership/emailMode")
        .and_then(serde_json::Value::as_str)
        == Some("hash")
}

fn canonicalize_audit_baseline_paths(value: &mut serde_json::Value) {
    for (old, new) in [
        ("deadCodeBaseline", "deadCode"),
        ("healthBaseline", "health"),
        ("dupesBaseline", "duplication"),
    ] {
        let target_absent = value
            .get("baselines")
            .and_then(serde_json::Value::as_object)
            .is_none_or(|b| !b.contains_key(new));
        if !target_absent {
            continue;
        }
        let Some(entry) = value
            .get_mut("audit")
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|audit| audit.remove(old))
        else {
            continue;
        };
        if entry.is_null() {
            continue;
        }
        if let Some(root) = value.as_object_mut()
            && let Some(baselines) = root
                .entry("baselines")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
        {
            baselines.insert(new.into(), entry);
        }
    }
}

fn canonicalize_rule_aliases(value: &mut serde_json::Value) {
    let Some(rules) = value
        .get_mut("rules")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let renames: Vec<(String, &'static str)> = rules
        .keys()
        .filter_map(|key| {
            let replacement = super::super::rules::replacement_rule_code(key)?;
            (!rules.contains_key(replacement)).then(|| (key.clone(), replacement))
        })
        .collect();
    for (old, new) in renames {
        if let Some(entry) = rules.remove(&old) {
            rules.insert(new.into(), entry);
        }
    }
}

fn uses_v3_config_names(value: &serde_json::Value) -> bool {
    let unknown = |item: &serde_json::Value| {
        item.get("rules").is_some_and(|rules| {
            !super::super::rules::find_unknown_rule_keys(rules, "rules").is_empty()
        })
    };
    let old_duplication_mode = value
        .pointer("/duplication/mode")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|mode| crate::removed_v3_mode_replacement(mode).is_some());
    OLD_DUPLICATION_KEYS.iter().any(|&(pointer, old)| {
        value
            .pointer(pointer)
            .and_then(|section| section.get(old))
            .is_some()
    }) || old_duplication_mode
        || value.pointer("/baselines/dead_code").is_some()
        || value.pointer("/audit/failOnWarnings").is_some()
        || value.pointer("/workspaces/packages").is_some()
        || value.pointer("/security/categories").is_some()
        || unknown(value)
        || value["overrides"]
            .as_array()
            .is_some_and(|items| items.iter().any(unknown))
}

fn format_unmigrated_extends_error(root: &Path, source_path: &Path) -> miette::Report {
    let display_path = source_path
        .strip_prefix(root)
        .unwrap_or(source_path)
        .to_string_lossy()
        .replace('\\', "/");
    if in_package(source_path) {
        return miette::miette!(
            "The extended package file {display_path} has v3 settings that the migration cannot apply to this project. Update the npm package to a version with a v4 config."
        );
    }
    let guarded = if display_path.starts_with('-') {
        format!("./{display_path}")
    } else {
        display_path.clone()
    };
    if let Some(arg) = fallow_types::display_text::shell_word(&guarded) {
        return miette::miette!(
            "Migrate the extended config {display_path} first with fallow migrate v4 --write --config {arg}"
        );
    }
    miette::miette!(
        "Migrate the extended config {display_path} first with fallow migrate v4 --write"
    )
}

/// The refusal of the resolver for a source outside the root of the run.
const OUTSIDE_EXTENDS: &str = "Cannot migrate a config with an extends source outside the project";

/// Add the command that works for a config below the project root.
fn name_config_form(error: miette::Report) -> miette::Report {
    if error.to_string() != OUTSIDE_EXTENDS {
        return error;
    }
    miette::miette!(
        "{OUTSIDE_EXTENDS}. From the project root, run `fallow migrate v4 --write --config <file>` with the path of this config"
    )
}

impl FallowConfig {
    /// The `ignoreExports` rules of a config that has no own list. The load
    /// has no fetcher, so a remote source is an error.
    pub(crate) fn inherited_ignore_exports(
        path: &Path,
    ) -> Result<Vec<crate::IgnoreExportRule>, String> {
        let config = Self::load(path).map_err(|error| error.to_string())?;
        if config.outside_keys.covers("ignoreExports") {
            return Err("a config outside the project supplies them".into());
        }
        Ok(config.ignore_exports)
    }

    /// Return the local in-repo `extends` ancestors of `path` in topological order
    /// (parents before children), excluding `path` itself and `node_modules` packages,
    /// alongside the pre-upgrade merged JSON for each resolved local config.
    ///
    /// # Errors
    ///
    /// Returns an error if the extends chain has a cycle, exceeds the depth limit,
    /// references a remote URL, escapes `root`, or cannot be read.
    pub fn migration_extends_order(
        root: &Path,
        path: &Path,
    ) -> Result<(Vec<PathBuf>, FxHashMap<PathBuf, serde_json::Value>), miette::Report> {
        let confined_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let canonical = dunce::canonicalize(path).map_err(|e| {
            miette::miette!(
                "Config file not found or unresolvable: {}: {}",
                path.display(),
                e
            )
        })?;
        let mut resolver = ExtendsResolver::new(ConfigLoadOptions::new(false))
            .with_confined_root(confined_root.clone());
        resolver.migrating = true;
        resolver
            .resolve_local(&canonical, 0)
            .map_err(name_config_form)?;
        let ancestors = resolver
            .local_topo
            .into_iter()
            .filter(|entry| {
                entry != &canonical
                    && entry.starts_with(&confined_root)
                    && !entry
                        .components()
                        .any(|part| part.as_os_str() == "node_modules")
            })
            .collect();
        let pre_upgrade_merged = resolver
            .resolved
            .into_iter()
            .filter_map(|(id, resolved)| match id {
                ConfigResourceId::Local(local_path) => Some((local_path, resolved.value)),
                ConfigResourceId::Remote(_) => None,
            })
            .collect();
        Ok((ancestors, pre_upgrade_merged))
    }

    /// Return whether a single parsed config document contains v3 keys or names
    /// that require migration before v4 can load it.
    #[must_use]
    pub fn value_needs_v4_upgrade(value: &serde_json::Value) -> bool {
        Self::value_has_known_v3_signal(value) || uses_v3_config_names(value)
    }

    /// Return whether a parsed config document contains Fallow-specific v3 keys,
    /// known v3 rule aliases, or short clone keys (ignoring arbitrary unknown
    /// rule keys that may belong to another tool's JSON config).
    #[must_use]
    pub fn value_has_known_v3_signal(value: &serde_json::Value) -> bool {
        let has_known_alias = |item: &serde_json::Value| {
            item.get("rules")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|rules| {
                    rules
                        .keys()
                        .any(|key| super::super::rules::replacement_rule_code(key).is_some())
                })
        };
        let old_duplication = OLD_DUPLICATION_KEYS.iter().any(|&(pointer, old)| {
            value
                .pointer(pointer)
                .and_then(|section| section.get(old))
                .is_some()
        });
        let old_paths = ["deadCodeBaseline", "healthBaseline", "dupesBaseline"]
            .iter()
            .any(|key| value["audit"].get(key).is_some());
        let needs_clone_keys = value
            .pointer("/duplication/ignoredClones")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|keys| {
                keys.iter()
                    .filter_map(serde_json::Value::as_str)
                    .any(|key| !super::super::is_valid_ignored_clone_key(key))
            });
        let old_duplication_mode = value
            .pointer("/duplication/mode")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|mode| crate::removed_v3_mode_replacement(mode).is_some());
        old_duplication
            || old_duplication_mode
            || old_paths
            || needs_clone_keys
            || value.get("regression").is_some()
            || value.pointer("/baselines/dead_code").is_some()
            || value.pointer("/audit/failOnWarnings").is_some()
            || value.pointer("/workspaces/packages").is_some()
            || value.pointer("/security/categories").is_some()
            || has_removed_email_mode_hash(value)
            || has_known_alias(value)
            || value["overrides"]
                .as_array()
                .is_some_and(|items| items.iter().any(has_known_alias))
    }

    /// Return the merged keys before typed deserialization for config upgrades.
    /// Keep authored rule aliases and mode names that the current binary cannot load.
    /// Return the package sources that need an upstream config upgrade alongside the keys.
    ///
    /// # Errors
    ///
    /// Refuse remote and outside sources. A migration can write settings from
    /// the merged document to disk, so each source must be in the project.
    pub fn migration_input(
        root: &Path,
        path: &Path,
        check_inherited: impl FnMut(&serde_json::Value, &serde_json::Value, &Path) -> Result<(), String>,
    ) -> Result<(serde_json::Value, Vec<PathBuf>), miette::Report> {
        Self::migration_input_with_overrides(root, path, &FxHashMap::default(), check_inherited)
    }

    /// Like [`Self::migration_input`], but substitutes in-memory upgraded config
    /// values for canonical paths present in `overrides`.
    ///
    /// # Errors
    ///
    /// Same as [`Self::migration_input`].
    pub fn migration_input_with_overrides(
        root: &Path,
        path: &Path,
        overrides: &FxHashMap<PathBuf, serde_json::Value>,
        mut check_inherited: impl FnMut(
            &serde_json::Value,
            &serde_json::Value,
            &Path,
        ) -> Result<(), String>,
    ) -> Result<(serde_json::Value, Vec<PathBuf>), miette::Report> {
        let confined_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let mut packages = Vec::new();
        let mut resolver = ExtendsResolver::new(ConfigLoadOptions::new(false))
            .with_overrides(overrides.clone())
            .with_confined_root(confined_root.clone());
        resolver.migrating = true;
        let mut merged = resolver.resolve_local(path, 0).map_err(name_config_form)?;
        // A v3 child can override individual fields of a migrated parent.
        // Reject unmigrated parents below. The CLI checks conflicts in the child.
        for (pointer, old) in OLD_DUPLICATION_KEYS {
            if let Some(section) = merged
                .pointer_mut(pointer)
                .and_then(serde_json::Value::as_object_mut)
                && let Some(value) = section.remove(old)
            {
                deep_merge_json(
                    section
                        .entry("duplication")
                        .or_insert(serde_json::Value::Null),
                    value,
                );
            }
        }
        for source in resolver.local_values.iter().skip(1) {
            if !source.path.starts_with(&confined_root) {
                return Err(name_config_form(miette::miette!("{OUTSIDE_EXTENDS}")));
            }
            let value = &source.value;
            if let Some(local) = resolver.local_values.first() {
                check_inherited(&local.value, value, &source.path)
                    .map_err(|message| miette::miette!("{message}"))?;
            }
            let threshold = value["duplication"]["threshold"].as_f64();
            if threshold == Some(0.0)
                || (threshold.is_some() && merged["duplication"]["threshold"].as_f64() == Some(0.0))
            {
                return Err(miette::miette!(
                    "Remove the inherited duplication.threshold before migrating a disabled v3 gate"
                ));
            }
            let old_paths = ["deadCodeBaseline", "healthBaseline", "dupesBaseline"]
                .iter()
                .any(|key| value["audit"].get(key).is_some());
            // A package keeps its v3 section name, and `merged` has the v4 name.
            let inherited_clones = value
                .pointer("/duplication/ignoredClones")
                .or_else(|| value.pointer("/duplicates/ignoredClones"));
            let needs_clone_keys = inherited_clones == merged.pointer("/duplication/ignoredClones")
                && inherited_clones
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|keys| {
                        keys.iter()
                            .filter_map(serde_json::Value::as_str)
                            .any(|key| !super::super::is_valid_ignored_clone_key(key))
                    });
            let needs_upgrade = old_paths
                || needs_clone_keys
                || value.get("regression").is_some()
                || uses_v3_config_names(value)
                || has_removed_email_mode_hash(value);
            if !needs_upgrade {
                continue;
            }
            if !old_paths
                && !needs_clone_keys
                && value.get("regression").is_none()
                && in_package(&source.path)
            {
                packages.push(source.path.clone());
            } else {
                return Err(format_unmigrated_extends_error(root, &source.path));
            }
        }
        Ok((merged, packages))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ConfigLoadOptions, RemoteExtendsFetcher};
    use crate::FallowConfig;
    use std::sync::Arc;
    use std::time::Duration;

    #[derive(Debug)]
    struct NpmConfig;

    impl RemoteExtendsFetcher for NpmConfig {
        fn fetch(&self, _url: &str, _timeout: Duration) -> Result<serde_json::Value, String> {
            Ok(serde_json::json!({"extends": "npm:shared-config"}))
        }
    }

    #[test]
    fn a_remote_config_finds_an_npm_package_from_the_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let package = root.join("node_modules/shared-config");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"shared-config","main":"c.json"}"#,
        )
        .unwrap();
        std::fs::write(package.join("c.json"), r#"{"entry":["src/shared.ts"]}"#).unwrap();
        let config = root.join(".fallowrc.json");
        std::fs::write(&config, r#"{"extends":"https://example.com/base.json"}"#).unwrap();

        // The test process runs in the crate directory, not in `root`.
        let options = || ConfigLoadOptions::new(true).with_remote_fetcher(Arc::new(NpmConfig));
        for loaded in [
            FallowConfig::load_for_root(&config, root, options()),
            FallowConfig::load_with_options(&config, options()),
        ] {
            assert_eq!(loaded.unwrap().entry, ["src/shared.ts"]);
        }
    }

    #[test]
    fn a_refused_parent_names_the_config_option() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("packages/web");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(dir.path().join(".fallowrc.json"), "{}").unwrap();
        let config = child.join(".fallowrc.json");
        std::fs::write(&config, r#"{"extends":"../../.fallowrc.json"}"#).unwrap();
        for error in [
            FallowConfig::migration_extends_order(&child, &config).unwrap_err(),
            FallowConfig::migration_input(&child, &config, |_, _, _| Ok(())).unwrap_err(),
        ] {
            let error = error.to_string();
            assert!(
                error.contains("fallow migrate v4 --write --config <file>"),
                "{error}"
            );
        }
    }

    #[test]
    fn removed_email_mode_hash_is_detected_as_v3_signal_and_reports_package_source() {
        let hash_doc = serde_json::json!({"health":{"ownership":{"emailMode":"hash"}}});
        let anonymized_doc = serde_json::json!({"health":{"ownership":{"emailMode":"anonymized"}}});
        assert!(FallowConfig::value_has_known_v3_signal(&hash_doc));
        assert!(FallowConfig::value_needs_v4_upgrade(&hash_doc));
        assert!(!FallowConfig::value_has_known_v3_signal(&anonymized_doc));
        assert!(!FallowConfig::value_needs_v4_upgrade(&anonymized_doc));

        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let package = root.join("node_modules/@acme/fallow");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@acme/fallow","main":"c.json"}"#,
        )
        .unwrap();
        let package_config = package.join("c.json");
        std::fs::write(
            &package_config,
            r#"{"health":{"ownership":{"emailMode":"hash"}}}"#,
        )
        .unwrap();
        let config = root.join(".fallowrc.json");
        std::fs::write(&config, r#"{"extends":"npm:@acme/fallow"}"#).unwrap();

        let (merged, packages) =
            FallowConfig::migration_input(&root, &config, |_, _, _| Ok(())).unwrap();
        assert_eq!(merged["health"]["ownership"]["emailMode"], "anonymized");
        assert_eq!(packages, vec![package_config.clone()]);

        for unusable in [
            r#"{"audit":{"dupesBaseline":"b.json"}}"#,
            r#"{"duplicates":{"ignoredClones":["dup:61b693d8:2"]}}"#,
            r#"{"duplication":{"ignoredClones":["dup:61b693d8:2"]}}"#,
        ] {
            std::fs::write(&package_config, unusable).unwrap();
            let error = FallowConfig::migration_input(&root, &config, |_, _, _| Ok(()))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("node_modules/@acme/fallow/c.json")
                    && error.contains("Update the npm package")
                    && !error.contains("fallow migrate"),
                "{error}"
            );
        }

        let local_parent = root.join("base.json");
        std::fs::write(
            &local_parent,
            r#"{"health":{"ownership":{"emailMode":"hash"}}}"#,
        )
        .unwrap();
        std::fs::write(&config, r#"{"extends":"./base.json"}"#).unwrap();
        let error = FallowConfig::migration_input(&root, &config, |_, _, _| Ok(()))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("base.json") && error.contains("fallow migrate v4 --write --config"),
            "{error}"
        );
    }
}
