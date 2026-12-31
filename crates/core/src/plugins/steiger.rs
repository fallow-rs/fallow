//! Steiger plugin.
//!
//! Steiger is a file-structure and architecture linter (such as Feature-Sliced
//! Design) configured via cosmiconfig. Its JS and TS config files are loaded by
//! name and import rule plugins such as `@feature-sliced/steiger-plugin`.

use std::path::Path;

use super::config_parser::ParsedConfigAst;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["steiger"];

const CONFIG_PATTERNS: &[&str] = &[
    "steiger.config.{js,ts,cjs,mjs}",
    ".steigerrc",
    ".steigerrc.{json,yaml,yml,js,ts,cjs,mjs}",
    ".config/steigerrc",
    ".config/steigerrc.{json,yaml,yml,js,ts,cjs,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["steiger"];
const SCRIPT_CONFIG_BINARIES: &[&str] = &["steiger"];

pub struct SteigerPlugin;

impl Plugin for SteigerPlugin {
    fn name(&self) -> &'static str {
        "steiger"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    /// Steiger searches upward to the repository root for its configuration, so
    /// a workspace package can use a config file at the project root.
    fn project_root_always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("steiger")
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        SCRIPT_CONFIG_BINARIES
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, _root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        result
    }
}
