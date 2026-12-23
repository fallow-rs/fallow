//! Commitlint plugin.
//!
//! Detects Commitlint projects and marks config files as always used. Credits
//! the shared configs, plugins, parser preset and formatter that a config
//! names. The tooling catalogue credits each package with a `commitlint` or
//! `@commitlint` name prefix, so the plugin adds the other packages and the
//! local files.

use super::config_modules::{config_dir, credit_module, named_modules};
use super::module_request::is_local_module_specifier;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@commitlint/cli"];

const CONFIG_PATTERNS: &[&str] = &[
    "commitlint.config.{js,cjs,mjs,ts,mts,cts}",
    ".commitlintrc",
    ".commitlintrc.{json,yaml,yml}",
    ".commitlintrc.{js,cjs,mjs,ts,mts,cts}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@commitlint/cli",
    "@commitlint/config-conventional",
    "@commitlint/config-angular",
];

define_plugin! {
    struct CommitlintPlugin => "commitlint",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "commitlint",
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);
        for name in named_modules(ast, &["extends"]) {
            if let Some(module) = shared_config_module(name) {
                credit_module(&mut result, dir, &module);
            }
        }
        for name in named_modules(ast, &["parserPreset", "formatter"]) {
            credit_module(&mut result, dir, &name);
        }
        result.referenced_dependencies.extend(
            named_modules(ast, &["plugins"])
                .iter()
                .filter_map(|name| scoped_plugin_package(name)),
        );
        result
    }
}

/// The module of an `extends` value. A bare scope names the
/// `commitlint-config` package of that scope. Commitlint adds the
/// `commitlint-config-` prefix to a short name, and the tooling catalogue
/// credits that package.
fn shared_config_module(name: String) -> Option<String> {
    if name.starts_with('@') && !name.contains('/') {
        return Some(format!("{name}/commitlint-config"));
    }
    (name.starts_with('@') || is_local_module_specifier(&name)).then_some(name)
}

/// The package of a scoped `plugins` value. Commitlint adds the
/// `commitlint-plugin` prefix after the scope when the name does not have it.
fn scoped_plugin_package(name: &str) -> Option<String> {
    const PREFIX: &str = "commitlint-plugin";
    if !name.starts_with('@') {
        return None;
    }
    let (scope, plugin) = name.split_once('/').unwrap_or((name, ""));
    Some(match plugin {
        "" => format!("{scope}/{PREFIX}"),
        plugin if plugin.starts_with(PREFIX) => name.to_owned(),
        plugin => format!("{scope}/{PREFIX}-{plugin}"),
    })
}
