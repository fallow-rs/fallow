//! Modules that a `next.config` file names as strings: webpack loaders,
//! `@next/mdx` plugins and client instrumentation modules.
//!
//! Next.js loads these modules itself, so no project file imports them. Only
//! static values are read. A value that the reader cannot resolve credits
//! nothing.

use std::path::Path;

use oxc_ast::ast::{
    Argument, AssignmentExpression, AssignmentTarget, BindingPattern, CallExpression, Expression,
    Function, ImportDeclaration, ImportDeclarationSpecifier, ObjectExpression, ObjectProperty,
    ObjectPropertyKind, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;

use super::PluginResult;
use super::config_parser::{
    self, ParsedConfigAst, collect_shallow_string_values, expression_to_string, find_property,
    get_nested_expression, get_require_source, is_disabled_expression, is_package_specifier,
    is_require_call, object_expression, property_expr, property_key_to_string,
};
use super::module_request::{
    is_local_module_specifier, names_project_file, push_local_module, resolve_local_module,
};
use super::nextjs::{INSTRUMENTATION_CLIENT_EXPORTS, INSTRUMENTATION_EXPORTS};
use super::webpack_rules::{
    array_expressions, collect_loader, collect_rule, collect_rules, collect_use,
    credit_loader_package, module_value,
};
use crate::discover::project_read::is_project_file;

/// The config paths of the Turbopack loader rules. Next.js 13 to 15 read them
/// from `experimental.turbo`.
const TURBOPACK_RULES_PATHS: &[&[&str]] =
    &[&["turbopack", "rules"], &["experimental", "turbo", "rules"]];

/// The module whose default export is `createNextIntlPlugin`.
const NEXT_INTL_PLUGIN: &str = "next-intl/plugin";

const MDX_PACKAGE: &str = "@next/mdx";

/// The optional peer packages of `@next/mdx`: the loader, and the provider that
/// it aliases for a project without an `mdx-components` file.
const MDX_LOADER_PACKAGE: &str = "@mdx-js/loader";
const MDX_PROVIDER_PACKAGE: &str = "@mdx-js/react";

/// The option of `@next/mdx` that names the provider module.
const PROVIDER_OPTION: &str = "providerImportSource";

/// The `options` keys of `@next/mdx` that accept a plugin name as a string.
const MDX_PLUGIN_KEYS: &[&str] = &["remarkPlugins", "rehypePlugins", "recmaPlugins"];

/// The options that inject instrumentation modules, with the exports that
/// Next.js calls. A relative module starts at the project directory.
const INSTRUMENTATION_OPTIONS: &[(&str, &[&str])] = &[
    (
        "instrumentationClientInject",
        INSTRUMENTATION_CLIENT_EXPORTS,
    ),
    ("instrumentationInject", INSTRUMENTATION_EXPORTS),
];

/// The exports that the loader runner of webpack and Turbopack reads.
const LOADER_EXPORTS: &[&str] = &["default", "pitch", "raw"];

/// Credit the modules that the config names. A relative path starts at the
/// directory of the config file, which is the Next.js project directory.
pub(super) fn apply(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>, root: &Path) {
    let project_dir = ast
        .path
        .parent()
        .filter(|dir| dir.is_absolute())
        .unwrap_or(root);

    for loader in loader_requests(ast) {
        credit_module(result, project_dir, root, &loader, LOADER_EXPORTS);
    }
    result
        .referenced_dependencies
        .extend(mdx_packages(ast, project_dir));
    for path in next_intl_request_configs(ast) {
        // next-intl accepts only a path that exists, and it adds no extension.
        let module = format!("./{}", path.trim_start_matches("./"));
        if crate::discover::project_read::probed_exists_if_cached(&project_dir.join(&module))
            && is_project_file(root, &resolve_local_module(project_dir, &module))
        {
            credit_module(result, project_dir, root, &module, &["default"]);
        }
    }
    for (module, exports) in instrumentation_modules(ast) {
        credit_module(result, project_dir, root, &module, exports);
    }
    if let Some(adapter) = adapter_module(ast) {
        credit_module(result, project_dir, root, &adapter, &["default"]);
    }
}

/// The modules of the instrumentation options, with the exports that Next.js
/// calls.
fn instrumentation_modules(
    ast: &ParsedConfigAst<'_, '_>,
) -> Vec<(String, &'static [&'static str])> {
    let mut modules = Vec::new();
    ast.visit_config_objects(|config, _| {
        for (option, exports) in INSTRUMENTATION_OPTIONS {
            if let Some(list) = property_expr(config, option)
                && let Expression::ArrayExpression(list) = list.get_inner_expression()
            {
                modules.extend(
                    array_expressions(list)
                        .filter_map(module_value)
                        .map(|module| (module, *exports)),
                );
            }
        }
    });
    modules
}

