//! release-it plugin.
//!
//! Detects release-it projects and marks config files as always used.
//! release-it loads each key of the `plugins` object at runtime, as a package
//! or as a local module, loads an `extends` value as a shared config, and runs
//! the shell commands in `hooks`. These references have no import in the
//! project, so the plugin credits them across JSON, JS/TS, YAML, and TOML
//! configs.

use std::path::Path;

use rustc_hash::FxHashMap;

use super::config_modules::{config_dir, read_data_config};
use super::config_parser::{self, ParsedConfigAst, lexical_normalize};
use super::{Plugin, PluginResult};
use crate::scripts;

const ENABLERS: &[&str] = &["release-it"];

// JSON5 stays activation-only because the parser reads it as a script.
const CONFIG_PATTERNS: &[&str] = &[".release-it.{json,jsonc,js,cjs,mjs,ts,cts,mts,yaml,yml,toml}"];

const ALWAYS_USED: &[&str] =
    &[".release-it.{json,jsonc,json5,js,cjs,mjs,ts,cts,mts,yaml,yml,toml}"];

const TOOLING_DEPENDENCIES: &[&str] = &["release-it"];

define_plugin! {
    struct ReleaseItPlugin => "release-it",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "release-it",
    resolve_config(ast, root) {
        let config_path = ast.path;
        let dir = config_dir(ast, root);
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);

        let parsed = if config_path.extension().and_then(|ext| ext.to_str()) == Some("toml") {
            extract_toml_config(ast.source)
        } else {
            read_data_config(ast, extract_ast_config)
        };

        for specifier in parsed.plugins.iter().chain(&parsed.extends) {
            credit_specifier(specifier, config_path, root, &mut result);
        }
        for command in &parsed.hooks {
            credit_hook_command(command, dir, &mut result);
        }

        result
    }
}

#[derive(Default)]
struct ReleaseItConfig {
    plugins: Vec<String>,
    extends: Vec<String>,
    hooks: Vec<String>,
}

fn extract_ast_config(ast: &ParsedConfigAst<'_, '_>) -> ReleaseItConfig {
    let hooks = ast
        .object_keys(&["hooks"])
        .into_iter()
        .flat_map(|key| ast.string_or_array(&["hooks", &key]))
        .collect();
    ReleaseItConfig {
        plugins: ast.object_keys(&["plugins"]),
        extends: ast.string_or_array(&["extends"]),
        hooks,
    }
}

fn extract_toml_config(source: &str) -> ReleaseItConfig {
    let Ok(root) = fallow_config::toml_input::from_str::<toml::Value>(source) else {
        return ReleaseItConfig::default();
    };
    let plugins = root
        .get("plugins")
        .and_then(toml::Value::as_table)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default();
    let extends = toml_string_or_array(root.get("extends"));
    let hooks = root
        .get("hooks")
        .and_then(toml::Value::as_table)
        .map(|table| {
            table
                .values()
                .flat_map(|value| toml_string_or_array(Some(value)))
                .collect()
        })
        .unwrap_or_default();
    ReleaseItConfig {
        plugins,
        extends,
        hooks,
    }
}

