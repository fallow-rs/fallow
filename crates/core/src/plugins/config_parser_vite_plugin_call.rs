//! Read the options of a known plugin call in a Vite-style `plugins` list,
//! including lists wrapped in `lazyPlugins(...)` from `vite-plus`.

use fallow_extract::JsText;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};

use super::{
    MAX_VITE_PLUGIN_WRAPPER_DEPTH, expression_to_path_string, expression_to_string, find_property,
    find_variable_init_object, get_nested_expression, push_unique_string, with_budget,
};

const VITE_PLUS_PACKAGE: &str = "vite-plus";
const LAZY_PLUGINS_EXPORT: &str = "lazyPlugins";
const MAX_LAZY_UNWRAP_DEPTH: usize = 16;

/// One enclosing `lazyPlugins` callback scope (outer to inner).
#[derive(Clone, Copy)]
pub struct LazyCallbackScope<'a> {
    pub params: &'a FormalParameters<'a>,
    pub body: Option<&'a FunctionBody<'a>>,
}

/// A plugin call extracted from a Vite-style `plugins` expression.
pub struct VitePluginCallSite<'a> {
    pub call: &'a CallExpression<'a>,
    /// Enclosing `lazyPlugins` callback scopes, ordered from outermost to
    /// innermost. Empty for calls outside `lazyPlugins`.
    pub scopes: Vec<LazyCallbackScope<'a>>,
}

impl VitePluginCallSite<'_> {
    /// Stable pointer key for the innermost enclosing scope, used to reuse
    /// merged bindings across sibling calls inside the same callback.
    #[must_use]
    pub fn scope_key(&self) -> Option<usize> {
        self.scopes
            .last()
            .map(|scope| std::ptr::from_ref(scope.params) as usize)
    }
}

/// Local bindings of `lazyPlugins` imported from `vite-plus`.
#[derive(Default)]
pub struct LazyPluginsBindings {
    callables: Vec<String>,
    namespaces: Vec<String>,
}

impl LazyPluginsBindings {
    fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.namespaces.is_empty()
    }
}

/// Collect local bindings of `lazyPlugins` imported from `vite-plus`.
#[must_use]
pub fn collect_lazy_plugins_bindings(program: &Program<'_>) -> LazyPluginsBindings {
    let mut bindings = LazyPluginsBindings::default();
    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.import_kind.is_type() || decl.source.value != VITE_PLUS_PACKAGE {
            continue;
        }
        let Some(specifiers) = &decl.specifiers else {
            continue;
        };
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(spec)
                    if !spec.import_kind.is_type()
                        && spec.imported.name().as_ref() == LAZY_PLUGINS_EXPORT =>
                {
                    push_unique_string(&mut bindings.callables, spec.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                    push_unique_string(&mut bindings.namespaces, spec.local.name.to_string());
                }
                _ => {}
            }
        }
    }
    bindings
}

/// Collect plugin call sites from a Vite-style `plugins` expression using
/// precomputed `lazyPlugins` bindings.
///
/// Unwraps plain arrays, nested plugin arrays, conditionals, logical
/// fallbacks such as `lazyPlugins(...) ?? []`, and `lazyPlugins(...)` calls
/// imported from `vite-plus` (including spread elements such as
/// `...lazyPlugins(...)`).
#[must_use]
pub fn collect_vite_plugin_calls_with_bindings<'a>(
    lazy_bindings: &LazyPluginsBindings,
    expr: &'a Expression<'a>,
) -> Vec<VitePluginCallSite<'a>> {
    let mut sites = Vec::new();
    let mut scopes = Vec::new();
    collect_plugin_calls_from_list_expr(expr, lazy_bindings, &mut scopes, 0, &mut sites);
    sites
}

fn is_lazy_plugins_call(call: &CallExpression<'_>, bindings: &LazyPluginsBindings) -> bool {
    if bindings.is_empty() {
        return false;
    }
    match &call.callee {
        Expression::Identifier(id) => bindings
            .callables
            .iter()
            .any(|name| name == id.name.as_str()),
        Expression::StaticMemberExpression(member)
            if matches!(
                &member.object,
                Expression::Identifier(object)
                    if bindings.namespaces.iter().any(|name| name == object.name.as_str())
            ) =>
        {
            member.property.name == LAZY_PLUGINS_EXPORT
        }
        _ => false,
    }
}