/// The module of `adapterPath`. The key in `experimental` replaces the
/// top-level key, whatever its value is.
///
/// Next.js resolves the value from its own directory, so a plain string can
/// name only a package, and a local file needs an absolute path. The graph
/// follows `require.resolve('./adapter')`.
fn adapter_module(ast: &ParsedConfigAst<'_, '_>) -> Option<String> {
    let mut adapter = None;
    ast.visit_config_objects(|config, _| {
        let experimental = property_expr(config, "experimental")
            .and_then(object_expression)
            .and_then(|experimental| property_expr(experimental, "adapterPath"));
        if let Some(value) = experimental.or_else(|| property_expr(config, "adapterPath")) {
            let value = value.get_inner_expression();
            adapter = module_value(value).filter(|module| {
                matches!(value, Expression::CallExpression(_)) || is_package_specifier(module)
            });
        }
    });
    adapter
}

/// Credit a module of the config: the package, or else the local file and the
/// `exports` that the tool reads from it.
pub(super) fn credit_module(
    result: &mut PluginResult,
    project_dir: &Path,
    root: &Path,
    module: &str,
    exports: &[&str],
) {
    if !is_local_module_specifier(module) {
        credit_loader_package(result, module);
        return;
    }
    push_local_module(result, project_dir, module);
    let file = resolve_local_module(project_dir, module);
    let Some((path, parent_relative)) = path_from(root, &file) else {
        return;
    };
    let pattern = globset::escape(&path);
    let exports = exports.iter().copied();
    if parent_relative {
        result.push_parent_relative_entry_export_credit(pattern, exports);
    } else {
        result.push_entry_export_credit(pattern, exports);
    }
}

/// `file` relative to `root`, and whether the path starts with `../`. A
/// workspace app can name a file in another workspace.
fn path_from(root: &Path, file: &Path) -> Option<(String, bool)> {
    root.ancestors().enumerate().find_map(|(levels, dir)| {
        let path = config_parser::path_to_config_string(file.strip_prefix(dir).ok()?);
        Some((format!("{}{path}", "../".repeat(levels)), levels > 0))
    })
}

/// The loader requests of the Turbopack rules and of the webpack rules.
fn loader_requests(ast: &ParsedConfigAst<'_, '_>) -> Vec<String> {
    let mut loaders = Vec::new();
    ast.visit_config_objects(|config, _| {
        for path in TURBOPACK_RULES_PATHS {
            if let Some(Expression::ObjectExpression(rules)) = get_nested_expression(config, path) {
                for rule in property_values(rules) {
                    collect_turbopack_rule(rule, &mut loaders);
                }
            }
        }
    });
    let _ = ast.read(|program| {
        let mut hooks = WebpackHookNames::default();
        hooks.visit_program(program);
        let mut visitor = WebpackRules {
            hooks: &hooks.0,
            in_hook: false,
            loaders: &mut loaders,
        };
        visitor.visit_program(program);
        Some(())
    });
    loaders
}

fn property_values<'a>(
    object: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = &'a Expression<'a>> {
    object
        .properties
        .iter()
        .filter_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => Some(&property.value),
            ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => None,
        })
}

/// Read one value of the Turbopack `rules` object: a rule object with a
/// `loaders` list, or a list that mixes loaders and rule objects.
fn collect_turbopack_rule(rule: &Expression<'_>, loaders: &mut Vec<String>) {
    match rule.get_inner_expression() {
        Expression::ArrayExpression(items) => {
            for item in array_expressions(items) {
                match item {
                    Expression::ObjectExpression(object)
                        if find_property(object, "loaders").is_some() =>
                    {
                        collect_turbopack_rule(item, loaders);
                    }
                    _ => collect_loader(item, loaders),
                }
            }
        }
        Expression::ObjectExpression(object) => {
            if let Some(list) = find_property(object, "loaders") {
                collect_use(&list.value, loaders);
                return;
            }
            // Next.js 13 to 15 also accept one rule for each condition, for
            // example `{ browser: { loaders: [] } }`.
            for property in &object.properties {
                if let ObjectPropertyKind::ObjectProperty(property) = property
                    && let Expression::ObjectExpression(_) = property.value.get_inner_expression()
                    && property_key_to_string(&property.key).is_some_and(|key| key != "condition")
                {
                    collect_turbopack_rule(&property.value, loaders);
                }
            }
        }
        _ => {}
    }
}

