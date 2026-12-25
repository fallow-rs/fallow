//! semantic-release plugin.
//!
//! Detects semantic-release projects and marks config files as always used.
//! Parses JS/CJS/MJS, JSON, YAML, extensionless `.releaserc`, and `package.json`
//! `release` configs to credit `extends`, `plugins` (packages and local files),
//! and shell commands configured under `@semantic-release/exec`.

use std::path::Path;

use oxc_ast::ast::{ArrayExpressionElement, Expression, ObjectPropertyKind, PropertyKey};
use rustc_hash::FxHashMap;

use super::config_modules::{config_dir, credit_module, read_data_config};
use super::config_parser::{self, ParsedConfigAst, lexical_normalize};
use super::{Plugin, PluginResult};
use crate::scripts;

const ENABLERS: &[&str] = &["semantic-release"];

const CONFIG_PATTERNS: &[&str] = &[
    "release.config.{js,cjs,mjs}",
    ".releaserc",
    ".releaserc.{json,yaml,yml,js,cjs,mjs}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &[
    "semantic-release",
    "@semantic-release/commit-analyzer",
    "@semantic-release/release-notes-generator",
    "@semantic-release/changelog",
    "@semantic-release/npm",
    "@semantic-release/github",
    "@semantic-release/git",
];

define_plugin! {
    struct SemanticReleasePlugin => "semantic-release",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "release",
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);

        let parsed = read_data_config(ast, extract_semantic_release_config);
        for module in parsed.extends.iter().chain(&parsed.plugins) {
            credit_module(&mut result, dir, module);
        }
        for command in &parsed.exec_commands {
            credit_exec_command(command, dir, &mut result);
        }

        result
    }
}

#[derive(Default)]
struct SemanticReleaseConfig {
    extends: Vec<String>,
    plugins: Vec<String>,
    exec_commands: Vec<String>,
}

fn extract_semantic_release_config(ast: &ParsedConfigAst<'_, '_>) -> SemanticReleaseConfig {
    SemanticReleaseConfig {
        extends: ast.string_or_array(&["extends"]),
        plugins: ast.shallow_strings("plugins"),
        exec_commands: extract_exec_commands(ast),
    }
}

/// Extract `*Cmd` shell commands from `["@semantic-release/exec", { ... }]`
/// tuples in `plugins`.
fn extract_exec_commands(ast: &ParsedConfigAst<'_, '_>) -> Vec<String> {
    ast.read(|program| {
        let obj = config_parser::find_config_object(program)?;
        let plugins = config_parser::property_expr(obj, "plugins")
            .and_then(config_parser::array_expression)?;
        let mut commands = Vec::new();
        for element in &plugins.elements {
            let Some(Expression::ArrayExpression(tuple)) = element.as_expression() else {
                continue;
            };
            let Some(name) = tuple
                .elements
                .first()
                .and_then(ArrayExpressionElement::as_expression)
                .and_then(config_parser::expression_to_string)
            else {
                continue;
            };
            if name != "@semantic-release/exec" {
                continue;
            }
            let Some(options) = tuple
                .elements
                .get(1)
                .and_then(ArrayExpressionElement::as_expression)
                .and_then(config_parser::object_expression)
            else {
                continue;
            };
            for prop in &options.properties {
                let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                    continue;
                };
                let key_name = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                    PropertyKey::StringLiteral(lit) => lit.value.as_str(),
                    _ => None,
                };
                if key_name.is_some_and(|key| key.ends_with("Cmd"))
                    && let Some(cmd) = config_parser::expression_to_string(&prop.value)
                {
                    commands.push(cmd);
                }
            }
        }
        Some(commands)
    })
    .unwrap_or_default()
}

fn credit_exec_command(command: &str, cwd: &Path, result: &mut PluginResult) {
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn resolve_config_plugins_shallow_strings() {
        let source = r#"
            module.exports = {
                plugins: [
                    "@semantic-release/commit-analyzer",
                    "@semantic-release/release-notes-generator",
                    "@semantic-release/npm",
                    "@semantic-release/github"
                ]
            };
        "#;
        let plugin = SemanticReleasePlugin;
        let result = plugin.resolve_fixture(
            Path::new("release.config.js"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@semantic-release/commit-analyzer".to_string()));
        assert!(deps.contains(&"@semantic-release/release-notes-generator".to_string()));
        assert!(deps.contains(&"@semantic-release/npm".to_string()));
        assert!(deps.contains(&"@semantic-release/github".to_string()));
    }

    #[test]
    fn resolve_config_plugins_with_options_skipped() {
        let source = r#"
            module.exports = {
                plugins: [
                    "@semantic-release/commit-analyzer",
                    ["@semantic-release/release-notes-generator", { preset: "angular" }],
                    "@semantic-release/npm"
                ]
            };
        "#;
        let plugin = SemanticReleasePlugin;
        let result = plugin.resolve_fixture(
            Path::new("release.config.js"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@semantic-release/commit-analyzer".to_string()));
        assert!(deps.contains(&"@semantic-release/npm".to_string()));
    }

    #[test]
    fn resolve_config_imports() {
        let source = r#"
            import { createConfig } from 'semantic-release';
            module.exports = {
                plugins: ["@semantic-release/npm"]
            };
        "#;
        let plugin = SemanticReleasePlugin;
        let result = plugin.resolve_fixture(
            Path::new("release.config.mjs"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"semantic-release".to_string()));
        assert!(deps.contains(&"@semantic-release/npm".to_string()));
    }

    #[test]
    fn resolve_config_no_plugins() {
        let source = r#"
            module.exports = {
                branches: ["main", "next"]
            };
        "#;
        let plugin = SemanticReleasePlugin;
        let result = plugin.resolve_fixture(
            Path::new("release.config.js"),
            source,
            Path::new("/project"),
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_json_releaserc_credits_plugin_outside_name_prefix() {
        let source = r#"{
            "branches": ["main"],
            "plugins": [
                ["@semantic-release/commit-analyzer", { "preset": "conventionalcommits" }],
                "conventional-changelog-conventionalcommits"
            ]
        }"#;
        let plugin = SemanticReleasePlugin;
        let result =
            plugin.resolve_fixture(Path::new(".releaserc.json"), source, Path::new("/project"));
        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"conventional-changelog-conventionalcommits".to_string()),
            "a plugin outside the `semantic-release` name prefix is not covered by the \
             tooling.toml prefix exemption, so only config extraction can credit it: {deps:?}"
        );
    }

    #[test]
    fn config_patterns_cover_yaml_and_extensionless_releaserc() {
        let patterns = SemanticReleasePlugin.config_patterns();
        assert!(patterns.contains(&".releaserc"));
        assert!(patterns.contains(&".releaserc.{json,yaml,yml,js,cjs,mjs}"));
    }

    #[test]
    fn yaml_releaserc_credits_extends_local_plugin_and_exec_cmd() {
        let source = "\
extends: semantic-release-monorepo
plugins:
  - semantic-release-slack
  - ./release/plugin.js
  - - '@semantic-release/exec'
    - prepareCmd: node release/prepare.js
";
        let result = SemanticReleasePlugin.resolve_fixture(
            Path::new("/project/.releaserc.yml"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"semantic-release-monorepo".to_string()));
        assert!(deps.contains(&"semantic-release-slack".to_string()));
        assert!(deps.contains(&"@semantic-release/exec".to_string()));
        assert!(
            result
                .setup_files
                .contains(&Path::new("/project/release/plugin.js").to_path_buf())
        );
        assert!(
            result
                .setup_files
                .contains(&Path::new("/project/release/prepare.js").to_path_buf())
        );
    }
}
