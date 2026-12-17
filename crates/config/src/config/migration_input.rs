use super::super::rule_keys;
use super::{ConfigLoadOptions, ExtendsResolver, FallowConfig};
use serde_json::Value;
use std::path::{Path, PathBuf};
impl FallowConfig {
    /// Return the merged keys before typed deserialization for config upgrades.
    /// Keep authored rule aliases and mode names that the current binary cannot load.
    ///
    /// # Errors
    ///
    /// Refuse remote and outside sources. A migration can write settings from
    /// the merged document to disk, so each source must be in the project.
    /// Also refuse an extended config for which `needs_upgrade` is true: the
    /// migration of the child does not edit that file. An extended config in
    /// `node_modules` belongs to a package, so its path is returned instead.
    pub fn migration_input(
        root: &Path,
        path: &Path,
        needs_upgrade: &dyn Fn(&Value) -> bool,
    ) -> Result<(Value, Vec<PathBuf>), miette::Report> {
        Self::checked_migration_input(root, path, needs_upgrade, |_, _, _| Ok(()))
    }

    /// Check each inherited document against the local config before upgrading.
    ///
    /// # Errors
    ///
    /// Returns a load error or the first rejected source.
    pub fn checked_migration_input(
        root: &Path,
        path: &Path,
        needs_upgrade: &dyn Fn(&Value) -> bool,
        mut check_inherited: impl FnMut(&Value, &Value, &Path) -> Result<(), String>,
    ) -> Result<(Value, Vec<PathBuf>), miette::Report> {
        let mut packages = Vec::new();
        let mut resolver = ExtendsResolver::new(ConfigLoadOptions::new(false));
        let merged = resolver.resolve_local(path, 0)?;
        for source in resolver.local_values.iter().skip(1) {
            if !source.path.starts_with(root) {
                return Err(miette::miette!(
                    "Cannot migrate a config with an extends source outside the project"
                ));
            }
            let value = &source.value;
            check_inherited(
                resolver.local_values[0].authored(),
                source.authored(),
                &source.path,
            )
            .map_err(|message| miette::miette!("{message}"))?;
            let threshold = value["duplicates"]["threshold"].as_f64();
            if threshold == Some(0.0)
                || (threshold.is_some() && merged["duplicates"]["threshold"].as_f64() == Some(0.0))
            {
                return Err(miette::miette!(
                    "Remove the inherited duplicates.threshold before migrating a disabled v3 gate"
                ));
            }
            rule_keys::check_migration_security_inheritance(
                &resolver.local_values,
                source,
                &merged,
            )?;
            let old_paths = ["deadCodeBaseline", "healthBaseline", "dupesBaseline"]
                .iter()
                .any(|key| value["audit"].get(key).is_some());
            let package = source
                .path
                .components()
                .any(|part| part.as_os_str() == "node_modules");
            let needs_upgrade = needs_upgrade(source.authored());
            if package && !old_paths && value.get("regression").is_none() && needs_upgrade {
                packages.push(source.path.clone());
            } else if old_paths || value.get("regression").is_some() || needs_upgrade {
                return Err(miette::miette!(
                    "Migrate the extended config {} first with fallow migrate v4 --config <path>",
                    source.path.display()
                ));
            }
        }
        Ok((merged, packages))
    }
}