fn unwrap_ts_and_parens<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        match expr {
            Expression::ParenthesizedExpression(paren) => expr = &paren.expression,
            Expression::TSSatisfiesExpression(ts_sat) => expr = &ts_sat.expression,
            Expression::TSAsExpression(ts_as) => expr = &ts_as.expression,
            Expression::TSNonNullExpression(ts_nn) => expr = &ts_nn.expression,
            _ => return expr,
        }
    }
}

/// Extract the callback scope and returned list expression from a
/// `lazyPlugins(cb)` call.
fn unwrap_lazy_plugins_callback<'a>(
    call: &'a CallExpression<'a>,
) -> Option<(LazyCallbackScope<'a>, &'a Expression<'a>)> {
    let arg = unwrap_ts_and_parens(call.arguments.first()?.as_expression()?);
    match arg {
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                let returned = last_top_level_return(body)?;
                Some((
                    LazyCallbackScope {
                        params: &arrow.params,
                        body: Some(body),
                    },
                    returned,
                ))
            }
            body => Some((
                LazyCallbackScope {
                    params: &arrow.params,
                    body: None,
                },
                body.as_expression()?,
            )),
        },
        Expression::FunctionExpression(func) => {
            let body = func.body.as_deref()?;
            let returned = last_top_level_return(body)?;
            Some((
                LazyCallbackScope {
                    params: &func.params,
                    body: Some(body),
                },
                returned,
            ))
        }
        _ => None,
    }
}

fn last_top_level_return<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    body.statements.iter().rev().find_map(|stmt| match stmt {
        Statement::ReturnStatement(ret) => ret.argument.as_ref(),
        _ => None,
    })
}

fn collect_from_lazy_plugins_call<'a>(
    call: &'a CallExpression<'a>,
    lazy_bindings: &LazyPluginsBindings,
    scopes: &mut Vec<LazyCallbackScope<'a>>,
    depth: usize,
    sites: &mut Vec<VitePluginCallSite<'a>>,
) {
    if let Some((scope, returned)) = unwrap_lazy_plugins_callback(call) {
        scopes.push(scope);
        collect_plugin_calls_from_list_expr(returned, lazy_bindings, scopes, depth + 1, sites);
        scopes.pop();
    }
}

/// Collect plugin calls from an expression that evaluates to a plugin array
/// (the `plugins` property, a nested plugin array, a `...spread` target, a
/// conditional or logical branch, or a `lazyPlugins(...)` return value).
fn collect_plugin_calls_from_list_expr<'a>(
    expr: &'a Expression<'a>,
    lazy_bindings: &LazyPluginsBindings,
    scopes: &mut Vec<LazyCallbackScope<'a>>,
    depth: usize,
    sites: &mut Vec<VitePluginCallSite<'a>>,
) {
    if depth >= MAX_LAZY_UNWRAP_DEPTH {
        return;
    }
    match unwrap_ts_and_parens(expr) {
        Expression::ArrayExpression(array) => {
            collect_plugin_calls_from_array(array, lazy_bindings, scopes, depth, sites);
        }
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::Coalesce | LogicalOperator::Or => {
                collect_plugin_calls_from_list_expr(
                    &logical.left,
                    lazy_bindings,
                    scopes,
                    depth + 1,
                    sites,
                );
                collect_plugin_calls_from_list_expr(
                    &logical.right,
                    lazy_bindings,
                    scopes,
                    depth + 1,
                    sites,
                );
            }
            LogicalOperator::And => {
                collect_plugin_calls_from_list_expr(
                    &logical.right,
                    lazy_bindings,
                    scopes,
                    depth + 1,
                    sites,
                );
            }
        },
        Expression::ConditionalExpression(conditional) => {
            collect_plugin_calls_from_list_expr(
                &conditional.consequent,
                lazy_bindings,
                scopes,
                depth + 1,
                sites,
            );
            collect_plugin_calls_from_list_expr(
                &conditional.alternate,
                lazy_bindings,
                scopes,
                depth + 1,
                sites,
            );
        }
        Expression::CallExpression(call) if is_lazy_plugins_call(call, lazy_bindings) => {
            collect_from_lazy_plugins_call(call, lazy_bindings, scopes, depth, sites);
        }
        Expression::CallExpression(call) => {
            sites.push(VitePluginCallSite {
                call,
                scopes: scopes.clone(),
            });
        }
        _ => {}
    }
}

