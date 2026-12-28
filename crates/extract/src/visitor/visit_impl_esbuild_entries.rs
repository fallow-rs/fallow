//! Programmatic `esbuild` API calls that bundle files passed in `entryPoints`
//! (`build`, `buildSync`, `context`) (issue #6642).
//!
//! Recognizes first-argument `BuildOptions` calls gated on non-type-only
//! imports or unshadowed requires from `esbuild`. Relative string literals
//! resolve against `absWorkingDir` when known, or against the working
//! directory (rewritten to root-relative `/<path>` so
//! `crates/graph/src/resolve/root_relative.rs` probes
//! `[source_dir, nearest_package_dir_below_root, ctx.root]`).

use std::borrow::Cow;

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashSet;

use fallow_types::extract::ImportLoadKind;

use crate::DynamicImportInfo;
use crate::js_text::JsText;

use super::super::super::ModuleInfoExtractor;
use super::super::super::declarations::ModuleRelativePath;
use super::super::super::dynamic_import_shapes::extract_import_expression;
use super::super::extract_object_pattern_bindings;
use super::visit_babel_core::collect_assignment_target_names;
use super::visit_vite_config::{
    insert_scoped_api_binding, invalidate_scoped_api_binding, resolve_scoped_api_binding,
    static_string_expr,
};

const ESBUILD_PACKAGE: &str = "esbuild";

/// `esbuild` API functions that accept a `BuildOptions` object with
/// `entryPoints` as their first argument.
const ESBUILD_BUILD_API_NAMES: &[&str] = &["build", "buildSync", "context"];

/// Maximum nesting depth when traversing option spreads, conditionals, or
/// entry-point collections.
const MAX_ENTRY_WALK_DEPTH: usize = 8;

/// Provenance of a local binding imported from `esbuild`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum EsbuildBindingKind {
    /// A directly imported or destructured `esbuild` build API (`build`,
    /// `buildSync`, or `context`).
    ApiFunction,
    /// A namespace, default, or whole-module binding of `esbuild`.
    Namespace,
}

enum AbsWorkingDir {
    /// No `absWorkingDir` option, or `process.cwd()`.
    Default,
    /// `absWorkingDir` resolved to a path relative to the current module.
    ModuleRelative(ModuleRelativePath),
    /// `absWorkingDir` is set to an unknown/dynamic directory.
    Dynamic,
}

struct ExtractedEntryPoint {
    source: String,
    span: Span,
    from_module_relative_path: bool,
}

struct MapWalkCtx<'a> {
    working_dir: &'a AbsWorkingDir,
    overridden_keys: FxHashSet<String>,
    out_rev: Vec<ExtractedEntryPoint>,
}

fn is_esbuild_build_api(name: &str) -> bool {
    ESBUILD_BUILD_API_NAMES.contains(&name)
}

fn is_awaited_esbuild_import(expr: &Expression<'_>) -> bool {
    extract_import_expression(expr).is_some_and(|import_expr| {
        static_string_expr(&import_expr.source).is_some_and(|source| source == ESBUILD_PACKAGE)
    })
}

fn is_process_cwd_call(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return false;
    };
    if !call.arguments.is_empty() {
        return false;
    }
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return false;
    };
    member.property.name == "cwd"
        && matches!(
            member.object.get_inner_expression(),
            Expression::Identifier(id) if id.name == "process"
        )
}

fn is_declaration_file(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    file_name.ends_with(".d.ts") || file_name.ends_with(".d.mts") || file_name.ends_with(".d.cts")
}

/// Find the effective value expression for `key` on `obj`, respecting later
/// property overrides and bounded inline object spreads.
pub(super) fn object_option_expr<'a, 'b>(
    obj: &'b ObjectExpression<'a>,
    key: &str,
    depth: usize,
) -> Option<&'b Expression<'a>> {
    if depth >= MAX_ENTRY_WALK_DEPTH {
        return None;
    }
    for prop in obj.properties.iter().rev() {
        match prop {
            ObjectPropertyKind::ObjectProperty(prop)
                if prop.key.static_name().is_some_and(|name| name == key) =>
            {
                return Some(&prop.value);
            }
            ObjectPropertyKind::SpreadProperty(spread) => {
                if let Expression::ObjectExpression(spread_obj) =
                    spread.argument.get_inner_expression()
                    && let Some(value) = object_option_expr(spread_obj, key, depth + 1)
                {
                    return Some(value);
                }
            }
            ObjectPropertyKind::MethodProperty(prop)
                if prop.key.static_name().is_some_and(|name| name == key) =>
            {
                return None;
            }
            ObjectPropertyKind::ObjectProperty(_) | ObjectPropertyKind::MethodProperty(_) => {}
        }
    }
    None
}

