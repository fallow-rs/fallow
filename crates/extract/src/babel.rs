//! Babel preset and plugin name normalization and options extraction.
//!
//! Shared by the Babel config plugin in `fallow-core` and programmatic
//! `@babel/core` call extraction in `fallow-extract`.

use std::borrow::Cow;

use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, Expression, LogicalOperator, ObjectExpression,
    ObjectPropertyKind, PropertyKind,
};

use crate::js_text::JsText;

const MAX_SPREAD_DEPTH: u8 = 4;
const MAX_LIST_DEPTH: u8 = 8;

/// The kind of a Babel config entry. Babel normalizes preset and plugin names
/// with the same rules and a different infix.
#[derive(Clone, Copy)]
enum BabelEntryKind {
    Preset,
    Plugin,
}

impl BabelEntryKind {
    const fn infix(self) -> &'static str {
        match self {
            Self::Preset => "preset",
            Self::Plugin => "plugin",
        }
    }
}

/// Nesting scope of a Babel options object.
///
/// Babel allows `overrides` and `env` at the root, `env` inside an override,
/// and neither inside `env`.
#[derive(Clone, Copy)]
enum BabelOptionsScope {
    Root,
    Override,
    Env,
}

#[derive(Default)]
struct ResolvedBabelOptionProps<'a, 'b> {
    presets: Option<&'b Expression<'a>>,
    plugins: Option<&'b Expression<'a>>,
    overrides: Option<&'b Expression<'a>>,
    env: Option<&'b Expression<'a>>,
}

/// Resolve a Babel preset name to the npm package that Babel loads.
///
/// Returns `None` for a relative or absolute path.
#[must_use]
pub fn resolve_babel_preset_name(name: &str) -> Option<String> {
    standardize_babel_name(BabelEntryKind::Preset, name)
}

/// Resolve a Babel plugin name to the npm package that Babel loads.
///
/// Returns `None` for a relative or absolute path.
#[must_use]
pub fn resolve_babel_plugin_name(name: &str) -> Option<String> {
    standardize_babel_name(BabelEntryKind::Plugin, name)
}

/// Collect normalized npm package names from a Babel options object literal.
///
/// Walks `presets`, `plugins`, `overrides` (root only, allowing nested `env`),
/// and `env` (root and inside `overrides`, disallowing deeper nesting).
/// Resolves literal object spreads in property order so a later key overrides
/// an earlier one.
#[must_use]
pub fn collect_babel_options_packages(options: &ObjectExpression<'_>) -> Vec<String> {
    let mut packages = Vec::new();
    collect_scoped_babel_options(options, BabelOptionsScope::Root, &mut packages);
    packages
}

fn collect_scoped_babel_options(
    options: &ObjectExpression<'_>,
    scope: BabelOptionsScope,
    packages: &mut Vec<String>,
) {
    let mut resolved = ResolvedBabelOptionProps::default();
    collect_option_props(options, &mut resolved, 0);

    if let Some(presets) = resolved.presets {
        collect_babel_entry_list(presets, resolve_babel_preset_name, 0, packages);
    }
    if let Some(plugins) = resolved.plugins {
        collect_babel_entry_list(plugins, resolve_babel_plugin_name, 0, packages);
    }
    if matches!(scope, BabelOptionsScope::Root)
        && let Some(overrides) = resolved.overrides
    {
        collect_babel_overrides(overrides, packages);
    }
    if matches!(scope, BabelOptionsScope::Root | BabelOptionsScope::Override)
        && let Some(env) = resolved.env
    {
        collect_babel_env(env, packages);
    }
}