fn collect_plugin_calls_from_array<'a>(
    array: &'a ArrayExpression<'a>,
    lazy_bindings: &LazyPluginsBindings,
    scopes: &mut Vec<LazyCallbackScope<'a>>,
    depth: usize,
    sites: &mut Vec<VitePluginCallSite<'a>>,
) {
    for element in &array.elements {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                collect_plugin_calls_from_list_expr(
                    &spread.argument,
                    lazy_bindings,
                    scopes,
                    depth + 1,
                    sites,
                );
            }
            _ => {
                let Some(item) = element.as_expression() else {
                    continue;
                };
                match unwrap_ts_and_parens(item) {
                    Expression::CallExpression(call)
                        if is_lazy_plugins_call(call, lazy_bindings) =>
                    {
                        collect_from_lazy_plugins_call(call, lazy_bindings, scopes, depth, sites);
                    }
                    Expression::CallExpression(call) => {
                        sites.push(VitePluginCallSite {
                            call,
                            scopes: scopes.clone(),
                        });
                    }
                    Expression::ArrayExpression(_)
                    | Expression::LogicalExpression(_)
                    | Expression::ConditionalExpression(_) => {
                        collect_plugin_calls_from_list_expr(
                            item,
                            lazy_bindings,
                            scopes,
                            depth + 1,
                            sites,
                        );
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Collect every local identifier declared by a `lazyPlugins` callback scope
/// (its parameters plus top-level variable, function, and class declarations).
pub fn visit_scope_shadowed_names(scope: LazyCallbackScope<'_>, mut on_name: impl FnMut(&str)) {
    for param in &scope.params.items {
        visit_binding_pattern_names(&param.pattern, &mut on_name);
    }
    if let Some(rest) = &scope.params.rest {
        visit_binding_pattern_names(&rest.rest.argument, &mut on_name);
    }
    let Some(body) = scope.body else {
        return;
    };
    for stmt in &body.statements {
        match stmt {
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    visit_binding_pattern_names(&declarator.id, &mut on_name);
                }
            }
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    on_name(id.name.as_str());
                }
            }
            Statement::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    on_name(id.name.as_str());
                }
            }
            _ => {}
        }
    }
}

fn visit_binding_pattern_names(pattern: &BindingPattern<'_>, on_name: &mut impl FnMut(&str)) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => on_name(id.name.as_str()),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                visit_binding_pattern_names(&prop.value, on_name);
            }
            if let Some(rest) = &obj.rest {
                visit_binding_pattern_names(&rest.argument, on_name);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr
                .elements
                .iter()
                .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
            {
                visit_binding_pattern_names(elem, on_name);
            }
            if let Some(rest) = &arr.rest {
                visit_binding_pattern_names(&rest.argument, on_name);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            visit_binding_pattern_names(&assign.left, on_name);
        }
    }
}

/// Collect local bindings from `const ... = await import(package)` and
/// `const [...] = await Promise.all([import(package), ...])` declarations in a
/// `lazyPlugins` callback body.
///
/// Calls `on_binding(imported_name, local_name)` for destructured bindings
/// (where `"default"` is the default export) and `on_namespace(local_name)` for
/// whole-module bindings (`const ns = await import(package)`).
pub fn visit_dynamic_import_bindings(
    body: &FunctionBody<'_>,
    package: &str,
    mut on_binding: impl FnMut(&str, &str),
    mut on_namespace: impl FnMut(&str),
) {
    for stmt in &body.statements {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for declarator in &decl.declarations {
            visit_dynamic_import_declarator(
                declarator,
                package,
                &mut on_binding,
                &mut on_namespace,
            );
        }
    }
}

fn visit_dynamic_import_declarator(
    declarator: &VariableDeclarator<'_>,
    package: &str,
    on_binding: &mut impl FnMut(&str, &str),
    on_namespace: &mut impl FnMut(&str),
) {
    let Some(init) = declarator.init.as_ref() else {
        return;
    };
    let init = unwrap_ts_and_parens(init);
    // `const x = (await import("pkg")).default`
    if let Expression::StaticMemberExpression(member) = init
        && awaited_import_package(&member.object) == Some(package)
        && let BindingPattern::BindingIdentifier(id) = &declarator.id
    {
        on_binding(member.property.name.as_str(), id.name.as_str());
        return;
    }
    // `const [{ default: a }, b] = await Promise.all([import("pkg"), ...])`
    if let BindingPattern::ArrayPattern(pattern) = &declarator.id
        && let Some(items) = awaited_promise_all_elements(init)
    {
        visit_promise_all_bindings(pattern, items, package, on_binding, on_namespace);
        return;
    }
    if awaited_import_package(init) == Some(package) {
        bind_imported_module_pattern(&declarator.id, on_binding, on_namespace);
    }
}

