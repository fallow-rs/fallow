//! JSON definitions that ship with the binary.

use std::borrow::Cow;
use std::sync::OnceLock;

use fallow_config::ExternalPluginDef;
use rustc_hash::{FxHashMap, FxHashSet};

use super::plugin_diagnostics::{PluginDiagnostic, emit_plugin_diagnostics};
use super::{PluginRegistry, rust_plugin_names};

const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));

/// The source of a registered plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginOrigin {
    /// A Rust implementation in the binary.
    Rust,
    /// A JSON definition in the binary.
    Bundled,
    /// A plugin file or an inline definition from the project.
    External,
}

impl PluginRegistry {
    /// List each registration in precedence order. A project can extend a Rust
    /// plugin with a separate definition of the same name.
    pub fn plugin_origins(&self) -> impl Iterator<Item = (&str, PluginOrigin)> {
        self.plugins
            .iter()
            .map(|plugin| (plugin.name(), PluginOrigin::Rust))
            .chain(
                self.definitions
                    .iter()
                    .map(|(p, origin)| (p.name.as_str(), origin)),
            )
    }
}

impl super::AggregatedPluginResult {
    /// Exclude project replacements from built-in pattern lookups. A bundled
    /// plugin records a scope when active. Its replacement does not.
    #[must_use]
    pub fn plugin_names_for_builtin_patterns(&self) -> Cow<'_, [String]> {
        let mut names = Cow::Borrowed(self.active_plugins.as_slice());
        for plugin in definitions() {
            if names.contains(&plugin.name)
                && !self
                    .active_plugin_scopes
                    .iter()
                    .any(|(name, _)| name == &plugin.name)
            {
                names.to_mut().retain(|name| name != &plugin.name);
            }
        }
        names
    }
}

/// Parse the bundled files once. Rust plugins reserve their names even when inactive.
pub fn definitions() -> &'static [ExternalPluginDef] {
    static DEFINITIONS: OnceLock<Vec<ExternalPluginDef>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        let rust: FxHashSet<_> = rust_plugin_names().into_iter().collect();
        FILES
            .iter()
            .filter_map(
                |(file, json)| match serde_json::from_str::<ExternalPluginDef>(json) {
                    Ok(plugin) => (!rust.contains(plugin.name.as_str())).then_some(plugin),
                    Err(error) => {
                        tracing::warn!("Fallow could not read bundled plugin '{file}': {error}");
                        None
                    }
                },
            )
            .collect()
    })
}

/// Keep the borrowed slices for the config lookup API beside the parsed definitions.
pub(super) fn config_patterns(name: &str) -> Option<&'static [&'static str]> {
    static PATTERNS: OnceLock<FxHashMap<&str, Vec<&str>>> = OnceLock::new();
    PATTERNS
        .get_or_init(|| {
            definitions()
                .iter()
                .map(|plugin| {
                    (
                        plugin.name.as_str(),
                        plugin.config_patterns.iter().map(String::as_str).collect(),
                    )
                })
                .collect()
        })
        .get(name)
        .map(Vec::as_slice)
}

/// The registry shares the bundled definitions unless the project adds plugins.
pub(super) struct Definitions {
    pub(super) all: Cow<'static, [ExternalPluginDef]>,
    external_start: usize,
}

impl Definitions {
    pub(super) fn new(external: Vec<ExternalPluginDef>) -> Self {
        let bundled = definitions();
        if external.is_empty() {
            return Self {
                all: Cow::Borrowed(bundled),
                external_start: bundled.len(),
            };
        }
        let mut all = Vec::with_capacity(bundled.len() + external.len());
        for plugin in bundled {
            if external.iter().any(|ext| ext.name == plugin.name) {
                emit_plugin_diagnostics(
                    None,
                    &[PluginDiagnostic::BundledOverride {
                        plugin: plugin.name.clone(),
                    }],
                );
            } else {
                all.push(plugin.clone());
            }
        }
        let external_start = all.len();
        all.extend(external);
        Self {
            all: Cow::Owned(all),
            external_start,
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&ExternalPluginDef, PluginOrigin)> {
        self.bundled()
            .iter()
            .map(|p| (p, PluginOrigin::Bundled))
            .chain(self.external().iter().map(|p| (p, PluginOrigin::External)))
    }

    pub(super) fn bundled(&self) -> &[ExternalPluginDef] {
        &self.all[..self.external_start]
    }

    pub(super) fn external(&self) -> &[ExternalPluginDef] {
        &self.all[self.external_start..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_plugins_are_valid_and_have_unique_names() {
        let mut names: FxHashSet<_> = rust_plugin_names().into_iter().map(str::to_owned).collect();
        assert!(!FILES.is_empty());
        for &(file, json) in FILES {
            let plugin: ExternalPluginDef =
                serde_json::from_str(json).unwrap_or_else(|error| panic!("{file}: {error}"));
            assert!(!plugin.name.trim().is_empty(), "{file}: empty plugin name");
            assert!(
                names.insert(plugin.name.clone()),
                "{file}: duplicate plugin name '{}'",
                plugin.name
            );
            assert!(
                plugin.has_activation_condition(),
                "{file}: missing detection or enablers"
            );
            assert!(
                plugin.enablers.iter().all(|e| !e.trim().is_empty()),
                "{file}: empty enabler"
            );
            plugin
                .validate_user_globs()
                .unwrap_or_else(|errors| panic!("{file}: {errors:?}"));
        }
    }

    #[test]
    fn external_replacement_precedes_activation_and_keeps_rust_plugins() {
        let default = PluginRegistry::default();
        assert!(
            default
                .plugin_origins()
                .any(|item| item == ("grunt", PluginOrigin::Bundled))
        );
        let external = ExternalPluginDef {
            name: "grunt".into(),
            enablers: vec!["other-tool".into()],
            ..Default::default()
        };
        let registry = PluginRegistry::new(vec![external]);
        let origins: Vec<_> = registry
            .plugin_origins()
            .filter(|(name, _)| matches!(*name, "vite" | "grunt"))
            .collect();
        assert_eq!(
            origins,
            [
                ("vite", PluginOrigin::Rust),
                ("grunt", PluginOrigin::External)
            ]
        );
    }
}