fn toml_string_or_array(value: Option<&toml::Value>) -> Vec<String> {
    match value {
        Some(toml::Value::String(s)) => vec![s.clone()],
        Some(toml::Value::Array(items)) => items
            .iter()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Credit packages and local script files invoked by one release-it hook command.
fn credit_hook_command(command: &str, cwd: &Path, result: &mut PluginResult) {
    let analysis = scripts::analyze_command(command, cwd, &FxHashMap::default());
    result
        .referenced_dependencies
        .extend(analysis.used_packages);
    for file in analysis.config_files.iter().chain(&analysis.entry_files) {
        let path = lexical_normalize(&cwd.join(file));
        if !result.setup_files.contains(&path) {
            result.setup_files.push(path);
        }
    }
}

/// Credit one module that release-it loads from its config.
///
/// A package specifier credits the package. A relative path names a local
/// module, so the plugin keeps that file reachable. A value with a scheme,
/// such as `github:owner/repo`, names neither and is skipped.
fn credit_specifier(specifier: &str, config_path: &Path, root: &Path, result: &mut PluginResult) {
    let specifier = specifier.trim();
    if config_parser::is_package_specifier(specifier) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(specifier));
        return;
    }
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return;
    }
    if let Some(relative) =
        config_parser::normalize_filesystem_config_path_buf(specifier, config_path, root)
    {
        result.setup_files.push(root.join(relative));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Build a platform-absolute path from a logical `/`-rooted string, so
    /// path resolution behaves the same on Windows.
    fn abs(logical: &str) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(format!("C:{}", logical.replace('/', "\\")))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(logical)
        }
    }

    fn resolve(config_path: &str, source: &str) -> PluginResult {
        ReleaseItPlugin.resolve_fixture(&abs(config_path), source, &abs("/project"))
    }

    #[test]
    fn credits_plugin_keys_as_dependencies() {
        let source = r#"
            export default {
                git: { requireCleanWorkingDir: false },
                plugins: {
                    "@release-it/conventional-changelog": { preset: "angular" },
                    "release-it-sample-plugin": {},
                    "@scope/release-plugin/subpath": {}
                }
            };
        "#;
        let result = resolve("/project/.release-it.mjs", source);
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@release-it/conventional-changelog".to_string()));
        assert!(deps.contains(&"release-it-sample-plugin".to_string()));
        assert!(deps.contains(&"@scope/release-plugin".to_string()));
    }

    #[test]
    fn credits_plugin_keys_from_json_config() {
        let source = r#"{
            "plugins": { "release-it-sample-plugin": { "enabled": true } }
        }"#;
        let result = resolve("/project/.release-it.json", source);
        assert_eq!(
            result.referenced_dependencies,
            vec!["release-it-sample-plugin".to_string()]
        );
    }

    #[test]
    fn keeps_relative_plugin_keys_as_files() {
        let source = r#"
            module.exports = {
                plugins: {
                    "./scripts/release-plugin.js": {},
                    "../shared/plugin.mjs": {}
                }
            };
        "#;
        let result = resolve("/project/packages/app/.release-it.cjs", source);
        assert!(result.referenced_dependencies.is_empty());
        assert!(
            result
                .setup_files
                .contains(&abs("/project/packages/app/scripts/release-plugin.js"))
        );
        assert!(
            result
                .setup_files
                .contains(&abs("/project/packages/shared/plugin.mjs"))
        );
    }

    #[test]
    fn credits_extends_package_and_skips_remote_source() {
        let package = resolve(
            "/project/.release-it.json",
            r#"{ "extends": "release-it-shared-config" }"#,
        );
        assert_eq!(
            package.referenced_dependencies,
            vec!["release-it-shared-config".to_string()]
        );

        let remote = resolve(
            "/project/.release-it.json",
            r#"{ "extends": "github:owner/release-config" }"#,
        );
        assert!(remote.referenced_dependencies.is_empty());
        assert!(remote.setup_files.is_empty());
    }

    #[test]
    fn credits_config_imports() {
        let source = r#"
            import { helper } from "release-config-helper";
            export default { plugins: {} };
        "#;
        let result = resolve("/project/.release-it.ts", source);
        assert_eq!(
            result.referenced_dependencies,
            vec!["release-config-helper".to_string()]
        );
    }

    #[test]
    fn config_without_plugins_credits_nothing() {
        let result = resolve("/project/.release-it.json", r#"{ "git": { "tag": true } }"#);
        assert!(result.referenced_dependencies.is_empty());
        assert!(result.setup_files.is_empty());
    }

    #[test]
    fn yaml_config_credits_plugins_and_hooks() {
        let source = "\
plugins:
  release-it-pnpm: {}
  ./release/plugin.js: {}
hooks:
  after:bump: node release/after-bump.js
";
        let result = resolve("/project/.release-it.yaml", source);
        assert_eq!(result.referenced_dependencies, ["release-it-pnpm"]);
        assert!(
            result
                .setup_files
                .contains(&abs("/project/release/plugin.js"))
        );
        assert!(
            result
                .setup_files
                .contains(&abs("/project/release/after-bump.js"))
        );
    }

    #[test]
    fn toml_config_credits_plugins_and_hooks() {
        let source = "\
[plugins.\"release-it-pnpm\"]

[hooks]
\"after:bump\" = \"node release/after-bump.js\"
";
        let result = resolve("/project/.release-it.toml", source);
        assert_eq!(result.referenced_dependencies, ["release-it-pnpm"]);
        assert!(
            result
                .setup_files
                .contains(&abs("/project/release/after-bump.js"))
        );
    }
}
