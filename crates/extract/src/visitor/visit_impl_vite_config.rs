//! Programmatic Vite API calls that load a custom config file via
//! `{ configFile }` (issue #5751).
//!
//! Recognizes first-argument `InlineConfig` calls to `build`, `createServer`,
//! `preview`, `resolveConfig`, and `createBuilder` gated on non-type-only
//! imports or requires from `vite`, `rolldown-vite`, or `vite-plus`.
//!
//! Contract boundary: this pass provides graph reachability, `default` export
//! credit, and transitive imports from the referenced config file. Vite plugin
//! config parsing (`build.rollupOptions.input`, `resolve.alias`, `optimizeDeps`)
//! remains in the prelude plugin stage.

use std::borrow::Cow;

use oxc_ast::ast::*;

use rustc_hash::FxHashMap;

use crate::DynamicImportInfo;
use crate::js_text::JsText;

use super::super::super::ModuleInfoExtractor;
use super::super::super::dynamic_import_shapes::extract_import_expression;
use super::super::extract_object_pattern_bindings;

/// Packages that expose Vite's programmatic build and server APIs.
/// Keep in sync with `ENABLERS` in `crates/core/src/plugins/vite.rs`.
const VITE_PACKAGES: &[&str] = &["vite", "rolldown-vite", "vite-plus"];

/// Vite API functions that accept an `InlineConfig` object with `configFile`
/// as their first argument.
const VITE_CONFIG_API_NAMES: &[&str] = &[
    "build",
    "createServer",
    "preview",
    "resolveConfig",
    "createBuilder",
];

/// File extensions valid for a JavaScript or TypeScript Vite config module.
const VITE_CONFIG_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "ts", "mts", "cts"];

/// Provenance of a local binding imported from a Vite package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum ViteBindingKind {
    /// A directly imported or destructured Vite API function (such as `build`).
    ApiFunction,
    /// A namespace or whole-module binding (`import * as vite from 'vite'`,
    /// `const vite = require('vite')`, `const vite = await import('vite')`,
    /// or `import vite = require('vite')`).
    Namespace,
}

fn is_vite_package(source: &str) -> bool {
    VITE_PACKAGES.contains(&source)
}

fn is_vite_config_api(name: &str) -> bool {
    VITE_CONFIG_API_NAMES.contains(&name)
}

/// Whether `file_name` ends with a JS/TS module extension valid for a Vite
/// config file (excluding TypeScript declaration files and extensionless names).
fn is_vite_config_extension(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    if file_name.ends_with(".d.ts")
        || file_name.ends_with(".d.mts")
        || file_name.ends_with(".d.cts")
    {
        return false;
    }
    file_name
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && VITE_CONFIG_EXTENSIONS.contains(&ext))
}

/// Extract the text of a static string literal or expression-free template literal.
pub(super) fn static_string_expr<'a>(expr: &'a Expression<'a>) -> Option<Cow<'a, str>> {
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

/// Normalize a relative `configFile` string literal to a root-relative `/...`
/// specifier matching `ssr_load_module.rs`.
///
/// Vite resolves relative `configFile` literals against `process.cwd()` (the
/// package or project root), not the script's directory. Rewriting to `/<path>`
/// causes `crates/graph/src/resolve/root_relative.rs` to probe
/// `[source_dir, nearest_package_dir_below_root, ctx.root]`.
///
/// Rejects empty paths, absolute paths, drive-letter or URL-scheme paths,
/// parent traversals (`..`), and non-JS/TS extensions.
fn vite_config_literal_specifier(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains(':') {
        return None;
    }
    let normalized = if raw.contains('\\') {
        Cow::Owned(raw.replace('\\', "/"))
    } else {
        Cow::Borrowed(raw)
    };
    if normalized.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in normalized.split('/') {
        match segment {
            "" | "." => {}
            ".." => return None,
            other => parts.push(other),
        }
    }
    let last = parts.last()?;
    if !is_vite_config_extension(last) {
        return None;
    }
    Some(format!("/{}", parts.join("/")))
}

/// Find the last `configFile` value property of an `InlineConfig` object literal.
fn config_file_option<'a, 'b>(obj: &'b ObjectExpression<'a>) -> Option<&'b Expression<'a>> {
    obj.properties.iter().rev().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(prop)
            if prop.kind == PropertyKind::Init
                && !prop.method
                && prop
                    .key
                    .static_name()
                    .is_some_and(|name| name == "configFile") =>
        {
            Some(&prop.value)
        }
        _ => None,
    })
}

