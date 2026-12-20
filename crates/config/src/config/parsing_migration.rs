use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::{
    ConfigLoadOptions, ExtendsResolver, FallowConfig, OLD_DUPLICATION_KEYS, deep_merge_json,
};

fn uses_v3_config_names(value: &serde_json::Value) -> bool {
    let unknown = |item: &serde_json::Value| {
        item.get("rules").is_some_and(|rules| {
            !super::super::rules::find_unknown_rule_keys(rules, "rules").is_empty()
        })
    };
    OLD_DUPLICATION_KEYS.iter().any(|&(pointer, old)| {
        value
            .pointer(pointer)
            .and_then(|section| section.get(old))
            .is_some()
    }) || value.pointer("/baselines/deadCode").is_some()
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

impl FallowConfig {
    /// Return the local in-repo `extends` ancestors of `path` in topological order
    /// (parents before children), excluding `path` itself and `node_modules` packages.
    ///
    /// # Errors
    ///
    /// Returns an error if the extends chain has a cycle, exceeds the depth limit,
    /// references a remote URL, or cannot be read.
    pub fn migration_extends_order(
        root: &Path,
        path: &Path,
    ) -> Result<Vec<PathBuf>, miette::Report> {
        let canonical = dunce::canonicalize(path).map_err(|e| {
            miette::miette!(
                "Config file not found or unresolvable: {}: {}",
                path.display(),
                e
            )
        })?;
        let mut resolver = ExtendsResolver::new(ConfigLoadOptions::new(false));
        resolver.migrating = true;
        resolver.resolve_local(&canonical, 0)?;
        Ok(resolver
            .local_topo
            .into_iter()
            .filter(|entry| {
                entry != &canonical
                    && entry.starts_with(root)
                    && !entry
                        .components()
                        .any(|part| part.as_os_str() == "node_modules")
            })
            .collect())
    }

    /// Return whether a single parsed config document contains v3 keys or names
    /// that require migration before v4 can load it.
    #[must_use]
    pub fn value_needs_v4_upgrade(value: &serde_json::Value) -> bool {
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
        old_paths
            || needs_clone_keys
            || value.get("regression").is_some()
            || uses_v3_config_names(value)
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
        let mut packages = Vec::new();
        let mut resolver =
            ExtendsResolver::new(ConfigLoadOptions::new(false)).with_overrides(overrides.clone());
        resolver.migrating = true;
        let mut merged = resolver.resolve_local(path, 0)?;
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
            if !source.path.starts_with(root) {
                return Err(miette::miette!(
                    "Cannot migrate a config with an extends source outside the project"
                ));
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
            let inherited_clones = value.pointer("/duplication/ignoredClones");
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
                || uses_v3_config_names(value);
            if !needs_upgrade {
                continue;
            }
            if !old_paths
                && !needs_clone_keys
                && value.get("regression").is_none()
                && source
                    .path
                    .components()
                    .any(|part| part.as_os_str() == "node_modules")
            {
                packages.push(source.path.clone());
            } else {
                return Err(format_unmigrated_extends_error(root, &source.path));
            }
        }
        Ok((merged, packages))
    }
}