/// Unwrap `.filter(Boolean)` on an array expression when present.
fn unwrap_filter_boolean<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    let inner = expr.get_inner_expression();
    if let Expression::CallExpression(call) = inner
        && call.arguments.len() == 1
        && let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression()
        && member.property.name == "filter"
        && call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(
                |arg| matches!(arg.get_inner_expression(), Expression::Identifier(id) if id.name == "Boolean"),
            )
    {
        return member.object.get_inner_expression();
    }
    inner
}

/// Normalize a relative `entryPoints` string literal against `working_dir`.
///
/// Rejects empty strings, absolute paths, drive letters or URL schemes, glob
/// wildcards (`*`, `?`), directory trailing slashes, TypeScript declaration
/// files, and parent escapes above the working directory when resolving
/// against `process.cwd()`.
fn normalize_esbuild_entry_specifier(raw: &str, working_dir: &AbsWorkingDir) -> Option<String> {
    if raw.is_empty() || raw.contains(':') || raw.contains('*') || raw.contains('?') {
        return None;
    }
    let normalized = if raw.contains('\\') {
        Cow::Owned(raw.replace('\\', "/"))
    } else {
        Cow::Borrowed(raw)
    };
    if normalized.starts_with('/') || normalized.ends_with('/') {
        return None;
    }
    if is_declaration_file(&normalized) {
        return None;
    }

    match working_dir {
        AbsWorkingDir::Default => {
            let mut parts = Vec::new();
            for segment in normalized.split('/') {
                match segment {
                    "" | "." => {}
                    ".." => {
                        parts.pop()?;
                    }
                    other => parts.push(other),
                }
            }
            if parts.is_empty() {
                return None;
            }
            Some(format!("/{}", parts.join("/")))
        }
        AbsWorkingDir::ModuleRelative(base) => {
            let mut path = base.clone();
            if !path.push(&normalized) {
                return None;
            }
            path.relative_file_specifier()
        }
        AbsWorkingDir::Dynamic => None,
    }
}

impl ModuleInfoExtractor {
    /// Pre-register top-level runtime ESM imports, `import x = require(...)`,
    /// and module-scope `const` CommonJS requires from `esbuild` before
    /// walking the program body so hoisted imports and deferred function
    /// bodies resolve them regardless of declaration order.
    pub(in crate::visitor) fn record_program_esbuild_imports(&mut self, program: &Program<'_>) {
        self.const_specifiers.esbuild_bindings.clear();
        let require_shadowed = self.program_shadows_module_require(program);
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(decl) if !decl.import_kind.is_type() => {
                    self.record_esbuild_import_declaration(decl);
                }
                Statement::TSImportEqualsDeclaration(decl) => {
                    self.record_esbuild_import_equals(decl);
                }
                Statement::VariableDeclaration(decl)
                    if decl.kind == VariableDeclarationKind::Const =>
                {
                    self.record_module_const_esbuild_declaration(decl, require_shadowed);
                }
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::TSImportEqualsDeclaration(decl) => {
                        self.record_esbuild_import_equals(decl);
                    }
                    Declaration::VariableDeclaration(decl)
                        if decl.kind == VariableDeclarationKind::Const =>
                    {
                        self.record_module_const_esbuild_declaration(decl, require_shadowed);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn record_esbuild_import_declaration(&mut self, decl: &ImportDeclaration<'_>) {
        if decl.source.value.text() != ESBUILD_PACKAGE {
            return;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type() =>
                {
                    let imported = named.imported.name();
                    let kind = if imported == "default" {
                        Some(EsbuildBindingKind::Namespace)
                    } else if is_esbuild_build_api(imported.as_str()) {
                        Some(EsbuildBindingKind::ApiFunction)
                    } else {
                        None
                    };
                    if let Some(kind) = kind {
                        self.insert_esbuild_binding(named.local.name.to_string(), 0, kind);
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                    self.insert_esbuild_binding(
                        ns.local.name.to_string(),
                        0,
                        EsbuildBindingKind::Namespace,
                    );
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default_spec) => {
                    self.insert_esbuild_binding(
                        default_spec.local.name.to_string(),
                        0,
                        EsbuildBindingKind::Namespace,
                    );
                }
                ImportDeclarationSpecifier::ImportSpecifier(_) => {}
            }
        }
    }

    fn record_module_const_esbuild_declaration(
        &mut self,
        decl: &VariableDeclaration<'_>,
        require_shadowed: bool,
    ) {
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            if self.is_esbuild_require_expr_with_shadow(init, require_shadowed) {
                self.record_esbuild_module_pattern(&declarator.id, 0);
            } else {
                self.record_esbuild_declarator_binding_with_shadow(
                    declarator,
                    init,
                    require_shadowed,
                );
            }
        }
    }

    fn record_esbuild_import_equals(&mut self, decl: &TSImportEqualsDeclaration<'_>) {
        if decl.import_kind.is_type() {
            return;
        }
        let TSModuleReference::ExternalModuleReference(reference) = &decl.module_reference else {
            return;
        };
        if reference.expression.value.text() == ESBUILD_PACKAGE {
            self.insert_esbuild_binding(decl.id.name.to_string(), 0, EsbuildBindingKind::Namespace);
        }
    }

    /// Record a direct `require('esbuild')` declarator binding when the
    /// `require` callee is not shadowed by a parameter, catch binding, or
    /// non-`createRequire` local declaration.
    pub(in crate::visitor) fn record_esbuild_require_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        call: &CallExpression<'_>,
        source: &str,
    ) {
        if self.in_non_runtime_namespace()
            || source != ESBUILD_PACKAGE
            || !self.is_unshadowed_module_require_callee(&call.callee)
        {
            return;
        }
        let depth = self.nested_declaration_stack.len();
        self.record_esbuild_module_pattern(&declarator.id, depth);
    }