fn visit_promise_all_bindings(
    pattern: &ArrayPattern<'_>,
    items: &[ArrayExpressionElement<'_>],
    package: &str,
    on_binding: &mut impl FnMut(&str, &str),
    on_namespace: &mut impl FnMut(&str),
) {
    for (elem_pat, elem_expr) in pattern.elements.iter().zip(items.iter()) {
        let (Some(elem_pat), Some(elem_expr)) =
            (elem_pat.as_binding_pattern(), elem_expr.as_expression())
        else {
            continue;
        };
        if import_expr_package(elem_expr) == Some(package) {
            bind_imported_module_pattern(elem_pat, on_binding, on_namespace);
        }
    }
}

fn bind_imported_module_pattern(
    pattern: &BindingPattern<'_>,
    on_binding: &mut impl FnMut(&str, &str),
    on_namespace: &mut impl FnMut(&str),
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            on_namespace(id.name.as_str());
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                let Some(imported) = prop.key.static_name() else {
                    continue;
                };
                if let BindingPattern::BindingIdentifier(local) = &prop.value {
                    on_binding(imported.text().as_ref(), local.name.as_str());
                }
            }
        }
        _ => {}
    }
}

fn import_expr_package<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    let Expression::ImportExpression(import_expr) = unwrap_ts_and_parens(expr) else {
        return None;
    };
    match unwrap_ts_and_parens(&import_expr.source) {
        Expression::StringLiteral(lit) => lit.value.as_str(),
        _ => None,
    }
}

fn awaited_import_package<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    let Expression::AwaitExpression(await_expr) = unwrap_ts_and_parens(expr) else {
        return None;
    };
    import_expr_package(&await_expr.argument)
}

fn awaited_promise_all_elements<'a>(
    expr: &'a Expression<'a>,
) -> Option<&'a oxc_allocator::Vec<'a, ArrayExpressionElement<'a>>> {
    let Expression::AwaitExpression(await_expr) = unwrap_ts_and_parens(expr) else {
        return None;
    };
    let Expression::CallExpression(call) = unwrap_ts_and_parens(&await_expr.argument) else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = unwrap_ts_and_parens(&call.callee) else {
        return None;
    };
    if member.property.name != "all"
        || !matches!(
            unwrap_ts_and_parens(&member.object),
            Expression::Identifier(id) if id.name == "Promise"
        )
    {
        return None;
    }
    let Expression::ArrayExpression(arr) =
        unwrap_ts_and_parens(call.arguments.first()?.as_expression()?)
    else {
        return None;
    };
    Some(&arr.elements)
}

