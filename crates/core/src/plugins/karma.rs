//! Karma plugin.
//!
//! Detects Karma test runner projects and marks config files as always used.
//! Credits the packages that Karma loads through `plugins`. Karma loads each
//! installed `karma-*` package when no config sets `plugins`.

use std::path::Path;

use fallow_config::PackageJson;
use oxc_ast::ast::{Argument, CallExpression, Expression, ObjectExpression};
use oxc_ast_visit::{Visit, walk};

use super::config_modules::reachable_dependencies;
use super::config_parser::{self, ParsedConfigAst};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["karma"];

const CONFIG_PATTERNS: &[&str] = &["karma.conf.{js,ts}", ".config/karma.conf.{js,ts}"];

const CONFIG_FILES: &[&str] = &[
    "karma.conf.js",
    "karma.conf.ts",
    ".config/karma.conf.js",
    ".config/karma.conf.ts",
];

const TOOLING_DEPENDENCIES: &[&str] = &["karma"];

/// The value of `plugins` in a config that does not set it.
const DEFAULT_PLUGINS: &str = "karma-*";

/// The packages that a wildcard never loads.
const IGNORED_PACKAGES: &[&str] = &["karma-cli", "karma-runner.github.com"];

pub struct KarmaPlugin;

impl Plugin for KarmaPlugin {
    fn name(&self) -> &'static str {
        "karma"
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

    /// Without a config file at the package root, only the default applies.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if !CONFIG_FILES.iter().any(|name| root.join(name).is_file()) {
            credit_plugin(&mut result, &pkg.all_dependency_names(), DEFAULT_PLUGINS);
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let plugins = ast
            .read(|program| {
                let mut reader = PluginReader::default();
                reader.visit_program(program);
                reader.plugins
            })
            .unwrap_or_else(|| vec![DEFAULT_PLUGINS.to_owned()]);
        let declared = reachable_dependencies(ast, root);
        for plugin in plugins {
            credit_plugin(&mut result, &declared, &plugin);
        }
        result
    }
}

/// True when `pattern` matches the start of `name`. A `*` matches any text.
fn matches_start(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    parts.all(|part| {
        rest.find(part).is_some_and(|start| {
            rest = &rest[start + part.len()..];
            true
        })
    })
}

/// Credit one `plugins` string. Karma reads a `*` as any text and compares the
/// pattern with the start of each installed package name.
fn credit_plugin(result: &mut PluginResult, declared: &[String], plugin: &str) {
    if plugin.contains('*') {
        result.referenced_dependencies.extend(
            declared
                .iter()
                .filter(|package| {
                    !IGNORED_PACKAGES.contains(&package.as_str()) && matches_start(plugin, package)
                })
                .cloned(),
        );
    } else {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(plugin));
    }
}

/// Collects the `plugins` strings of each `config.set({ ... })` call.
#[derive(Default)]
struct PluginReader {
    plugins: Option<Vec<String>>,
}

impl<'a> Visit<'a> for PluginReader {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(options) = set_call_options(call)
            && let Some(value) = config_parser::property_expr(options, "plugins")
        {
            self.plugins
                .get_or_insert_default()
                .extend(config_parser::collect_shallow_string_values(value));
        }
        walk::walk_call_expression(self, call);
    }
}

/// The options object of a `config.set({ ... })` call.
fn set_call_options<'b, 'a>(call: &'b CallExpression<'a>) -> Option<&'b ObjectExpression<'a>> {
    let Expression::StaticMemberExpression(callee) = &call.callee else {
        return None;
    };
    if callee.property.name != "set" {
        return None;
    }
    match call.arguments.first()? {
        Argument::ObjectExpression(options) => Some(options),
        _ => None,
    }
}