/// Finds the functions that a config uses as its `webpack` hook by name, for
/// example `webpack: configureWebpack` or `config.webpack = configureWebpack`.
#[derive(Default)]
struct WebpackHookNames(Vec<String>);

impl<'a> Visit<'a> for WebpackHookNames {
    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if is_webpack_key(&property.key)
            && let Expression::Identifier(name) = property.value.get_inner_expression()
        {
            self.0.push(name.name.to_string());
        }
        walk::walk_object_property(self, property);
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        if is_webpack_target(&assignment.left)
            && let Expression::Identifier(name) = assignment.right.get_inner_expression()
        {
            self.0.push(name.name.to_string());
        }
        walk::walk_assignment_expression(self, assignment);
    }
}

/// True for `<config>.webpack` on the left side of an assignment.
fn is_webpack_target(target: &AssignmentTarget<'_>) -> bool {
    matches!(
        target,
        AssignmentTarget::StaticMemberExpression(member) if member.property.name == "webpack"
    )
}

fn is_webpack_key(key: &oxc_ast::ast::PropertyKey<'_>) -> bool {
    property_key_to_string(key).is_some_and(|key| key == "webpack")
}

/// Reads each webpack rule that a `webpack()` hook adds to `module.rules`.
///
/// A hook is a function in a `webpack` property, also inside a config wrapper,
/// a function that such a property names, or a function that the file assigns
/// to `<config>.webpack`.
struct WebpackRules<'v> {
    hooks: &'v [String],
    in_hook: bool,
    loaders: &'v mut Vec<String>,
}

impl WebpackRules<'_> {
    fn is_hook_name(&self, name: &str) -> bool {
        self.hooks.iter().any(|hook| hook == name)
    }

    fn visit_as_hook(&mut self, is_hook: bool, visit: impl FnOnce(&mut Self)) {
        let outer = self.in_hook;
        self.in_hook |= is_hook;
        visit(self);
        self.in_hook = outer;
    }
}

impl<'a> Visit<'a> for WebpackRules<'_> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let is_hook = function
            .id
            .as_ref()
            .is_some_and(|name| self.is_hook_name(name.name.as_str()));
        self.visit_as_hook(is_hook, |visitor| {
            walk::walk_function(visitor, function, flags);
        });
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let is_hook = matches!(
            &declarator.id,
            BindingPattern::BindingIdentifier(name) if self.is_hook_name(name.name.as_str())
        );
        self.visit_as_hook(is_hook, |visitor| {
            walk::walk_variable_declarator(visitor, declarator);
        });
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.in_hook
            && let Expression::StaticMemberExpression(callee) = &call.callee
            && matches!(callee.property.name.as_str(), "push" | "unshift")
            && is_module_rules(&callee.object)
        {
            for rule in call.arguments.iter().filter_map(Argument::as_expression) {
                collect_rule(rule, self.loaders);
            }
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        if self.in_hook
            && let AssignmentTarget::StaticMemberExpression(target) = &assignment.left
            && target.property.name == "rules"
            && is_module_member(&target.object)
        {
            collect_rules(&assignment.right, self.loaders);
        }
        self.visit_as_hook(is_webpack_target(&assignment.left), |visitor| {
            walk::walk_assignment_expression(visitor, assignment);
        });
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        // A hook can return `{ ...config, module: { rules: [...] } }`.
        if self.in_hook
            && property_key_to_string(&property.key).is_some_and(|key| key == "module")
            && let Expression::ObjectExpression(module) = property.value.get_inner_expression()
            && let Some(rules) = find_property(module, "rules")
        {
            collect_rules(&rules.value, self.loaders);
        }
        self.visit_as_hook(is_webpack_key(&property.key), |visitor| {
            walk::walk_object_property(visitor, property);
        });
    }

    fn visit_object_method_property(&mut self, property: &oxc_ast::ast::ObjectMethodProperty<'a>) {
        self.visit_as_hook(is_webpack_key(&property.key), |visitor| {
            walk::walk_object_method_property(visitor, property);
        });
    }
}