    /// Record awaited `import('esbuild')`, member requires, wrapped requires,
    /// or destructured `esbuild` namespace bindings on a variable declarator.
    pub(in crate::visitor) fn record_esbuild_declarator_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        self.record_esbuild_declarator_binding_with_shadow(declarator, init, false);
    }

    fn record_esbuild_declarator_binding_with_shadow(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
        require_shadowed: bool,
    ) {
        if self.in_non_runtime_namespace() {
            return;
        }
        let inner = init.get_inner_expression();
        let depth = self.nested_declaration_stack.len();

        match inner {
            Expression::CallExpression(_) if !std::ptr::eq(inner, init) => {
                if self.is_esbuild_require_expr_with_shadow(inner, require_shadowed) {
                    self.record_esbuild_module_pattern(&declarator.id, depth);
                }
            }
            Expression::StaticMemberExpression(member)
                if is_esbuild_build_api(member.property.name.as_str()) =>
            {
                if self.is_esbuild_namespace_expr_with_shadow(&member.object, require_shadowed)
                    && let BindingPattern::BindingIdentifier(id) = &declarator.id
                {
                    self.insert_esbuild_binding(
                        id.name.to_string(),
                        depth,
                        EsbuildBindingKind::ApiFunction,
                    );
                }
            }
            Expression::AwaitExpression(_) => {
                if is_awaited_esbuild_import(inner) {
                    self.record_esbuild_module_pattern(&declarator.id, depth);
                }
            }
            Expression::Identifier(id)
                if self.esbuild_binding(id.name.as_str())
                    == Some(EsbuildBindingKind::Namespace) =>
            {
                self.record_esbuild_module_pattern(&declarator.id, depth);
            }
            _ => {}
        }
    }

    /// Invalidate any tracked `esbuild` binding that an assignment writes.
    pub(in crate::visitor) fn invalidate_esbuild_assignment(
        &mut self,
        target: &AssignmentTarget<'_>,
    ) {
        if self.const_specifiers.esbuild_bindings.is_empty() {
            return;
        }
        let mut names = Vec::new();
        collect_assignment_target_names(target, &mut names);
        let mut bindings = std::mem::take(&mut self.const_specifiers.esbuild_bindings);
        for name in names {
            invalidate_scoped_api_binding(self, &mut bindings, name);
        }
        self.const_specifiers.esbuild_bindings = bindings;
    }

    fn insert_esbuild_binding(&mut self, name: String, depth: usize, kind: EsbuildBindingKind) {
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.esbuild_bindings,
            name,
            depth,
            catch_depth,
            kind,
        );
    }

    fn record_esbuild_module_pattern(&mut self, pattern: &BindingPattern<'_>, depth: usize) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.insert_esbuild_binding(
                    id.name.to_string(),
                    depth,
                    EsbuildBindingKind::Namespace,
                );
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                for (local_name, source_name) in extract_object_pattern_bindings(obj_pat) {
                    if is_esbuild_build_api(&source_name) {
                        self.insert_esbuild_binding(
                            local_name,
                            depth,
                            EsbuildBindingKind::ApiFunction,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn esbuild_binding(&self, name: &str) -> Option<EsbuildBindingKind> {
        resolve_scoped_api_binding(self, &self.const_specifiers.esbuild_bindings, name)
    }

    fn is_esbuild_require_expr_with_shadow(
        &self,
        expr: &Expression<'_>,
        require_shadowed: bool,
    ) -> bool {
        self.try_extract_require(expr)
            .is_some_and(|(call, source)| {
                source == ESBUILD_PACKAGE
                    && (self.is_this_file_require(&call.callee)
                        || (!require_shadowed
                            && self.is_unshadowed_module_require_callee(&call.callee)))
            })
    }

    fn is_esbuild_namespace_expr_with_shadow(
        &self,
        expr: &Expression<'_>,
        require_shadowed: bool,
    ) -> bool {
        let inner = expr.get_inner_expression();
        match inner {
            Expression::Identifier(obj) => {
                self.esbuild_binding(obj.name.as_str()) == Some(EsbuildBindingKind::Namespace)
            }
            Expression::AwaitExpression(_) => is_awaited_esbuild_import(inner),
            other => self.is_esbuild_require_expr_with_shadow(other, require_shadowed),
        }
    }

    fn is_esbuild_build_api_call(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(ident) => {
                self.esbuild_binding(ident.name.as_str()) == Some(EsbuildBindingKind::ApiFunction)
            }
            Expression::StaticMemberExpression(member) => {
                is_esbuild_build_api(member.property.name.as_str())
                    && self.is_esbuild_namespace_expr_with_shadow(&member.object, false)
            }
            _ => false,
        }
    }

    fn resolve_esbuild_working_dir(&self, options_obj: &ObjectExpression<'_>) -> AbsWorkingDir {
        let Some(cwd_expr) = object_option_expr(options_obj, "absWorkingDir", 0) else {
            return AbsWorkingDir::Default;
        };
        if is_process_cwd_call(cwd_expr) {
            return AbsWorkingDir::Default;
        }
        if let Some(path) = self.module_relative_path(cwd_expr) {
            return AbsWorkingDir::ModuleRelative(path);
        }
        AbsWorkingDir::Dynamic
    }

    fn collect_esbuild_entry_points(
        &self,
        expr: &Expression<'_>,
        working_dir: &AbsWorkingDir,
        depth: usize,
        out: &mut Vec<ExtractedEntryPoint>,
    ) {
        if depth >= MAX_ENTRY_WALK_DEPTH {
            return;
        }
        match unwrap_filter_boolean(expr) {
            Expression::ArrayExpression(arr) => {
                self.collect_esbuild_array_entries(arr, working_dir, depth + 1, out);
            }
            Expression::ObjectExpression(map_obj) => {
                let mut ctx = MapWalkCtx {
                    working_dir,
                    overridden_keys: FxHashSet::default(),
                    out_rev: Vec::new(),
                };
                self.collect_esbuild_map_entries(map_obj, &mut ctx, None, depth + 1);
                ctx.out_rev.reverse();
                out.extend(ctx.out_rev);
            }
            Expression::ConditionalExpression(cond) => {
                self.collect_esbuild_entry_points(&cond.consequent, working_dir, depth + 1, out);
                self.collect_esbuild_entry_points(&cond.alternate, working_dir, depth + 1, out);
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.collect_esbuild_entry_points(&logical.left, working_dir, depth + 1, out);
                }
                self.collect_esbuild_entry_points(&logical.right, working_dir, depth + 1, out);
            }
            _ => {}
        }
    }

    fn collect_esbuild_array_entries(
        &self,
        arr: &ArrayExpression<'_>,
        working_dir: &AbsWorkingDir,
        depth: usize,
        out: &mut Vec<ExtractedEntryPoint>,
    ) {
        for element in &arr.elements {
            match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    self.collect_esbuild_entry_points(&spread.argument, working_dir, depth, out);
                }
                ArrayExpressionElement::Elision(_) => {}
                other => {
                    if let Some(expr) = other.as_expression() {
                        self.collect_esbuild_array_item(expr, working_dir, depth, out);
                    }
                }
            }
        }
    }

    fn collect_esbuild_array_item(
        &self,
        expr: &Expression<'_>,
        working_dir: &AbsWorkingDir,
        depth: usize,
        out: &mut Vec<ExtractedEntryPoint>,
    ) {
        if depth >= MAX_ENTRY_WALK_DEPTH {
            return;
        }
        let inner = expr.get_inner_expression();
        match inner {
            Expression::ObjectExpression(entry_obj) => {
                if let Some(in_expr) = object_option_expr(entry_obj, "in", 0) {
                    self.collect_esbuild_single_entry(in_expr, working_dir, depth + 1, out);
                }
            }
            Expression::ConditionalExpression(cond) => {
                self.collect_esbuild_array_item(&cond.consequent, working_dir, depth + 1, out);
                self.collect_esbuild_array_item(&cond.alternate, working_dir, depth + 1, out);
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.collect_esbuild_array_item(&logical.left, working_dir, depth + 1, out);
                }
                self.collect_esbuild_array_item(&logical.right, working_dir, depth + 1, out);
            }
            other => self.collect_esbuild_single_entry(other, working_dir, depth, out),
        }
    }

    /// Collect entries from a `Record<string, string>` object map in reverse
    /// property order so later duplicate keys and definite spread overrides
    /// win. The caller reverses the collected slice to restore source order.
    fn collect_esbuild_map_entries(
        &self,
        map_obj: &ObjectExpression<'_>,
        ctx: &mut MapWalkCtx<'_>,
        mut added_keys: Option<&mut Vec<String>>,
        depth: usize,
    ) {
        if depth >= MAX_ENTRY_WALK_DEPTH {
            return;
        }
        for prop in map_obj.properties.iter().rev() {
            match prop {
                ObjectPropertyKind::ObjectProperty(prop) => {
                    if let Some(key) = prop.key.static_name() {
                        let key_str = key.text().into_owned();
                        if !ctx.overridden_keys.insert(key_str.clone()) {
                            continue;
                        }
                        if let Some(added) = added_keys.as_deref_mut() {
                            added.push(key_str);
                        }
                    }
                    let mut prop_entries = Vec::new();
                    self.collect_esbuild_single_entry(
                        &prop.value,
                        ctx.working_dir,
                        depth + 1,
                        &mut prop_entries,
                    );
                    prop_entries.reverse();
                    ctx.out_rev.extend(prop_entries);
                }
                ObjectPropertyKind::MethodProperty(prop) => {
                    if let Some(key) = prop.key.static_name() {
                        let key_str = key.text().into_owned();
                        if ctx.overridden_keys.insert(key_str.clone())
                            && let Some(added) = added_keys.as_deref_mut()
                        {
                            added.push(key_str);
                        }
                    }
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    self.collect_esbuild_map_spread(
                        &spread.argument,
                        ctx,
                        added_keys.as_deref_mut(),
                        depth + 1,
                    );
                }
            }
        }
    }

    fn collect_esbuild_map_spread(
        &self,
        expr: &Expression<'_>,
        ctx: &mut MapWalkCtx<'_>,
        added_keys: Option<&mut Vec<String>>,
        depth: usize,
    ) {
        if depth >= MAX_ENTRY_WALK_DEPTH {
            return;
        }
        match expr.get_inner_expression() {
            Expression::ObjectExpression(spread_obj) => {
                self.collect_esbuild_map_entries(spread_obj, ctx, added_keys, depth + 1);
            }
            Expression::ConditionalExpression(cond) => {
                self.collect_esbuild_map_two_branches(
                    &cond.alternate,
                    &cond.consequent,
                    ctx,
                    added_keys,
                    depth + 1,
                );
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator == LogicalOperator::And {
                    let mut branch_added = Vec::new();
                    self.collect_esbuild_map_spread(
                        &logical.right,
                        ctx,
                        Some(&mut branch_added),
                        depth + 1,
                    );
                    for key in branch_added {
                        ctx.overridden_keys.remove(&key);
                    }
                } else {
                    self.collect_esbuild_map_two_branches(
                        &logical.right,
                        &logical.left,
                        ctx,
                        added_keys,
                        depth + 1,
                    );
                }
            }
            _ => {}
        }
    }

    /// Walk two mutually exclusive spread branches (e.g. `cond ? a : b` or
    /// `a || b`) without cloning `overridden_keys`. Only keys definitely set
    /// by both branches remain in `overridden_keys` for earlier properties.
    fn collect_esbuild_map_two_branches(
        &self,
        first_rev: &Expression<'_>,
        second_rev: &Expression<'_>,
        ctx: &mut MapWalkCtx<'_>,
        mut added_keys: Option<&mut Vec<String>>,
        depth: usize,
    ) {
        let mut first_added = Vec::new();
        self.collect_esbuild_map_spread(first_rev, ctx, Some(&mut first_added), depth);
        for key in &first_added {
            ctx.overridden_keys.remove(key);
        }

        let mut second_added = Vec::new();
        self.collect_esbuild_map_spread(second_rev, ctx, Some(&mut second_added), depth);
        for key in &second_added {
            ctx.overridden_keys.remove(key);
        }

        if first_added.is_empty() || second_added.is_empty() {
            return;
        }
        let first_set: FxHashSet<&str> = first_added.iter().map(String::as_str).collect();
        for key in second_added {
            if first_set.contains(key.as_str())
                && ctx.overridden_keys.insert(key.clone())
                && let Some(added) = added_keys.as_deref_mut()
            {
                added.push(key);
            }
        }
    }

    fn collect_esbuild_single_entry(
        &self,
        expr: &Expression<'_>,
        working_dir: &AbsWorkingDir,
        depth: usize,
        out: &mut Vec<ExtractedEntryPoint>,
    ) {
        if depth >= MAX_ENTRY_WALK_DEPTH {
            return;
        }
        let inner = expr.get_inner_expression();
        match inner {
            Expression::ConditionalExpression(cond) => {
                self.collect_esbuild_single_entry(&cond.consequent, working_dir, depth + 1, out);
                self.collect_esbuild_single_entry(&cond.alternate, working_dir, depth + 1, out);
                return;
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.collect_esbuild_single_entry(&logical.left, working_dir, depth + 1, out);
                }
                self.collect_esbuild_single_entry(&logical.right, working_dir, depth + 1, out);
                return;
            }
            _ => {}
        }

        if let Some(path) = self.module_relative_path(inner) {
            if let Some(source) = path.relative_file_specifier() {
                out.push(ExtractedEntryPoint {
                    source,
                    span: inner.span(),
                    from_module_relative_path: true,
                });
            }
            return;
        }

        let raw = static_string_expr(inner).or_else(|| {
            if let Expression::Identifier(ident) = inner {
                self.const_specifier(ident.name.as_str()).map(Cow::Borrowed)
            } else {
                None
            }
        });
        if let Some(raw) = raw
            && let Some(source) = normalize_esbuild_entry_specifier(&raw, working_dir)
        {
            out.push(ExtractedEntryPoint {
                source,
                span: inner.span(),
                from_module_relative_path: false,
            });
        }
    }

    /// Record speculative path references crediting bundle value exports for
    /// static `entryPoints` passed to `esbuild` `build`, `buildSync`, or
    /// `context`.
    pub(super) fn try_record_esbuild_entry_points(&mut self, expr: &CallExpression<'_>) {
        if !self.is_esbuild_build_api_call(&expr.callee) {
            return;
        }
        let Some(first_arg) = expr.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let Expression::ObjectExpression(options_obj) = first_arg.get_inner_expression() else {
            return;
        };
        let Some(entry_points_expr) = object_option_expr(options_obj, "entryPoints", 0) else {
            return;
        };
        let working_dir = self.resolve_esbuild_working_dir(options_obj);
        let mut entries = Vec::new();
        self.collect_esbuild_entry_points(entry_points_expr, &working_dir, 0, &mut entries);

        let mut seen_sources = FxHashSet::default();
        let mut unique_entries = Vec::with_capacity(entries.len());
        let mut drop_sources = FxHashSet::default();
        for entry in entries {
            if !seen_sources.insert(entry.source.clone()) {
                continue;
            }
            if entry.from_module_relative_path {
                drop_sources.insert(entry.source.clone());
            }
            unique_entries.push(entry);
        }
        self.drop_path_references(&drop_sources);

        for entry in unique_entries {
            self.dynamic_imports.push(DynamicImportInfo {
                source: entry.source,
                span: entry.span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative: true,
                value_escapes: true,
            });
            self.mark_import_load_kind(entry.span, ImportLoadKind::PathReference);
        }
    }
}
