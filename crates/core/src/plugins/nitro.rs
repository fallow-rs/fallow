//! Nitro plugin.
//!
//! Detects Nitro server engine projects and marks config files as always used.

use std::path::Path;

use fallow_config::PackageJson;

use super::config_parser;
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["nitropack", "nitro"];

const EXTENSIONS: &str = "{ts,js,mts,mjs,cts,cjs}";

/// Nitro scans these directories under its server directory and loads every
/// module in them by convention.
const SCAN_DIRS: &[&str] = &["routes", "api", "middleware", "plugins", "modules"];

/// Nitro detects a root `server.<ext>` file as the server entry.
pub(super) const SERVER_ENTRY_PATTERN: &str = "server.{ts,js,mts,mjs,cts,cjs}";

const ENTRY_PATTERNS: &[&str] = &[
    SERVER_ENTRY_PATTERN,
    "server/**/*.{ts,js,mts,mjs,cts,cjs}",
    "routes/**/*.{ts,js,mts,mjs,cts,cjs}",
    "api/**/*.{ts,js,mts,mjs,cts,cjs}",
    "middleware/**/*.{ts,js,mts,mjs,cts,cjs}",
];

const CONFIG_PATTERNS: &[&str] = &["nitro.config.{js,ts,mjs,cjs,mts,cts}"];

// Nitro loads both module and data configs through c12.
pub(super) const CONFIG_FILES: &[&str] = &[
    "nitro.config.js",
    "nitro.config.ts",
    "nitro.config.mjs",
    "nitro.config.cjs",
    "nitro.config.mts",
    "nitro.config.cts",
    "nitro.config.json",
    "nitro.config.jsonc",
    "nitro.config.json5",
    "nitro.config.yaml",
    "nitro.config.yml",
    "nitro.config.toml",
];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] =
    &[("nitro.config.{js,ts,mjs,cjs,mts,cts}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = ENABLERS;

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

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_FILES
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// A configured `serverDir` replaces the default scan directories. The
    /// root `server` entry stays, because Nitro looks for it in the project
    /// root.
    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(server_dir) =
            config_parser::extract_config_string(source, config_path, &["serverDir"])
        else {
            return result;
        };
        let raw = server_dir.trim();
        let prefix = if matches!(raw, "." | "./" | "") {
            String::new()
        } else {
            let Some(dir) = config_parser::normalize_config_path(raw, config_path, root) else {
                return result;
            };
            match dir.trim_matches('/') {
                "" | "." => String::new(),
                dir => format!("{}/", globset::escape(dir)),
            }
        };
        result.replace_entry_patterns = true;
        result.entry_patterns = std::iter::once(PathRule::new(SERVER_ENTRY_PATTERN))
            .chain(
                SCAN_DIRS
                    .iter()
                    .map(|dir| PathRule::new(format!("{prefix}{dir}/**/*.{EXTENSIONS}"))),
            )
            .collect();
        result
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

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(result: &PluginResult) -> Vec<&str> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect()
    }

    fn resolve(source: &str) -> PluginResult {
        let root = Path::new("/project");
        NitroPlugin.resolve_config(&root.join("nitro.config.ts"), source, root)
    }

    #[test]
    fn default_entries_include_root_server_and_server_dir() {
        assert!(ENTRY_PATTERNS.contains(&"server.{ts,js,mts,mjs,cts,cjs}"));
        assert!(ENTRY_PATTERNS.contains(&"server/**/*.{ts,js,mts,mjs,cts,cjs}"));
    }

    #[test]
    fn dot_server_dir_scans_project_root_directories() {
        let result = resolve(r#"export default { serverDir: "." };"#);
        assert!(result.replace_entry_patterns);
        let entries = patterns(&result);
        assert!(entries.contains(&"server.{ts,js,mts,mjs,cts,cjs}"));
        for dir in ["routes", "plugins", "modules"] {
            let expected = format!("{dir}/**/*.{{ts,js,mts,mjs,cts,cjs}}");
            assert!(entries.contains(&expected.as_str()), "{dir}: {entries:?}");
        }
    }

    #[test]
    fn custom_server_dir_replaces_default_scan_directories() {
        let result = resolve(r#"export default { serverDir: "backend" };"#);
        let entries = patterns(&result);
        assert!(entries.contains(&"backend/plugins/**/*.{ts,js,mts,mjs,cts,cjs}"));
        assert!(!entries.iter().any(|p| p.starts_with("server/")));
        assert!(!entries.contains(&"routes/**/*.{ts,js,mts,mjs,cts,cjs}"));
    }

    #[test]
    fn config_without_server_dir_keeps_defaults() {
        let result = resolve(r"export default { preset: 'node' };");
        assert!(!result.replace_entry_patterns);
        assert!(result.entry_patterns.is_empty());
    }
}
