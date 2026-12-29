//! Karma plugin.
//!
//! Detects Karma test runner projects and marks config files as always used.
//! Reads the files that Karma serves to the browser from `files`.
//! Credits the packages that Karma loads through `plugins`. Karma loads each
//! installed `karma-*` package when no config sets `plugins`.

use std::path::Path;

use fallow_config::PackageJson;
use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, CallExpression, ConditionalExpression, Expression,
    FormalParameters, Function, IfStatement, LogicalExpression, ObjectExpression, SwitchCase,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;

use super::config_modules::reachable_dependencies;
use super::config_parser::{self, ParsedConfigAst};
use super::{PathRule, Plugin, PluginResult};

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
        if !CONFIG_FILES
            .iter()
            .any(|name| crate::discover::project_read::is_probed_file_if_cached(&root.join(name)))
        {
            credit_plugin(&mut result, &pkg.all_dependency_names(), DEFAULT_PLUGINS);
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let options = ast
            .read(|program| {
                let mut reader = OptionsReader::default();
                reader.visit_program(program);
                Some(reader)
            })
            .unwrap_or_default();
        let declared = reachable_dependencies(ast, root);
        for variant in &options.variants {
            credit_served_files(&mut result, variant, ast.path, root);
            for plugin in &variant.plugins {
                credit_plugin(&mut result, &declared, plugin);
            }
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

/// Add the entry patterns of `files`, and the packages whose files it names in
/// `node_modules`. Karma resolves a path from `basePath`, which is relative to
/// the config file.
fn credit_served_files(
    result: &mut PluginResult,
    options: &Options,
    config_path: &Path,
    root: &Path,
) {
    let base = Path::new(options.base_path.as_deref().unwrap_or_default());
    // Karma reads a leading `/` as a filesystem path.
    let from_base = |path: &str| {
        config_parser::normalize_filesystem_config_path(base.join(path), config_path, root)
    };
    let excluded: Vec<String> = options
        .exclude
        .iter()
        .filter_map(|path| from_base(path))
        .collect();
    let is_excluded = |path: &str| {
        excluded.iter().any(|glob| {
            super::entry_rule_glob(glob)
                .ok()
                .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
                .is_some_and(|matcher| matcher.is_match(path))
        })
    };
    for file in options.files.iter().filter(|file| !file.contains("://")) {
        let pattern = from_base(file);
        let package = file
            .rsplit_once("node_modules/")
            .filter(|(parent, _)| parent.is_empty() || parent.ends_with('/'));
        if let Some((_, request)) = package {
            // A relative path can name a hoisted package above the root.
            let is_served = pattern
                .as_ref()
                .map_or_else(|| !file.starts_with('/'), |path| !is_excluded(path));
            if is_served {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(request));
            }
        } else if let Some(pattern) = pattern {
            result
                .entry_patterns
                .push(PathRule::from_extglob(&pattern).with_excluded_extglobs(&excluded));
        }
    }
}

/// The options that one run of Karma can use.
#[derive(Clone, PartialEq, Eq)]
struct Options {
    plugins: Vec<String>,
    files: Vec<String>,
    exclude: Vec<String>,
    base_path: Option<String>,
}

impl Options {
    /// Apply one `config.set({ ... })` call. It replaces each option that it
    /// names, also a list.
    fn set(&mut self, options: &ObjectExpression<'_>) {
        if let Some(value) = config_parser::property_expr(options, "plugins") {
            let plugins = config_parser::collect_shallow_string_values(value);
            replace_list(&mut self.plugins, value, plugins);
        }
        if let Some(value) = config_parser::property_expr(options, "files") {
            let files =
                config_parser::collect_shallow_string_or_object_property_values(value, "pattern");
            replace_list(&mut self.files, value, files);
        }
        if let Some(value) = config_parser::property_expr(options, "exclude") {
            let exclude = config_parser::collect_shallow_string_values(value);
            replace_list(&mut self.exclude, value, exclude);
        }
        if let Some(path) = config_parser::property_string(options, "basePath") {
            self.base_path = Some(path);
        }
    }
}

/// Set `list` to the strings of `value`. An expression that gives no strings,
/// such as `config.files.concat(extra)`, keeps the earlier list, because it
/// usually extends that list.
fn replace_list(list: &mut Vec<String>, value: &Expression<'_>, strings: Vec<String>) {
    if !strings.is_empty() || config_parser::array_expression(value).is_some() {
        *list = strings;
    }
}

/// The number of variants above which a condition copies only the first one.
/// It keeps a config with many conditions linear.
const MAX_BRANCHED_VARIANTS: usize = 32;

/// Collects the options of the `config.set({ ... })` calls. Each path through
/// the conditions gives its own variant of the options. A call applies to each
/// variant that can reach it.
struct OptionsReader {
    /// The first parameter of each open function: Karma passes the config.
    parameters: Vec<String>,
    /// The different options that can apply at the current statement.
    variants: Vec<Options>,
}

impl Default for OptionsReader {
    fn default() -> Self {
        Self {
            parameters: Vec::new(),
            variants: vec![Options {
                plugins: vec![DEFAULT_PLUGINS.to_owned()],
                files: Vec::new(),
                exclude: Vec::new(),
                base_path: None,
            }],
        }
    }
}

impl OptionsReader {
    fn read(&mut self, options: &ObjectExpression<'_>) {
        for variant in &mut self.variants {
            variant.set(options);
        }
    }

    /// Visit the two branches of a condition. Each one starts with the variants
    /// before the condition, and one of them always runs.
    fn visit_branches(
        &mut self,
        consequent: impl FnOnce(&mut Self),
        alternate: impl FnOnce(&mut Self),
    ) {
        let mut start = std::mem::take(&mut self.variants);
        let unbranched = if start.len() > MAX_BRANCHED_VARIANTS {
            start.split_off(1)
        } else {
            Vec::new()
        };
        self.variants.clone_from(&start);
        consequent(self);
        let after_consequent = std::mem::replace(&mut self.variants, start);
        alternate(self);
        for variant in after_consequent.into_iter().chain(unbranched) {
            if !self.variants.contains(&variant) {
                self.variants.push(variant);
            }
        }
    }

    /// The options object of a `set` call on a function parameter.
    fn set_call_options<'b, 'a>(
        &self,
        call: &'b CallExpression<'a>,
    ) -> Option<&'b ObjectExpression<'a>> {
        let Expression::StaticMemberExpression(callee) = &call.callee else {
            return None;
        };
        let Expression::Identifier(receiver) = &callee.object else {
            return None;
        };
        if callee.property.name != "set"
            || !self
                .parameters
                .iter()
                .any(|name| receiver.name.as_str() == name)
        {
            return None;
        }
        match call.arguments.first()? {
            Argument::ObjectExpression(options) => Some(options),
            _ => None,
        }
    }

    fn enter_function(&mut self, parameters: &FormalParameters<'_>) {
        let name = parameters
            .items
            .first()
            .and_then(|parameter| parameter.pattern.get_identifier_name())
            .map(|name| name.to_string());
        self.parameters.push(name.unwrap_or_default());
    }
}

impl<'a> Visit<'a> for OptionsReader {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.enter_function(&function.params);
        walk::walk_function(self, function, flags);
        self.parameters.pop();
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.enter_function(&function.params);
        walk::walk_arrow_function_expression(self, function);
        self.parameters.pop();
    }

    fn visit_if_statement(&mut self, statement: &IfStatement<'a>) {
        self.visit_expression(&statement.test);
        self.visit_branches(
            |reader| reader.visit_statement(&statement.consequent),
            |reader| {
                if let Some(alternate) = &statement.alternate {
                    reader.visit_statement(alternate);
                }
            },
        );
    }

    fn visit_conditional_expression(&mut self, expression: &ConditionalExpression<'a>) {
        self.visit_expression(&expression.test);
        self.visit_branches(
            |reader| reader.visit_expression(&expression.consequent),
            |reader| reader.visit_expression(&expression.alternate),
        );
    }

    fn visit_logical_expression(&mut self, expression: &LogicalExpression<'a>) {
        self.visit_expression(&expression.left);
        self.visit_branches(|reader| reader.visit_expression(&expression.right), |_| {});
    }

    fn visit_switch_case(&mut self, case: &SwitchCase<'a>) {
        self.visit_branches(|reader| walk::walk_switch_case(reader, case), |_| {});
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(options) = self.set_call_options(call) {
            self.read(options);
        }
        walk::walk_call_expression(self, call);
    }
}