/// True for `<config>.module.rules`.
fn is_module_rules(expr: &Expression<'_>) -> bool {
    matches!(
        expr.get_inner_expression(),
        Expression::StaticMemberExpression(member)
            if member.property.name == "rules" && is_module_member(&member.object)
    )
}

/// True for `<config>.module`. The bare `module` object of CommonJS is not a
/// webpack config.
fn is_module_member(expr: &Expression<'_>) -> bool {
    matches!(
        expr.get_inner_expression(),
        Expression::StaticMemberExpression(member) if member.property.name == "module"
    )
}

/// The packages that `@next/mdx` loads for this config: its loader peers and
/// the plugins that its options name as strings.
fn mdx_packages(ast: &ParsedConfigAst<'_, '_>, project_dir: &Path) -> Vec<String> {
    let mut is_active = false;
    let mut uses_default_provider = false;
    let mut plugins = Vec::new();
    let mut packages = Vec::new();
    visit_factory_calls(ast, MDX_PACKAGE, |argument| {
        is_active = true;
        let argument = argument.and_then(object_expression);
        if let Some(argument) = argument {
            collect_mdx_plugins(argument, &mut plugins);
        }
        // The option replaces the provider that `@next/mdx` selects.
        match argument
            .and_then(|argument| get_nested_expression(argument, &["options", PROVIDER_OPTION]))
        {
            Some(provider) => packages.extend(
                expression_to_string(provider)
                    .filter(|provider| is_package_specifier(provider))
                    .map(|provider| crate::resolve::extract_package_name(&provider)),
            ),
            None => uses_default_provider = true,
        }
    });
    if !is_active {
        return Vec::new();
    }
    // The Rust compiler of Next.js loads no JavaScript plugin.
    if uses_mdx_loader(ast) {
        packages.push(MDX_LOADER_PACKAGE.to_owned());
        packages.append(&mut plugins);
    }
    // `@next/mdx` prefers the `mdx-components` file of the project.
    let has_components = ["mdx-components", "src/mdx-components"]
        .iter()
        .any(|file| names_project_file(project_dir, file));
    if uses_default_provider && !has_components {
        packages.push(MDX_PROVIDER_PACKAGE.to_owned());
    }
    packages
}

/// False when the file sets `mdxRs` to a value other than a literal `false`.
/// The key counts at each place in the file, because a cast, a spread or a
/// variable can carry it into `experimental`.
fn uses_mdx_loader(ast: &ParsedConfigAst<'_, '_>) -> bool {
    struct MdxRs(bool);
    impl<'a> Visit<'a> for MdxRs {
        fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
            if property_key_to_string(&property.key).is_some_and(|key| key == "mdxRs") {
                self.0 |= !is_disabled_expression(property.value.get_inner_expression());
            }
            walk::walk_object_property(self, property);
        }

        fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
            if let AssignmentTarget::StaticMemberExpression(target) = &assignment.left
                && target.property.name == "mdxRs"
            {
                self.0 |= !is_disabled_expression(assignment.right.get_inner_expression());
            }
            walk::walk_assignment_expression(self, assignment);
        }
    }
    ast.read(|program| {
        let mut mdx_rs = MdxRs(false);
        mdx_rs.visit_program(program);
        Some(!mdx_rs.0)
    })
    .unwrap_or_default()
}

fn collect_mdx_plugins(options: &ObjectExpression<'_>, packages: &mut Vec<String>) {
    for key in MDX_PLUGIN_KEYS {
        let Some(plugins) = get_nested_expression(options, &["options", key]) else {
            continue;
        };
        // `@next/mdx` resolves a relative plugin from the folder of each MDX
        // file, so a relative path names no fixed file.
        packages.extend(
            collect_shallow_string_values(plugins)
                .iter()
                .filter(|plugin| is_package_specifier(plugin))
                .map(|plugin| crate::resolve::extract_package_name(plugin)),
        );
    }
}

/// The request config paths in the `createNextIntlPlugin` calls. The argument is
/// the path, or an object with the path at `requestConfig`.
fn next_intl_request_configs(ast: &ParsedConfigAst<'_, '_>) -> Vec<String> {
    let mut paths = Vec::new();
    visit_factory_calls(ast, NEXT_INTL_PLUGIN, |argument| {
        let path = match argument.map(Expression::get_inner_expression) {
            Some(Expression::ObjectExpression(options)) => {
                config_parser::property_expr(options, "requestConfig")
            }
            other => other,
        };
        paths.extend(
            path.map(Expression::get_inner_expression)
                .and_then(config_parser::expression_to_string)
                .filter(|path| !Path::new(path).is_absolute()),
        );
    });
    paths
}

