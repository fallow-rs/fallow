//! Nitro plugin.
//!
//! Detects Nitro server engine projects and marks config files as always used.

use std::path::Path;

use fallow_config::PackageJson;

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["nitropack"];

const ENTRY_PATTERNS: &[&str] = &[
    "server/**/*.{ts,js}",
    "routes/**/*.{ts,js}",
    "api/**/*.{ts,js}",
    "middleware/**/*.{ts,js}",
];

const ALWAYS_USED: &[&str] = &["nitro.config.{ts,js}"];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[("nitro.config.{ts,js}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = &["nitropack"];

pub struct NitroPlugin;

impl Plugin for NitroPlugin {
    fn name(&self) -> &'static str {
        "nitro"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// Nitro compiles production builds into a self-contained `.output`
    /// directory by bundling code and tracing external runtime packages.
    fn resolve_package_json(&self, _pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        result
            .set_production_output_bundling(super::production_output::nitro_package_bundling(root));
        result
    }
}