/// Apply each enclosing `lazyPlugins` callback scope (outer to inner) to
/// top-level `PluginImportBindings`, removing shadowed local names before
/// adding dynamic `await import(package)` bindings from that scope.
fn merge_scoped_plugin_import_bindings(
    top: &PluginImportBindings,
    scopes: &[LazyCallbackScope<'_>],
    package: &str,
) -> PluginImportBindings {
    let mut merged = PluginImportBindings {
        export: top.export,
        callables: top.callables.clone(),
        namespaces: top.namespaces.clone(),
    };
    for &scope in scopes {
        visit_scope_shadowed_names(scope, |name| {
            merged.callables.retain(|existing| existing != name);
            merged.namespaces.retain(|existing| existing != name);
        });
        if let Some(body) = scope.body {
            visit_dynamic_import_bindings(
                body,
                package,
                |imported, local| {
                    if imported == top.export {
                        push_unique_string(&mut merged.callables, local.to_string());
                    }
                },
                |namespace| {
                    push_unique_string(&mut merged.namespaces, namespace.to_string());
                },
            );
        }
    }
    merged
}

/// Extract option dependencies across every Vite config object in `source`,
/// applying `read_call` to each plugin call site with its scoped bindings.
pub(super) fn extract_vite_plugin_option_deps<R: Copy + Sync>(
    ast: &super::ParsedConfigAst<'_, '_>,
    readers: &[(R, &str, &'static str)],
    read_call: impl Fn(&CallExpression<'_>, &[(PluginImportBindings, R)], &mut Vec<String>) + Sync,
) -> Vec<String> {
    if !readers.iter().any(|(_, pkg, _)| ast.source.contains(*pkg)) {
        return Vec::new();
    }
    ast.read(|program| {
        let top_bindings: Vec<(PluginImportBindings, R, &str)> = readers
            .iter()
            .filter(|(_, pkg, _)| ast.source.contains(*pkg))
            .map(|(reader, pkg, export)| {
                (
                    collect_plugin_import_bindings(program, pkg, export),
                    *reader,
                    *pkg,
                )
            })
            .collect();
        let top_active: Vec<(PluginImportBindings, R)> = top_bindings
            .iter()
            .filter(|(imports, _, _)| !imports.is_empty())
            .map(|(imports, reader, _)| {
                (
                    PluginImportBindings {
                        export: imports.export,
                        callables: imports.callables.clone(),
                        namespaces: imports.namespaces.clone(),
                    },
                    *reader,
                )
            })
            .collect();

        let lazy_bindings = collect_lazy_plugins_bindings(program);
        let read_obj = |obj: &ObjectExpression<'_>| -> Option<Vec<String>> {
            let plugins = get_nested_expression(obj, &["plugins"])?;
            let sites = collect_vite_plugin_calls_with_bindings(&lazy_bindings, plugins);
            let mut deps = Vec::new();
            let mut cached_scope: Option<(usize, Vec<(PluginImportBindings, R)>)> = None;
            for site in sites {
                let active: &[(PluginImportBindings, R)] = if let Some(key) = site.scope_key() {
                    if cached_scope.as_ref().is_none_or(|(k, _)| *k != key) {
                        let merged = top_bindings
                            .iter()
                            .map(|(imports, reader, pkg)| {
                                (
                                    merge_scoped_plugin_import_bindings(imports, &site.scopes, pkg),
                                    *reader,
                                )
                            })
                            .filter(|(imports, _)| !imports.is_empty())
                            .collect();
                        cached_scope = Some((key, merged));
                    }
                    &cached_scope.as_ref()?.1
                } else {
                    &top_active
                };
                if !active.is_empty() {
                    read_call(site.call, active, &mut deps);
                }
            }
            (!deps.is_empty()).then_some(deps)
        };
        if let Some(arr) = super::find_default_export_array(program) {
            let mut deps = Vec::new();
            for obj in arr
                .elements
                .iter()
                .filter_map(|element| element.as_expression().and_then(super::object_expression))
            {
                if let Some(found) = read_obj(obj) {
                    for dep in found {
                        push_unique_string(&mut deps, dep);
                    }
                }
            }
            return (!deps.is_empty()).then_some(deps);
        }
        super::read_each_config(program, read_obj)
    })
    .unwrap_or_default()
}

/// Extract a path string at `option_path` in the options object of a call to
/// the export `export` of `package` in a Vite-style `plugins` array, such as
/// `paraglideVitePlugin({ project: "./project.inlang" })`.
///
/// The call must use a binding that an `import` of `package` declares for
/// that export, or a namespace import followed by `.export`.
impl super::ParsedConfigAst<'_, '_> {
    pub(crate) fn vite_plugin_option_path(
        &self,
        package: &str,
        export: &'static str,
        option_path: &[&str],
    ) -> Option<String> {
        if !self.source.contains(package) {
            return None;
        }
        read_calls(self, "plugins", package, export, |_, options| {
            expression_to_path_string(get_nested_expression(options?, option_path)?)
        })?
        .pop()
    }
}

/// One string-list option of a plugin call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StringListOption {
    /// The call does not set the option, so the plugin default applies.
    Missing,
    /// The static strings of the option.
    Values(Vec<String>),
    /// The option has a value that is not a static string or array.
    Unreadable,
}

impl super::ParsedConfigAst<'_, '_> {
    /// Extract string-list options of a call to the default export of `package`
    /// in a Vite-style `plugins` array, such as
    /// `Pages({ dirs: ["src/pages", { dir: "src/admin" }] })`.
    ///
    /// Returns one entry for each key of `keys`, or `None` when no call matches
    /// or the options argument is not an object literal. A call without
    /// arguments gives [`StringListOption::Missing`] for each key. A string gives
    /// one value. An array gives each string element, and the string at
    /// `object_key` of each object element.
    #[must_use]
    pub(crate) fn vite_plugin_call_string_lists(
        &self,
        package: &str,
        keys: &[&str],
        object_key: &str,
    ) -> Option<Vec<StringListOption>> {
        self.read_each_vite_plugin_call(package, "default", |_, options| {
            Some(
                keys.iter()
                    .map(|key| {
                        options
                            .and_then(|options| find_property(options, key))
                            .map_or(StringListOption::Missing, |property| {
                                string_list(&property.value, object_key)
                            })
                    })
                    .collect(),
            )
        })?
        .pop()
    }
}

fn string_list(expression: &Expression<'_>, object_key: &str) -> StringListOption {
    if let Some(value) = expression_to_string(expression) {
        return StringListOption::Values(vec![value]);
    }
    let Expression::ArrayExpression(array) = expression else {
        return StringListOption::Unreadable;
    };
    let values: Option<Vec<String>> = array
        .elements
        .iter()
        .map(|element| match element.as_expression()? {
            Expression::ObjectExpression(object) => {
                expression_to_string(&find_property(object, object_key)?.value)
            }
            expression => expression_to_string(expression),
        })
        .collect();
    values.map_or(StringListOption::Unreadable, StringListOption::Values)
}

impl super::ParsedConfigAst<'_, '_> {
    /// Read the options of each call to the export `export` of `package` in a
    /// Vite-style `plugins` list, in source order. `read` gets the config object
    /// that holds the list, and `None` for a call without arguments. A call whose
    /// first argument is not an object literal or a top-level variable with one
    /// is skipped, because its options are unknown. Returns `None` when no call
    /// gives a value.
    pub(crate) fn read_each_vite_plugin_call<T>(
        &self,
        package: &str,
        export: &'static str,
        read: impl Fn(&ObjectExpression<'_>, Option<&ObjectExpression<'_>>) -> Option<T> + Send + Sync,
    ) -> Option<Vec<T>> {
        self.read_each_plugin_call("plugins", package, export, read)
    }

    /// [`Self::read_each_vite_plugin_call`] for the list at the config key
    /// `list`, such as the Nitro `modules`.
    pub(crate) fn read_each_plugin_call<T>(
        &self,
        list: &str,
        package: &str,
        export: &'static str,
        read: impl Fn(&ObjectExpression<'_>, Option<&ObjectExpression<'_>>) -> Option<T> + Send + Sync,
    ) -> Option<Vec<T>> {
        if !self.source.contains(package) {
            return None;
        }
        read_calls(self, list, package, export, read)
    }

    /// Read the arguments of each call to the export `export` of `package`,
    /// at any place in the config file.
    pub(crate) fn read_each_imported_call<T>(
        &self,
        package: &str,
        export: &'static str,
        read: impl Fn(&[Argument<'_>]) -> Option<T> + Send + Sync,
    ) -> Vec<T> {
        if !self.source.contains(package) {
            return Vec::new();
        }
        self.read(|program| {
            let mut visitor = ImportedCallVisitor {
                imports: collect_plugin_import_bindings(program, package, export),
                read,
                values: Vec::new(),
            };
            if !visitor.imports.is_empty() {
                visitor.visit_program(program);
            }
            Some(visitor.values)
        })
        .unwrap_or_default()
    }
}

struct ImportedCallVisitor<T, F> {
    imports: PluginImportBindings,
    read: F,
    values: Vec<T>,
}

impl<'a, T, F: Fn(&[Argument<'_>]) -> Option<T>> Visit<'a> for ImportedCallVisitor<T, F> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if is_plugin_binding_call(call, &self.imports) {
            self.values.extend((self.read)(&call.arguments));
        }
        walk::walk_call_expression(self, call);
    }
}