/// Call `on_call` with the first argument of each call of the factory that the
/// module `source` exports as its default.
fn visit_factory_calls(
    ast: &ParsedConfigAst<'_, '_>,
    source: &str,
    on_call: impl FnMut(Option<&Expression<'_>>),
) {
    ast.read(|program| {
        FactoryCalls {
            source,
            factories: Vec::new(),
            on_call,
        }
        .visit_program(program);
        Some(())
    });
}

struct FactoryCalls<'s, F> {
    source: &'s str,
    factories: Vec<String>,
    on_call: F,
}

impl<F> FactoryCalls<'_, F> {
    fn is_factory(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(name) => self
                .factories
                .iter()
                .any(|factory| factory == name.name.as_str()),
            Expression::CallExpression(call) => self.is_factory_require(call),
            _ => false,
        }
    }

    fn is_factory_require(&self, call: &CallExpression<'_>) -> bool {
        is_require_call(call) && get_require_source(call).is_some_and(|name| name == self.source)
    }
}

impl<'a, F: FnMut(Option<&Expression<'_>>)> Visit<'a> for FactoryCalls<'_, F> {
    fn visit_import_declaration(&mut self, import: &ImportDeclaration<'a>) {
        if import.source.value != self.source {
            return;
        }
        for specifier in import.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportDefaultSpecifier(default) = specifier {
                self.factories.push(default.local.name.to_string());
            }
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(name) = &declarator.id
            && let Some(Expression::CallExpression(call)) = &declarator.init
            && self.is_factory_require(call)
        {
            self.factories.push(name.name.to_string());
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.is_factory(&call.callee) {
            let argument = call.arguments.first().and_then(Argument::as_expression);
            (self.on_call)(argument.map(Expression::get_inner_expression));
        }
        walk::walk_call_expression(self, call);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Plugin;
    use super::super::nextjs::NextJsPlugin;
    use super::*;

    fn dependencies(source: &str) -> Vec<String> {
        let mut packages = NextJsPlugin
            .resolve_fixture(
                Path::new("/project/next.config.mjs"),
                source,
                Path::new("/project"),
            )
            .referenced_dependencies;
        packages.sort();
        packages.dedup();
        packages
    }

    #[test]
    fn credits_turbopack_loaders_in_every_rule_form() {
        let packages = dependencies(
            r"
            const withX = (config) => config;
            export default withX({
                turbopack: { rules: {
                    '*.svg': { loaders: ['@svgr/webpack'], as: '*.js' },
                    '*.a': { loaders: [{ loader: 'object-loader', options: { loaders: ['not-a-loader'] } }] },
                    '*.b': ['list-loader', { loader: 'item-loader' }, { condition: 'browser', loaders: ['nested-loader'] }],
                    '*.c': { browser: { loaders: ['graphql-tag/loader'] } },
                    '*.d': { as: '*.js', condition: { path: 'not-a-loader' } },
                } },
            });",
        );
        assert_eq!(
            packages,
            [
                "@svgr/webpack",
                "graphql-tag",
                "item-loader",
                "list-loader",
                "nested-loader",
                "object-loader"
            ]
        );
    }

    #[test]
    fn credits_loaders_that_the_webpack_hook_adds() {
        let packages = dependencies(
            r"
            const unused = { module: { rules: [{ use: 'not-a-loader' }] } };
            function configure(config) {
                config.module.rules.push({ use: ['named-loader?esModule=false'] });
                return config;
            }
            const base = { webpack: configure };
            base.webpack = (config) => { config.module.rules.push({ use: 'patched-loader' }); };
            const assign = (config) => { config.module.rules.push({ use: 'assigned-hook-loader' }); };
            base.webpack = assign;
            const config = {
                webpack(config, options) {
                    const names = ['not-a-loader'];
                    names.push({ use: 'not-a-loader' });
                    config.plugins.push({ loader: 'not-a-loader' });
                    config.module.rules.push(
                        { test: /a/, use: [options.defaultLoaders.babel, '@svgr/webpack'] },
                        { oneOf: [{ use: { loader: 'one-of-loader' } }] },
                    );
                    if (options.isServer) config.module.rules.unshift({ loader: 'server-loader' });
                    config.module.rules = [...config.module.rules, { use: 'assigned-loader' }];
                    return { ...config, module: { rules: [{ use: ['returned-loader'] }] } };
                },
            };
            module.exports = config;",
        );
        assert_eq!(
            packages,
            [
                "@svgr/webpack",
                "assigned-hook-loader",
                "assigned-loader",
                "named-loader",
                "one-of-loader",
                "patched-loader",
                "returned-loader",
                "server-loader"
            ]
        );
    }

    #[test]
    fn credits_string_plugins_of_the_mdx_factory_only() {
        let options = "({ options: { remarkPlugins: ['remark-gfm', ['remark-toc', {}], './local.mjs'], rehypePlugins: ['rehype-slug'] } })";
        for (source, credited) in [
            (
                format!(
                    "import createMDX from '@next/mdx'; const withMDX = createMDX{options}; export default withMDX({{}});"
                ),
                true,
            ),
            (
                format!(
                    "const withMDX = require('@next/mdx'){options}; module.exports = withMDX({{}});"
                ),
                true,
            ),
            (
                format!(
                    "const create = require('@next/mdx'); module.exports = create{options}({{}});"
                ),
                true,
            ),
            (
                format!(
                    "const create = (options) => options; create{options}; export default {{}};"
                ),
                false,
            ),
        ] {
            let packages = dependencies(&source);
            for package in [
                "@mdx-js/loader",
                "@mdx-js/react",
                "rehype-slug",
                "remark-gfm",
                "remark-toc",
            ] {
                assert_eq!(
                    packages.iter().any(|name| name == package),
                    credited,
                    "{package}: {source}"
                );
            }
            assert!(
                packages.iter().all(|name| !name.contains("local")),
                "{packages:?}"
            );
        }
    }

    #[test]
    fn keeps_local_modules_as_files_of_the_project() {
        let result = NextJsPlugin.resolve_fixture(
            Path::new("/project/next.config.ts"),
            r"export default {
                adapterPath: 'next-adapter/dist/index.js',
                instrumentationClientInject: ['analytics-package/client', './lib/inject.ts'],
                instrumentationInject: ['../shared/server.ts'] as const,
                turbopack: { rules: { '*.txt': { loaders: ['./loaders/raw.js'] } } },
                webpack(config) {
                    config.module.rules.push({ use: path.resolve(__dirname, 'loaders/yaml.js') });
                    return config;
                },
            };",
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            ["analytics-package", "next-adapter"]
        );
        assert_eq!(
            result.setup_files,
            [
                "/project/loaders/raw.js",
                "/project/loaders/yaml.js",
                "/project/lib/inject.ts",
                "/shared/server.ts",
            ]
            .map(std::path::PathBuf::from)
        );
        let credits: Vec<(&str, bool, &[String])> = result
            .entry_export_credits
            .iter()
            .map(|rule| {
                (
                    rule.path.pattern.as_str(),
                    rule.path.parent_relative,
                    rule.exports.as_slice(),
                )
            })
            .collect();
        let loader = LOADER_EXPORTS
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        assert_eq!(
            credits,
            [
                ("loaders/raw.js", false, loader.as_slice()),
                ("loaders/yaml.js", false, loader.as_slice()),
                (
                    "lib/inject.ts",
                    false,
                    &["onRouterTransitionStart".to_owned()]
                ),
                (
                    "../shared/server.ts",
                    true,
                    &["register".to_owned(), "onRequestError".to_owned()]
                ),
            ]
        );
    }

    #[test]
    fn mdx_credits_only_what_the_selected_compiler_loads() {
        let project = tempfile::tempdir().expect("temp dir");
        let packages = |config: &str| {
            let source = format!(
                r#"import mdx from "@next/mdx";
                export default mdx({{ options: {{ remarkPlugins: ["remark-gfm"] }} }})({config});"#
            );
            let mut packages = NextJsPlugin
                .resolve_fixture(
                    &project.path().join("next.config.ts"),
                    &source,
                    project.path(),
                )
                .referenced_dependencies;
            packages.retain(|package| package != "@next/mdx" && package != "next");
            packages.sort();
            packages.dedup();
            packages
        };
        let all = ["@mdx-js/loader", "@mdx-js/react", "remark-gfm"];
        assert_eq!(packages("{}"), all);
        assert_eq!(packages("{ experimental: { mdxRs: false } }"), all);
        for config in [
            "{ experimental: { mdxRs: true } }",
            "{ experimental: { mdxRs: process.env.RS } }",
            "{ experimental: ({ mdxRs: true } as any) }",
            "{ experimental: { ...{ mdxRs: { jsx: true } } } }",
        ] {
            assert_eq!(packages(config), ["@mdx-js/react"], "{config}");
        }
        std::fs::write(project.path().join("mdx-components.tsx"), "").expect("write file");
        assert_eq!(packages("{}"), ["@mdx-js/loader", "remark-gfm"]);
    }

    #[test]
    fn the_provider_option_replaces_the_default_provider() {
        for (provider, expected) in [
            ("'@mdx-js/preact'", Some("@mdx-js/preact")),
            ("process.env.PROVIDER", None),
        ] {
            let mut packages = dependencies(&format!(
                "import mdx from '@next/mdx';
                export default mdx({{ options: {{ providerImportSource: {provider} }} }})({{}});"
            ));
            packages.retain(|package| package.starts_with("@mdx-js/"));
            let expected: Vec<&str> = std::iter::once("@mdx-js/loader").chain(expected).collect();
            assert_eq!(packages, expected, "{provider}");
        }
    }

    #[test]
    fn a_resolve_call_names_a_file_only_for_a_path() {
        let packages = dependencies(
            r"export default { turbopack: { rules: {
                '*.a': { loaders: [import.meta.resolve('meta-loader')] },
                '*.b': { loaders: [createRequire(import.meta.url).resolve('created-loader/index.js')] },
                '*.c': { loaders: ['builtin:swc-loader', 'node:fs', '', registry.resolve('dead-loader')] },
                [name]: { nested: { loaders: ['named-loader'] } },
                '*.d': { [name]: { loaders: ['dead-loader'] } },
            } } };",
        );
        assert_eq!(packages, ["created-loader", "meta-loader", "named-loader"]);
    }

    #[test]
    fn reads_the_adapter_that_next_loads() {
        let adapter = |config: &str| {
            let result = NextJsPlugin.resolve_fixture(
                Path::new("/project/next.config.ts"),
                &format!("export default {config};"),
                Path::new("/project"),
            );
            (result.referenced_dependencies, result.setup_files)
        };
        let package = |name: &str| (vec![name.to_owned()], Vec::new());
        assert_eq!(
            adapter("{ adapterPath: 'old', experimental: { adapterPath: 'new' } }"),
            package("new")
        );
        assert_eq!(
            adapter("{ adapterPath: 'top', experimental: { ppr: true } }"),
            package("top")
        );
        for config in [
            "{ adapterPath: 'old', experimental: { adapterPath: process.env.ADAPTER } }",
            "{ adapterPath: './adapter.js' }",
        ] {
            assert_eq!(adapter(config), (Vec::new(), Vec::new()), "{config}");
        }
        assert_eq!(
            adapter("{ adapterPath: path.join(__dirname, 'adapter.js') }"),
            (Vec::new(), vec!["/project/adapter.js".into()])
        );
    }

    #[test]
    fn next_intl_credits_the_custom_request_config() {
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(project.path().join("lib")).expect("create dir");
        std::fs::write(project.path().join("lib/request.ts"), "").expect("write file");
        let files = |source: &str| {
            NextJsPlugin
                .resolve_fixture(
                    &project.path().join("next.config.js"),
                    source,
                    project.path(),
                )
                .setup_files
        };
        let request = project.path().join("lib/request.ts");
        for source in [
            r#"import create from "next-intl/plugin"; export default create("./lib/request.ts")({});"#,
            r#"import create from "next-intl/plugin"; const wrap = create({ requestConfig: "lib/request.ts" }); export default wrap({});"#,
            r#"module.exports = require("next-intl/plugin")("./lib/request.ts")({});"#,
            r#"import create from "next-intl/plugin"; export default create({ requestConfig: "./lib/request.ts" as string } satisfies Options)({});"#,
        ] {
            assert_eq!(files(source), std::slice::from_ref(&request), "{source}");
        }
        for source in [
            r#"import create from "other/plugin"; export default create("./lib/request.ts")({});"#,
            r#"import create from "next-intl/plugin"; export default create("./lib/missing.ts")({});"#,
            r#"import create from "next-intl/plugin"; export default create(process.env.CONFIG)({});"#,
        ] {
            assert!(files(source).is_empty(), "{source}");
        }
    }
}