/// Scoped programmatic API binding tracked with its lexical declaration depth
/// and enclosing `catch` depth so inner bindings inside a `catch (x)` block
/// are not shadowed by that outer catch parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) struct ScopedApiBinding<K> {
    pub(in crate::visitor) depth: usize,
    pub(in crate::visitor) catch_depth: usize,
    pub(in crate::visitor) kind: K,
}

/// Insert or update a scoped programmatic API binding at `depth` and `catch_depth`.
pub(super) fn insert_scoped_api_binding<K: Copy>(
    bindings: &mut FxHashMap<String, Vec<ScopedApiBinding<K>>>,
    name: String,
    depth: usize,
    catch_depth: usize,
    kind: K,
) {
    let entries = bindings.entry(name).or_default();
    if let Some(existing) = entries.last_mut().filter(|entry| entry.depth == depth) {
        existing.catch_depth = catch_depth;
        existing.kind = kind;
    } else {
        entries.push(ScopedApiBinding {
            depth,
            catch_depth,
            kind,
        });
    }
}

/// Resolve `name` to a programmatic API binding at the current lexical scope,
/// returning `None` when shadowed by a nearer declaration or catch binding.
pub(super) fn resolve_scoped_api_binding<K: Copy>(
    extractor: &ModuleInfoExtractor,
    bindings: &FxHashMap<String, Vec<ScopedApiBinding<K>>>,
    name: &str,
) -> Option<K> {
    if bindings.is_empty() || extractor.in_non_runtime_namespace() {
        return None;
    }
    let entries = bindings.get(name)?;
    let declaring_depth = extractor
        .nested_declaration_stack
        .iter()
        .rposition(|frame| frame.contains(name))
        .map_or(0, |index| index + 1);
    if declaring_depth == 0
        && extractor
            .scoped_direct_object_binding_roots
            .iter()
            .any(|roots| roots.contains(name))
    {
        return None;
    }
    let entry = entries
        .last()
        .filter(|entry| entry.depth == declaring_depth)?;
    if extractor.is_catch_param_name_since(entry.catch_depth, name) {
        return None;
    }
    Some(entry.kind)
}

/// Drop a tracked programmatic API binding at the declaring scope of `name`
/// when `name` is reassigned. An assignment to a shadowing `catch` parameter
/// leaves any outer binding intact.
pub(super) fn invalidate_scoped_api_binding<K>(
    extractor: &ModuleInfoExtractor,
    bindings: &mut FxHashMap<String, Vec<ScopedApiBinding<K>>>,
    name: &str,
) {
    if bindings.is_empty() {
        return;
    }
    let declaring_depth = extractor
        .nested_declaration_stack
        .iter()
        .rposition(|frame| frame.contains(name))
        .map_or(0, |index| index + 1);
    let Some(entries) = bindings.get_mut(name) else {
        return;
    };
    if entries.last().is_some_and(|entry| {
        entry.depth == declaring_depth
            && !extractor.is_catch_param_name_since(entry.catch_depth, name)
    }) {
        entries.pop();
    }
    if entries.is_empty() {
        bindings.remove(name);
    }
}