fn read_calls<T>(
    ast: &super::ParsedConfigAst<'_, '_>,
    list: &str,
    package: &str,
    export: &'static str,
    read: impl Fn(&ObjectExpression<'_>, Option<&ObjectExpression<'_>>) -> Option<T> + Send + Sync,
) -> Option<Vec<T>> {
    ast.read(|program| {
        let top_imports = collect_plugin_import_bindings(program, package, export);
        let lazy_bindings = collect_lazy_plugins_bindings(program);
        super::read_last_match(program, |obj| {
            let plugins = get_nested_expression(obj, &[list])?;
            let sites = collect_vite_plugin_calls_with_bindings(&lazy_bindings, plugins);
            let mut cached_scope: Option<(usize, PluginImportBindings)> = None;
            let values: Vec<T> = sites
                .into_iter()
                .filter_map(|site| {
                    let imports: &PluginImportBindings = if let Some(key) = site.scope_key() {
                        if cached_scope.as_ref().is_none_or(|(k, _)| *k != key) {
                            let merged = merge_scoped_plugin_import_bindings(
                                &top_imports,
                                &site.scopes,
                                package,
                            );
                            cached_scope = Some((key, merged));
                        }
                        &cached_scope.as_ref()?.1
                    } else {
                        &top_imports
                    };
                    if imports.is_empty() {
                        return None;
                    }
                    let call = find_plugin_binding_call(site.call, imports, 0)?;
                    match call
                        .arguments
                        .first()
                        .map(|argument| argument.as_expression().map(unwrap_ts_and_parens))
                    {
                        None => read(obj, None),
                        Some(Some(Expression::ObjectExpression(options))) => {
                            read(obj, Some(options))
                        }
                        Some(Some(Expression::Identifier(name))) => {
                            let options = with_budget(|budget| {
                                find_variable_init_object(program, &name.name, budget)
                            })?;
                            read(obj, Some(options))
                        }
                        Some(_) => None,
                    }
                })
                .collect();
            (!values.is_empty()).then_some(values)
        })
    })
}

