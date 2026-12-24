//! taze plugin.
//!
//! taze reads its config file by name to update dependencies, so no source
//! file imports the config.

use std::path::Path;

use super::config_parser::ParsedConfigAst;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["taze"];

const CONFIG_PATTERNS: &[&str] = &[
    "taze.config.{mts,cts,ts,mjs,cjs,js,json}",
    ".tazerc",
    ".tazerc.json",
];

const TOOLING_DEPENDENCIES: &[&str] = &["taze"];

pub struct TazePlugin;

impl Plugin for TazePlugin {
    fn name(&self) -> &'static str {
        "taze"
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

    /// taze searches for its config from the working directory upward, so a
    /// workspace package can use the config of the project root.
    fn project_root_always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, _root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        result
    }
}
