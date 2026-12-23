//! nyc plugin.
//!
//! Detects nyc (Istanbul coverage) projects and marks config files as always
//! used. Credits the shared configs in `extends` and the modules in `require`.

use std::path::Path;

use fallow_config::PackageJson;

use super::config_modules::{config_dir, credit_module, read_data_config};
use super::config_parser::ParsedConfigAst;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["nyc"];

const CONFIG_PATTERNS: &[&str] = &[
    ".nycrc",
    ".nycrc.{json,yml,yaml}",
    "nyc.config.{js,cjs,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["nyc"];

/// The options that name modules which nyc loads.
const MODULE_KEYS: &[&str] = &["extends", "require"];

pub struct NycPlugin;

impl Plugin for NycPlugin {
    fn name(&self) -> &'static str {
        "nyc"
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

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// Read the `nyc` key of the manifest. nyc merges it with a config file.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if let Some(config) = pkg.inline_tool_config("nyc") {
            for value in MODULE_KEYS.iter().filter_map(|key| config.get(key)) {
                let items = value
                    .as_array()
                    .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
                for module in items.iter().filter_map(serde_json::Value::as_str) {
                    credit_module(&mut result, root, module);
                }
            }
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let modules = read_data_config(ast, |ast| {
            MODULE_KEYS
                .iter()
                .flat_map(|key| ast.string_or_array(&[key]))
                .collect::<Vec<_>>()
        });
        for module in modules {
            credit_module(&mut result, config_dir(ast, root), &module);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modules_of_the_parsed_manifest_are_credited() {
        let root = std::env::temp_dir().join("fallow-nyc-manifest");
        let manifest: PackageJson = serde_json::from_str(
            r#"{"nyc":{"extends":"@istanbuljs/nyc-config-typescript","require":["./hooks.js"]}}"#,
        )
        .expect("parse manifest");
        let result = NycPlugin.resolve_package_json(&manifest, &root);
        assert_eq!(
            result.referenced_dependencies,
            ["@istanbuljs/nyc-config-typescript"]
        );
        assert_eq!(result.setup_files, [root.join("hooks.js")]);
    }

    #[test]
    fn extends_and_require_are_credited_in_each_format() {
        let root = std::env::temp_dir().join("fallow-nyc");
        for (file, source) in [
            (
                ".nycrc",
                r#"{"extends":"@istanbuljs/nyc-config-typescript","require":["./hooks.js"]}"#,
            ),
            (
                ".nycrc.json",
                r#"{"extends":["@istanbuljs/nyc-config-typescript"],"require":["./hooks.js"]}"#,
            ),
            (
                ".nycrc.yml",
                "extends: '@istanbuljs/nyc-config-typescript'\nrequire: [./hooks.js]\n",
            ),
            (
                "nyc.config.js",
                "module.exports = { extends: '@istanbuljs/nyc-config-typescript', require: [`./hooks.js`] };",
            ),
        ] {
            let result = NycPlugin.resolve_fixture(&root.join(file), source, Path::new(&root));
            assert_eq!(
                result.referenced_dependencies,
                ["@istanbuljs/nyc-config-typescript"],
                "{file}"
            );
            assert_eq!(result.setup_files, [root.join("hooks.js")], "{file}");
        }
    }
}
