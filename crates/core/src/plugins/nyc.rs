//! nyc plugin.
//!
//! Detects nyc (Istanbul coverage) projects and marks config files as always
//! used. Credits the shared configs in `extends` and the modules in `require`.

use std::path::Path;

use fallow_config::PackageJson;

use super::config_parser::ParsedConfigAst;
use super::module_request::{is_local_module_specifier, push_local_module};
use super::{Plugin, PluginResult};
use crate::discover::project_read::read_project_file;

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
    fn resolve_package_json(&self, _pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let manifest = read_project_file(root, &root.join("package.json"))
            .and_then(|source| serde_json::from_str::<serde_json::Value>(&source).ok());
        if let Some(config) = manifest.as_ref().and_then(|manifest| manifest.get("nyc")) {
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
        let is_yaml = ast
            .path
            .extension()
            .is_none_or(|ext| ext == "yml" || ext == "yaml");
        let modules = if is_yaml {
            yaml_modules(ast.source)
        } else {
            for import in ast.imports() {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(&import));
            }
            MODULE_KEYS
                .iter()
                .flat_map(|key| ast.string_or_array(&[key]))
                .collect()
        };
        let config_dir = ast
            .path
            .parent()
            .filter(|dir| dir.is_absolute())
            .unwrap_or(root);
        for module in modules {
            credit_module(&mut result, config_dir, &module);
        }
        result
    }
}

fn credit_module(result: &mut PluginResult, dir: &Path, module: &str) {
    if is_local_module_specifier(module) {
        push_local_module(result, dir, module);
    } else {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(module));
    }
}

/// Read the module options of a YAML config. nyc reads `.nycrc` as JSON, which
/// is also valid YAML.
fn yaml_modules(source: &str) -> Vec<String> {
    let Ok(document) = fallow_config::yaml::parse(source) else {
        return Vec::new();
    };
    let mut modules = Vec::new();
    for value in MODULE_KEYS
        .iter()
        .filter_map(|key| document.root().get(key))
    {
        modules.extend(value.as_str().map(str::to_owned));
        modules.extend(
            value
                .as_sequence()
                .into_iter()
                .flatten()
                .filter_map(|item| item.as_str().map(str::to_owned)),
        );
    }
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_extends_is_credited() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"nyc":{"extends":"@istanbuljs/nyc-config-typescript"}}"#,
        )
        .expect("write manifest");
        let result = NycPlugin.resolve_package_json(&PackageJson::default(), dir.path());
        assert_eq!(
            result.referenced_dependencies,
            ["@istanbuljs/nyc-config-typescript"]
        );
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
                "module.exports = { extends: '@istanbuljs/nyc-config-typescript', require: ['./hooks.js'] };",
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