impl ModuleInfoExtractor {
    /// Pre-register top-level runtime ESM imports and `import x = require(...)`
    /// bindings from Vite packages before walking the program body, so hoisted
    /// ESM imports work regardless of declaration order.
    pub(in crate::visitor) fn record_program_vite_imports(&mut self, program: &Program<'_>) {
        self.const_specifiers.vite_api_bindings.clear();
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(decl) if !decl.import_kind.is_type() => {
                    let source = decl.source.value.text();
                    if !is_vite_package(&source) {
                        continue;
                    }
                    for specifier in decl.specifiers.iter().flatten() {
                        match specifier {
                            ImportDeclarationSpecifier::ImportSpecifier(named)
                                if !named.import_kind.is_type()
                                    && is_vite_config_api(&named.imported.name()) =>
                            {
                                self.insert_vite_binding(
                                    named.local.name.to_string(),
                                    0,
                                    ViteBindingKind::ApiFunction,
                                );
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                                self.insert_vite_binding(
                                    ns.local.name.to_string(),
                                    0,
                                    ViteBindingKind::Namespace,
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Statement::TSImportEqualsDeclaration(decl) => {
                    self.record_vite_import_equals(decl);
                }
                Statement::ExportDeclaration(export) => {
                    if let Declaration::TSImportEqualsDeclaration(decl) = &export.declaration {
                        self.record_vite_import_equals(decl);
                    }
                }
                _ => {}
            }
        }
    }

    fn record_vite_import_equals(&mut self, decl: &TSImportEqualsDeclaration<'_>) {
        if decl.import_kind.is_type() {
            return;
        }
        let TSModuleReference::ExternalModuleReference(reference) = &decl.module_reference else {
            return;
        };
        if is_vite_package(&reference.expression.value.text()) {
            self.insert_vite_binding(decl.id.name.to_string(), 0, ViteBindingKind::Namespace);
        }
    }

    /// Record a direct `require('vite')` declarator binding when the caller
    /// has already extracted the require source.
    pub(in crate::visitor) fn record_vite_require_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        source: &str,
    ) {
        if self.in_non_runtime_namespace() || !is_vite_package(source) {
            return;
        }
        let depth = self.nested_declaration_stack.len();
        self.record_vite_module_pattern(&declarator.id, depth);
    }

    /// Record awaited `import('vite')`, `require('vite').build`, wrapped
    /// `require('vite')`, or destructured Vite namespace bindings on a variable
    /// declarator (plain `require('vite')` is handled by
    /// [`Self::record_vite_require_binding`]).
    pub(in crate::visitor) fn record_vite_declarator_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if self.in_non_runtime_namespace() {
            return;
        }
        let inner = init.get_inner_expression();
        let depth = self.nested_declaration_stack.len();

        match inner {
            Expression::CallExpression(_) if !std::ptr::eq(inner, init) => {
                if let Some((_, source)) = self.try_extract_require(inner)
                    && is_vite_package(&source)
                {
                    self.record_vite_module_pattern(&declarator.id, depth);
                }
            }
            Expression::StaticMemberExpression(member)
                if is_vite_config_api(member.property.name.as_str()) =>
            {
                let is_vite_object = match member.object.get_inner_expression() {
                    Expression::Identifier(obj) => {
                        self.vite_api_binding(obj.name.as_str()) == Some(ViteBindingKind::Namespace)
                    }
                    other => self
                        .try_extract_require(other)
                        .is_some_and(|(_, source)| is_vite_package(&source)),
                };
                if is_vite_object && let BindingPattern::BindingIdentifier(id) = &declarator.id {
                    self.insert_vite_binding(
                        id.name.to_string(),
                        depth,
                        ViteBindingKind::ApiFunction,
                    );
                }
            }
            Expression::AwaitExpression(_) => {
                if let Some(import_expr) = extract_import_expression(inner)
                    && static_string_expr(&import_expr.source)
                        .is_some_and(|source| is_vite_package(&source))
                {
                    self.record_vite_module_pattern(&declarator.id, depth);
                }
            }
            Expression::Identifier(id)
                if !self.const_specifiers.vite_api_bindings.is_empty()
                    && self.vite_api_binding(id.name.as_str())
                        == Some(ViteBindingKind::Namespace) =>
            {
                self.record_vite_module_pattern(&declarator.id, depth);
            }
            _ => {}
        }
    }

    pub(super) fn in_non_runtime_namespace(&self) -> bool {
        self.namespace_depth > 0 || self.local_namespace_depth > 0 || self.ambient_module_depth > 0
    }

    fn record_vite_module_pattern(&mut self, pattern: &BindingPattern<'_>, depth: usize) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.insert_vite_binding(id.name.to_string(), depth, ViteBindingKind::Namespace);
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                for (local_name, source_name) in extract_object_pattern_bindings(obj_pat) {
                    if is_vite_config_api(&source_name) {
                        self.insert_vite_binding(local_name, depth, ViteBindingKind::ApiFunction);
                    }
                }
            }
            _ => {}
        }
    }

    fn insert_vite_binding(&mut self, name: String, depth: usize, kind: ViteBindingKind) {
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.vite_api_bindings,
            name,
            depth,
            catch_depth,
            kind,
        );
    }

    /// Resolve `name` to a Vite API binding at the current lexical scope,
    /// returning `None` when shadowed by a nearer declaration or catch binding.
    fn vite_api_binding(&self, name: &str) -> Option<ViteBindingKind> {
        resolve_scoped_api_binding(self, &self.const_specifiers.vite_api_bindings, name)
    }

    /// Whether `callee` invokes a Vite programmatic API function that accepts
    /// an `InlineConfig` as its first argument.
    fn is_vite_config_api_call(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(ident) => {
                self.vite_api_binding(ident.name.as_str()) == Some(ViteBindingKind::ApiFunction)
            }
            Expression::StaticMemberExpression(member) => {
                if !is_vite_config_api(member.property.name.as_str()) {
                    return false;
                }
                match member.object.get_inner_expression() {
                    Expression::Identifier(obj) => {
                        self.vite_api_binding(obj.name.as_str()) == Some(ViteBindingKind::Namespace)
                    }
                    other => self
                        .try_extract_require(other)
                        .is_some_and(|(_, source)| is_vite_package(&source)),
                }
            }
            _ => false,
        }
    }

    /// Resolve the `configFile` property expression into `(specifier, from_module_relative_path)`.
    fn resolve_vite_config_file_source(&self, expr: &Expression<'_>) -> Option<(String, bool)> {
        if let Some(path) = self.module_relative_path(expr) {
            let specifier = path.script_specifier()?;
            if is_vite_config_extension(&specifier) {
                return Some((specifier, true));
            }
            return None;
        }

        if let Some(raw) = static_string_expr(expr) {
            return vite_config_literal_specifier(&raw).map(|spec| (spec, false));
        }

        if let Expression::Identifier(ident) = expr.get_inner_expression()
            && let Some(raw) = self.const_specifier(ident.name.as_str())
        {
            return vite_config_literal_specifier(raw).map(|spec| (spec, false));
        }

        None
    }

    /// Record a speculative dynamic import crediting `default` when a Vite
    /// programmatic API call passes a static `configFile` path.
    pub(super) fn try_record_vite_config_file(&mut self, expr: &CallExpression<'_>) {
        if !self.is_vite_config_api_call(&expr.callee) {
            return;
        }
        let Some(first_arg) = expr.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let Expression::ObjectExpression(config_obj) = first_arg.get_inner_expression() else {
            return;
        };
        let Some(config_file_expr) = config_file_option(config_obj) else {
            return;
        };
        let Some((source, from_module_relative_path)) =
            self.resolve_vite_config_file_source(config_file_expr)
        else {
            return;
        };

        if from_module_relative_path {
            self.drop_path_reference(&source);
        }

        self.dynamic_imports.push(DynamicImportInfo {
            source,
            span: expr.span,
            destructured_names: vec!["default".to_string()],
            destructured_locals: Vec::new(),
            local_name: None,
            is_speculative: true,
            value_escapes: false,
        });
    }
}