/// The local names that `import` declarations bind to one export of one
/// plugin package. `export` is `"default"` for the default export.
pub(super) struct PluginImportBindings {
    export: &'static str,
    callables: Vec<String>,
    namespaces: Vec<String>,
}

impl PluginImportBindings {
    pub(super) fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.namespaces.is_empty()
    }
}

fn collect_plugin_import_bindings(
    program: &Program<'_>,
    package: &str,
    export: &'static str,
) -> PluginImportBindings {
    let mut imports = PluginImportBindings {
        export,
        callables: Vec::new(),
        namespaces: Vec::new(),
    };

    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.source.value != package {
            continue;
        }
        let Some(specifiers) = &decl.specifiers else {
            continue;
        };
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier)
                    if export == "default" =>
                {
                    push_unique_string(&mut imports.callables, specifier.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportSpecifier(specifier)
                    if specifier.imported.name().as_ref() == export =>
                {
                    push_unique_string(&mut imports.callables, specifier.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    push_unique_string(&mut imports.namespaces, specifier.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportSpecifier(_)
                | ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
            }
        }
    }

    imports
}

/// Find the call to a plugin binding, looking through wrapper calls such as
/// `profile(plugin({ ... }))`.
fn find_plugin_binding_call<'a>(
    call: &'a CallExpression<'a>,
    imports: &PluginImportBindings,
    depth: usize,
) -> Option<&'a CallExpression<'a>> {
    if is_plugin_binding_call(call, imports) {
        return Some(call);
    }
    if depth >= MAX_VITE_PLUGIN_WRAPPER_DEPTH {
        return None;
    }
    call.arguments
        .iter()
        .find_map(|argument| match argument.as_expression() {
            Some(Expression::CallExpression(inner)) => {
                find_plugin_binding_call(inner, imports, depth + 1)
            }
            _ => None,
        })
}