fn collect_option_props<'a, 'b>(
    options: &'b ObjectExpression<'a>,
    resolved: &mut ResolvedBabelOptionProps<'a, 'b>,
    spread_depth: u8,
) {
    for prop in &options.properties {
        match prop {
            ObjectPropertyKind::SpreadProperty(spread) if spread_depth < MAX_SPREAD_DEPTH => {
                if let Expression::ObjectExpression(spread_obj) =
                    spread.argument.get_inner_expression()
                {
                    collect_option_props(spread_obj, resolved, spread_depth + 1);
                }
            }
            ObjectPropertyKind::ObjectProperty(prop)
                if prop.kind == PropertyKind::Init && !prop.method =>
            {
                let Some(key) = prop.key.static_name() else {
                    continue;
                };
                match key.text().as_ref() {
                    "presets" => resolved.presets = Some(&prop.value),
                    "plugins" => resolved.plugins = Some(&prop.value),
                    "overrides" => resolved.overrides = Some(&prop.value),
                    "env" => resolved.env = Some(&prop.value),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn collect_babel_overrides(expr: &Expression<'_>, packages: &mut Vec<String>) {
    let Expression::ArrayExpression(arr) = expr.get_inner_expression() else {
        return;
    };
    for element in &arr.elements {
        if let Some(Expression::ObjectExpression(nested)) = element
            .as_expression()
            .map(Expression::get_inner_expression)
        {
            collect_scoped_babel_options(nested, BabelOptionsScope::Override, packages);
        }
    }
}

fn collect_babel_env(expr: &Expression<'_>, packages: &mut Vec<String>) {
    let Expression::ObjectExpression(env_obj) = expr.get_inner_expression() else {
        return;
    };
    let mut entries: Vec<(String, &Expression<'_>)> = Vec::new();
    collect_env_entries(env_obj, &mut entries, 0);
    for (_, value) in entries {
        if let Expression::ObjectExpression(nested) = value.get_inner_expression() {
            collect_scoped_babel_options(nested, BabelOptionsScope::Env, packages);
        }
    }
}

fn collect_env_entries<'a, 'b>(
    env_obj: &'b ObjectExpression<'a>,
    entries: &mut Vec<(String, &'b Expression<'a>)>,
    spread_depth: u8,
) {
    for prop in &env_obj.properties {
        match prop {
            ObjectPropertyKind::SpreadProperty(spread) if spread_depth < MAX_SPREAD_DEPTH => {
                if let Expression::ObjectExpression(spread_obj) =
                    spread.argument.get_inner_expression()
                {
                    collect_env_entries(spread_obj, entries, spread_depth + 1);
                }
            }
            ObjectPropertyKind::ObjectProperty(entry)
                if entry.kind == PropertyKind::Init && !entry.method =>
            {
                let Some(key) = entry.key.static_name() else {
                    continue;
                };
                let name = key.text();
                if let Some(existing) = entries.iter_mut().find(|(k, _)| k == name.as_ref()) {
                    existing.1 = &entry.value;
                } else {
                    entries.push((name.into_owned(), &entry.value));
                }
            }
            _ => {}
        }
    }
}

fn collect_babel_entry_list(
    expr: &Expression<'_>,
    resolve: fn(&str) -> Option<String>,
    depth: u8,
    packages: &mut Vec<String>,
) {
    if depth >= MAX_LIST_DEPTH {
        return;
    }
    match expr.get_inner_expression() {
        Expression::ArrayExpression(arr) => {
            collect_babel_array_entries(arr, resolve, depth + 1, packages);
        }
        Expression::CallExpression(call) => {
            if let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression()
                && member.property.name == "filter"
            {
                collect_babel_entry_list(&member.object, resolve, depth + 1, packages);
            }
        }
        Expression::ConditionalExpression(cond) => {
            collect_babel_entry_list(&cond.consequent, resolve, depth + 1, packages);
            collect_babel_entry_list(&cond.alternate, resolve, depth + 1, packages);
        }
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::And => {
                collect_babel_entry_list(&logical.right, resolve, depth + 1, packages);
            }
            LogicalOperator::Or | LogicalOperator::Coalesce => {
                collect_babel_entry_list(&logical.left, resolve, depth + 1, packages);
                collect_babel_entry_list(&logical.right, resolve, depth + 1, packages);
            }
        },
        _ => {}
    }
}

fn collect_babel_array_entries(
    arr: &ArrayExpression<'_>,
    resolve: fn(&str) -> Option<String>,
    depth: u8,
    packages: &mut Vec<String>,
) {
    for element in &arr.elements {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                collect_babel_entry_list(&spread.argument, resolve, depth, packages);
            }
            other => {
                if let Some(expr) = other.as_expression() {
                    collect_babel_single_entry(expr, resolve, depth, packages);
                }
            }
        }
    }
}

fn collect_babel_single_entry(
    expr: &Expression<'_>,
    resolve: fn(&str) -> Option<String>,
    depth: u8,
    packages: &mut Vec<String>,
) {
    if depth >= MAX_LIST_DEPTH {
        return;
    }
    if let Some(raw) = static_string_expr(expr) {
        if let Some(pkg) = resolve(&raw) {
            push_unique(packages, pkg);
        }
        return;
    }
    match expr.get_inner_expression() {
        Expression::ArrayExpression(tuple) => {
            if let Some(first) = tuple
                .elements
                .first()
                .and_then(ArrayExpressionElement::as_expression)
                && let Some(raw) = static_string_expr(first)
                && let Some(pkg) = resolve(&raw)
            {
                push_unique(packages, pkg);
            }
        }
        Expression::ConditionalExpression(cond) => {
            collect_babel_single_entry(&cond.consequent, resolve, depth + 1, packages);
            collect_babel_single_entry(&cond.alternate, resolve, depth + 1, packages);
        }
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::And => {
                collect_babel_single_entry(&logical.right, resolve, depth + 1, packages);
            }
            LogicalOperator::Or | LogicalOperator::Coalesce => {
                collect_babel_single_entry(&logical.left, resolve, depth + 1, packages);
                collect_babel_single_entry(&logical.right, resolve, depth + 1, packages);
            }
        },
        _ => {}
    }
}

fn static_string_expr<'a>(expr: &'a Expression<'a>) -> Option<Cow<'a, str>> {
    match expr.get_inner_expression() {
        Expression::StringLiteral(lit) => Some(lit.value.text()),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            let quasi = tpl.quasis.first()?;
            if let Some(cooked) = &quasi.value.cooked {
                Some(cooked.text())
            } else {
                Some(Cow::Borrowed(quasi.value.raw.as_str()))
            }
        }
        _ => None,
    }
}

fn push_unique(items: &mut Vec<String>, value: String) {
    if !items.contains(&value) {
        items.push(value);
    }
}

/// Apply the name normalization of Babel (`standardizeName` in
/// `@babel/core`), then keep only the package part of the result.
///
/// For a plugin (a preset uses `preset` in place of `plugin`):
/// - `"foo"` becomes `"babel-plugin-foo"`.
/// - `"@babel/foo"` becomes `"@babel/plugin-foo"`.
/// - `"@scope/foo"` becomes `"@scope/babel-plugin-foo"`, unless the name
///   already contains `babel-plugin`.
/// - `"@scope"` becomes `"@scope/babel-plugin"`.
/// - A name with a subpath, such as `"foo/bar"` or `"@scope/foo/bar"`, stays
///   as it is.
/// - `"module:<name>"` loads `<name>` with no change.
fn standardize_babel_name(kind: BabelEntryKind, name: &str) -> Option<String> {
    if let Some(exact) = name.strip_prefix("module:") {
        return package_of(exact);
    }
    if is_path(name) {
        return None;
    }

    let infix = kind.infix();
    let full = if let Some(scoped) = name.strip_prefix('@') {
        match scoped.split_once('/') {
            None if scoped == "babel" => name.to_string(),
            None => format!("{name}/babel-{infix}"),
            Some((_, tail)) if tail.contains('/') => name.to_string(),
            Some(("babel", tail)) if tail.starts_with(&format!("{infix}-")) => name.to_string(),
            Some(("babel", tail)) => format!("@babel/{infix}-{tail}"),
            Some((_, tail)) if names_babel_kind(tail, infix) => name.to_string(),
            Some((scope, tail)) => format!("@{scope}/babel-{infix}-{tail}"),
        }
    } else if name.contains('/') || name.starts_with(&format!("babel-{infix}-")) {
        name.to_string()
    } else {
        format!("babel-{infix}-{name}")
    };
    package_of(&full)
}

/// Whether a scoped package tail already names a Babel preset or plugin, as in
/// `babel-plugin`, `babel-plugin-foo` or `foo-babel-plugin`.
fn names_babel_kind(tail: &str, infix: &str) -> bool {
    let marker = format!("babel-{infix}");
    tail.match_indices(&marker).any(|(index, _)| {
        let rest = &tail[index + marker.len()..];
        rest.is_empty() || rest.starts_with('-')
    })
}

/// Whether a Babel entry names a file path instead of a package.
fn is_path(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.as_bytes().get(1) == Some(&b':')
}

/// The npm package of a specifier. A URL or another protocol gives `None`,
/// because a package name never contains `:`.
fn package_of(specifier: &str) -> Option<String> {
    if specifier.is_empty() || is_path(specifier) || specifier.contains(':') {
        return None;
    }
    Some(extract_package_name(specifier))
}

fn extract_package_name(specifier: &str) -> String {
    if specifier.starts_with('@') {
        let mut parts = specifier.splitn(3, '/');
        if let (Some(scope), Some(package)) = (parts.next(), parts.next()) {
            return format!("{scope}/{package}");
        }
        return specifier.to_string();
    }
    specifier.split('/').next().unwrap_or(specifier).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values come from `standardizeName` in `@babel/core`, followed by
    /// the package part of the result.
    #[test]
    fn names_follow_babel_normalization() {
        let cases: &[(&str, Option<&str>, Option<&str>)] = &[
            // (name, as a preset, as a plugin)
            ("env", Some("babel-preset-env"), Some("babel-plugin-env")),
            (
                "babel-preset-x",
                Some("babel-preset-x"),
                Some("babel-plugin-babel-preset-x"),
            ),
            (
                "@babel/env",
                Some("@babel/preset-env"),
                Some("@babel/plugin-env"),
            ),
            ("@babel/foo/bar", Some("@babel/foo"), Some("@babel/foo")),
            (
                "@emotion",
                Some("@emotion/babel-preset"),
                Some("@emotion/babel-plugin"),
            ),
            (
                "@scope/foo",
                Some("@scope/babel-preset-foo"),
                Some("@scope/babel-plugin-foo"),
            ),
            (
                "@scope/babel-plugin-foo",
                Some("@scope/babel-preset-babel-plugin-foo"),
                Some("@scope/babel-plugin-foo"),
            ),
            (
                "@scope/foo-babel-preset",
                Some("@scope/foo-babel-preset"),
                Some("@scope/babel-plugin-foo-babel-preset"),
            ),
            ("@nx/react/babel", Some("@nx/react"), Some("@nx/react")),
            ("foo/bar", Some("foo"), Some("foo")),
            (
                "module:@scope/pkg/sub",
                Some("@scope/pkg"),
                Some("@scope/pkg"),
            ),
            ("module:foo/lib/x", Some("foo"), Some("foo")),
            ("./local", None, None),
            ("../local", None, None),
            ("/abs/plugin.js", None, None),
            ("module:./local", None, None),
            ("module:", None, None),
            ("module:file:///x/y", None, None),
            ("C:\\babel\\plugin.js", None, None),
            ("C:/babel/plugin.js", None, None),
            ("@babel", Some("@babel"), Some("@babel")),
            (
                "@babel/preset-env",
                Some("@babel/preset-env"),
                Some("@babel/plugin-preset-env"),
            ),
            (
                "@babel/plugin-foo/bar",
                Some("@babel/plugin-foo"),
                Some("@babel/plugin-foo"),
            ),
            (
                "@scope/babel-pluginx",
                Some("@scope/babel-preset-babel-pluginx"),
                Some("@scope/babel-plugin-babel-pluginx"),
            ),
            (
                "@scope/babel-plugin",
                Some("@scope/babel-preset-babel-plugin"),
                Some("@scope/babel-plugin"),
            ),
            (
                "@scope/babel-plugin/sub",
                Some("@scope/babel-plugin"),
                Some("@scope/babel-plugin"),
            ),
            (
                "foo-babel-plugin",
                Some("babel-preset-foo-babel-plugin"),
                Some("babel-plugin-foo-babel-plugin"),
            ),
        ];
        for &(name, preset, plugin) in cases {
            assert_eq!(
                resolve_babel_preset_name(name).as_deref(),
                preset,
                "preset {name}"
            );
            assert_eq!(
                resolve_babel_plugin_name(name).as_deref(),
                plugin,
                "plugin {name}"
            );
        }
    }
}
