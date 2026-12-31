//! semantic-release plugin.
//!
//! Detects semantic-release projects and marks config files as always used.
//! Parses JS/CJS/MJS, JSON, YAML, extensionless `.releaserc`, and `package.json`
//! `release` configs to credit `extends`, `plugins` (packages and local files),
//! the `preset` packages of the commit plugins, and shell commands configured
//! under `@semantic-release/exec`.

use oxc_ast::ast::{
    ArrayExpressionElement, Expression, ObjectExpression, ObjectPropertyKind, PropertyKey,
};

use super::config_modules::{config_dir, credit_module, credit_shell_command, read_data_config};
use super::config_parser::{self, ParsedConfigAst};
use super::{Plugin, PluginResult};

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

/// The plugins that load a `conventional-changelog-*` package for `preset`.
const PRESET_PLUGINS: &[&str] = &[
    "@semantic-release/commit-analyzer",
    "@semantic-release/release-notes-generator",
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
            credit_shell_command(command, dir, &mut result);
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
    let mut config = SemanticReleaseConfig {
        extends: ast.string_or_array(&["extends"]),
        ..SemanticReleaseConfig::default()
    };
    ast.read(|program| {
        config_parser::read_each_config(program, |object| {
            // semantic-release merges top-level options into every plugin, so a
            // root `preset` loads the same package as a plugin-level one.
            if let Some(preset) = config_parser::property_string(object, "preset") {
                config
                    .plugins
                    .push(format!("conventional-changelog-{}", preset.to_lowercase()));
            }
            if let Some(plugins) = config_parser::property_expr(object, "plugins") {
                collect_plugins(plugins, &mut config);
            }
            None::<Vec<()>>
        })
    });
    config
}

/// Collect the entries of a `plugins` list or of a spread argument. A condition
/// gives the entries of each branch, because either branch can run.
fn collect_plugins(expr: &Expression<'_>, config: &mut SemanticReleaseConfig) {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(list) => {
            for element in &list.elements {
                if let ArrayExpressionElement::SpreadElement(spread) = element {
                    collect_plugins(&spread.argument, config);
                } else if let Some(entry) = element.as_expression() {
                    collect_plugin(entry, config);
                }
            }
        }
        Expression::ConditionalExpression(conditional) => {
            collect_plugins(&conditional.consequent, config);
            collect_plugins(&conditional.alternate, config);
        }
        Expression::LogicalExpression(logical) => collect_plugins(&logical.right, config),
        entry => collect_plugin(entry, config),
    }
}

/// Collect one entry: a plugin name, or a `[name, options]` tuple.
fn collect_plugin(entry: &Expression<'_>, config: &mut SemanticReleaseConfig) {
    let (name, options) = match entry.get_inner_expression() {
        Expression::ArrayExpression(tuple) => {
            let item = |index: usize| {
                tuple
                    .elements
                    .get(index)
                    .and_then(ArrayExpressionElement::as_expression)
            };
            (item(0), item(1).and_then(config_parser::object_expression))
        }
        Expression::ConditionalExpression(conditional) => {
            collect_plugin(&conditional.consequent, config);
            collect_plugin(&conditional.alternate, config);
            return;
        }
        Expression::LogicalExpression(logical) => {
            collect_plugin(&logical.right, config);
            return;
        }
        name => (Some(name), None),
    };
    let Some(name) = name.and_then(config_parser::expression_to_string) else {
        return;
    };
    if let Some(options) = options {
        if name == "@semantic-release/exec" {
            collect_exec_commands(options, &mut config.exec_commands);
        } else if PRESET_PLUGINS.contains(&name.as_str())
            && let Some(preset) = config_parser::property_string(options, "preset")
        {
            // Both plugins load the preset with this prefix and in lower case.
            config
                .plugins
                .push(format!("conventional-changelog-{}", preset.to_lowercase()));
        }
    }
    config.plugins.push(name);
}

/// Collect the `*Cmd` shell commands of the `@semantic-release/exec` options.
fn collect_exec_commands(options: &ObjectExpression<'_>, commands: &mut Vec<String>) {
    for prop in &options.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else {
            continue;
        };
        let key_name = match &prop.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
                lit.value.as_str()
            }
            _ => None,
        };
        if key_name.is_some_and(|key| key.ends_with("Cmd"))
            && let Some(cmd) = config_parser::expression_to_string(&prop.value)
        {
            commands.push(cmd);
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
    fn conditional_plugins_credit_each_branch() {
        let source = r#"
            const line = process.env.LINE;
            export default {
                plugins: [
                    line ? "./scripts/maintenance.mjs" : "semantic-release-slack",
                    line && ["@semantic-release/exec", { prepareCmd: "node release/prepare.js" }],
                    ...(line ? ["semantic-release-docker"] : []),
                ],
            };
        "#;
        let result = SemanticReleasePlugin.resolve_fixture(
            Path::new("/project/release.config.mjs"),
            source,
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            [
                "semantic-release-slack",
                "@semantic-release/exec",
                "semantic-release-docker"
            ]
        );
        assert_eq!(
            result.setup_files,
            [
                Path::new("/project/scripts/maintenance.mjs"),
                Path::new("/project/release/prepare.js")
            ]
        );
    }

    #[test]
    fn preset_credits_the_conventional_changelog_package() {
        let source = r#"{
            "plugins": [
                ["@semantic-release/commit-analyzer", { "preset": "conventionalcommits" }],
                ["@semantic-release/release-notes-generator", { "preset": "Angular" }],
                ["semantic-release-slack", { "preset": "eslint" }]
            ]
        }"#;
        let result = SemanticReleasePlugin.resolve_fixture(
            Path::new(".releaserc.json"),
            source,
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            [
                "conventional-changelog-conventionalcommits",
                "@semantic-release/commit-analyzer",
                "conventional-changelog-angular",
                "@semantic-release/release-notes-generator",
                "semantic-release-slack"
            ]
        );
    }

    #[test]
    fn top_level_preset_credits_the_conventional_changelog_package() {
        let source = r#"{
            "preset": "ConventionalCommits",
            "plugins": ["@semantic-release/commit-analyzer"]
        }"#;
        let result = SemanticReleasePlugin.resolve_fixture(
            Path::new(".releaserc.json"),
            source,
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            [
                "conventional-changelog-conventionalcommits",
                "@semantic-release/commit-analyzer"
            ]
        );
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