/// Whether `call` calls the bound export of the plugin package, through a
/// direct import binding or a namespace import.
pub(super) fn is_plugin_binding_call(
    call: &CallExpression<'_>,
    imports: &PluginImportBindings,
) -> bool {
    match &call.callee {
        Expression::Identifier(identifier) => imports
            .callables
            .iter()
            .any(|name| name == identifier.name.as_str()),
        Expression::StaticMemberExpression(member) if matches!(&member.object, Expression::Identifier(object) if imports.namespaces.iter().any(|name| name == object.name.as_str())) => {
            member.property.name == imports.export
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn ts_path() -> &'static Path {
        Path::new("/project/vite.config.ts")
    }

    #[test]
    fn lazy_plugins_unwraps_babel_option_dependencies() {
        let source = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: lazyPlugins(() => [
                    react({
                        babel: {
                            plugins: ["babel-plugin-lazy"],
                        },
                    }),
                ]),
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_dependencies()),
            vec!["babel-plugin-lazy"]
        );
    }

    #[test]
    fn lazy_plugins_async_dynamic_import_unwraps_options() {
        let source = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";

            export default defineConfig({
                plugins: lazyPlugins(async () => {
                    const { default: react } = await import("@vitejs/plugin-react");
                    const { default: vuetify } = await import("vite-plugin-vuetify");
                    const { default: Pages } = await import("vite-plugin-pages");
                    return [
                        react({ babel: { plugins: ["babel-plugin-async"] } }),
                        vuetify({ styles: { configFile: "src/styles/settings.scss" } }),
                        Pages({ dirs: ["src/views"] }),
                    ];
                }),
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_dependencies()),
            vec!["babel-plugin-async"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_path(
                    "vite-plugin-vuetify",
                    "default",
                    &["styles", "configFile"]
                )),
            Some("src/styles/settings.scss".to_string())
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_call_string_lists("vite-plugin-pages", &["dirs"], "dir")),
            Some(vec![StringListOption::Values(vec![
                "src/views".to_string()
            ])])
        );
    }

    #[test]
    fn lazy_plugins_promise_all_dynamic_import_unwraps_options() {
        let source = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";

            export default defineConfig({
                plugins: lazyPlugins(async () => {
                    const [{ default: react }, { default: vuetify }] = await Promise.all([
                        import("@vitejs/plugin-react"),
                        import("vite-plugin-vuetify"),
                    ]);
                    return [
                        react({ babel: { plugins: ["babel-plugin-parallel"] } }),
                        vuetify({ styles: { configFile: "src/parallel.scss" } }),
                    ];
                }),
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_dependencies()),
            vec!["babel-plugin-parallel"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_path(
                    "vite-plugin-vuetify",
                    "default",
                    &["styles", "configFile"]
                )),
            Some("src/parallel.scss".to_string())
        );
    }

    #[test]
    fn lazy_plugins_namespace_alias_coalesce_spread_and_nested_array() {
        let source = r#"
            import * as vp from "vite-plus";
            import vuetify from "vite-plugin-vuetify";

            export default vp.defineConfig({
                plugins: [
                    ...(vp.lazyPlugins(() => [
                        [vuetify({ styles: { configFile: "src/theme.scss" } })],
                    ]) ?? []),
                ],
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_path(
                    "vite-plugin-vuetify",
                    "default",
                    &["styles", "configFile"]
                )),
            Some("src/theme.scss".to_string())
        );
    }

    #[test]
    fn lazy_plugins_in_logical_and_conditional_expressions() {
        let logical_and = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: [
                    isProd && lazyPlugins(() => [
                        react({ babel: { plugins: ["babel-plugin-and"] } }),
                    ]),
                ],
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(logical_and, ts_path(), |ast| ast
                .vite_plugin_option_dependencies()),
            vec!["babel-plugin-and"]
        );

        let conditional = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: isProd
                    ? lazyPlugins(() => [
                        react({ babel: { plugins: ["babel-plugin-cond"] } }),
                    ])
                    : [],
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(conditional, ts_path(), |ast| ast
                .vite_plugin_option_dependencies()),
            vec!["babel-plugin-cond"]
        );
    }

    #[test]
    fn shadowed_binding_inside_lazy_plugins_does_not_credit() {
        let source = r#"
            import { defineConfig, lazyPlugins } from "vite-plus";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: lazyPlugins(async () => {
                    const { default: react } = await import("other-plugin");
                    return [
                        react({ babel: { plugins: ["babel-plugin-shadowed"] } }),
                    ];
                }),
            });
        "#;
        assert!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_dependencies())
            .is_empty()
        );
    }

    #[test]
    fn last_plugin_call_in_array_wins() {
        let source = r#"
            import { defineConfig } from "vite";
            import Pages from "vite-plugin-pages";

            export default defineConfig({
                plugins: [Pages(), Pages({ dirs: ["src/views"] })],
            });
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_call_string_lists("vite-plugin-pages", &["dirs"], "dir")),
            Some(vec![StringListOption::Values(vec![
                "src/views".to_string()
            ])])
        );
    }

    #[test]
    fn non_vite_plus_lazy_plugins_does_not_unwrap() {
        let source = r#"
            import { defineConfig } from "vite";
            import react from "@vitejs/plugin-react";

            function lazyPlugins(cb) {
                return cb();
            }

            export default defineConfig({
                plugins: lazyPlugins(() => [
                    react({ babel: { plugins: ["babel-plugin-local"] } }),
                ]),
            });
        "#;
        assert!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .vite_plugin_option_dependencies())
            .is_empty()
        );
    }
}
