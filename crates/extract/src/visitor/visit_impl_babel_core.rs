//! Programmatic `@babel/core` API calls that load plugins and presets by name
//! via `{ plugins, presets, overrides, env }` (issue #6623).
//!
//! Recognizes calls to Babel transform, parse, and option-loading functions
//! gated on non-type-only imports or unshadowed requires from `@babel/core`.

use oxc_ast::ast::*;

use crate::babel::collect_babel_options_packages;
use crate::js_text::JsText;

use super::super::super::ModuleInfoExtractor;
use super::super::super::dynamic_import_shapes::extract_import_expression;
use super::super::extract_object_pattern_bindings;
use super::visit_vite_config::{
    insert_scoped_api_binding, invalidate_scoped_api_binding, resolve_scoped_api_binding,
    static_string_expr,
};

const BABEL_CORE_PACKAGE: &str = "@babel/core";

/// Argument position of the Babel options object for a `@babel/core` function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum BabelCoreOptionsArg {
    /// First argument (`loadOptions*`, `loadPartialConfig*`).
    First,
    /// Second argument (`transform*`, `transformFile*`, `parse*`).
    Second,
    /// Third argument (`transformFromAst*`, which always reads options from index 2).
    Third,
}

/// Provenance of a local binding imported from `@babel/core`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum BabelCoreBindingKind {
    /// A directly imported or destructured `@babel/core` API function.
    ApiFunction(BabelCoreOptionsArg),
    /// A namespace, default, or whole-module binding of `@babel/core`.
    Namespace,
}

fn is_awaited_babel_core_import(expr: &Expression<'_>) -> bool {
    extract_import_expression(expr).is_some_and(|import_expr| {
        static_string_expr(&import_expr.source).is_some_and(|source| source == BABEL_CORE_PACKAGE)
    })
}

fn babel_core_options_arg(name: &str) -> Option<BabelCoreOptionsArg> {
    match name {
        "loadOptions"
        | "loadOptionsSync"
        | "loadOptionsAsync"
        | "loadPartialConfig"
        | "loadPartialConfigSync"
        | "loadPartialConfigAsync" => Some(BabelCoreOptionsArg::First),
        "transform" | "transformSync" | "transformAsync" | "transformFile"
        | "transformFileSync" | "transformFileAsync" | "parse" | "parseSync" | "parseAsync" => {
            Some(BabelCoreOptionsArg::Second)
        }
        "transformFromAst" | "transformFromAstSync" | "transformFromAstAsync" => {
            Some(BabelCoreOptionsArg::Third)
        }
        _ => None,
    }
}

fn babel_options_object<'a, 'b>(
    arguments: &'b [Argument<'a>],
    position: BabelCoreOptionsArg,
) -> Option<&'b ObjectExpression<'a>> {
    let index = match position {
        BabelCoreOptionsArg::First => 0,
        BabelCoreOptionsArg::Second => 1,
        BabelCoreOptionsArg::Third => 2,
    };
    let expr = arguments
        .get(index)?
        .as_expression()?
        .get_inner_expression();
    match expr {
        Expression::ObjectExpression(obj) => Some(obj.as_ref()),
        _ => None,
    }
}

pub(super) fn collect_assignment_target_names<'a>(
    target: &'a AssignmentTarget<'a>,
    names: &mut Vec<&'a str>,
) {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(ident) => {
            names.push(ident.name.as_str());
        }
        AssignmentTarget::ArrayAssignmentTarget(arr) => {
            for elem in arr
                .elements
                .iter()
                .filter_map(ArrayAssignmentTargetElement::as_assignment_target_maybe_default)
            {
                collect_maybe_default_target_names(elem, names);
            }
            if let Some(rest) = &arr.rest {
                collect_assignment_target_names(&rest.target, names);
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(obj) => {
            for prop in &obj.properties {
                match prop {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(prop) => {
                        names.push(prop.binding.name.as_str());
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(prop) => {
                        collect_maybe_default_target_names(&prop.binding, names);
                    }
                }
            }
            if let Some(rest) = &obj.rest {
                collect_assignment_target_names(&rest.target, names);
            }
        }
        _ => {}
    }
}

fn collect_maybe_default_target_names<'a>(
    target: &'a AssignmentTargetMaybeDefault<'a>,
    names: &mut Vec<&'a str>,
) {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(with_default) => {
            collect_assignment_target_names(&with_default.binding, names);
        }
        other => {
            if let Some(inner) = other.as_assignment_target() {
                collect_assignment_target_names(inner, names);
            }
        }
    }
}

impl ModuleInfoExtractor {
    /// Pre-register top-level runtime ESM imports, `import x = require(...)`,
    /// and immutable module-scope `const` CommonJS requires from `@babel/core`
    /// before walking the program body so hoisted imports and deferred function
    /// bodies resolve them regardless of declaration order.
    pub(in crate::visitor) fn record_program_babel_core_imports(&mut self, program: &Program<'_>) {
        self.const_specifiers.babel_core_bindings.clear();
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(decl) if !decl.import_kind.is_type() => {
                    self.record_babel_core_import_declaration(decl);
                }
                Statement::TSImportEqualsDeclaration(decl) => {
                    self.record_babel_core_import_equals(decl);
                }
                Statement::VariableDeclaration(decl)
                    if decl.kind == VariableDeclarationKind::Const =>
                {
                    self.record_module_const_babel_core_declaration(decl);
                }
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::TSImportEqualsDeclaration(decl) => {
                        self.record_babel_core_import_equals(decl);
                    }
                    Declaration::VariableDeclaration(decl)
                        if decl.kind == VariableDeclarationKind::Const =>
                    {
                        self.record_module_const_babel_core_declaration(decl);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn record_babel_core_import_declaration(&mut self, decl: &ImportDeclaration<'_>) {
        if decl.source.value.text() != BABEL_CORE_PACKAGE {
            return;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type() =>
                {
                    let imported = named.imported.name();
                    let kind = if imported == "default" {
                        Some(BabelCoreBindingKind::Namespace)
                    } else {
                        babel_core_options_arg(imported.as_str())
                            .map(BabelCoreBindingKind::ApiFunction)
                    };
                    if let Some(kind) = kind {
                        self.insert_babel_core_binding(named.local.name.to_string(), 0, kind);
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                    self.insert_babel_core_binding(
                        ns.local.name.to_string(),
                        0,
                        BabelCoreBindingKind::Namespace,
                    );
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default_spec) => {
                    self.insert_babel_core_binding(
                        default_spec.local.name.to_string(),
                        0,
                        BabelCoreBindingKind::Namespace,
                    );
                }
                ImportDeclarationSpecifier::ImportSpecifier(_) => {}
            }
        }
    }

    fn record_module_const_babel_core_declaration(&mut self, decl: &VariableDeclaration<'_>) {
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            if self.is_babel_core_require_expr(init) {
                self.record_babel_core_module_pattern(&declarator.id, 0);
            } else {
                self.record_babel_core_declarator_binding(declarator, init);
            }
        }
    }

    fn record_babel_core_import_equals(&mut self, decl: &TSImportEqualsDeclaration<'_>) {
        if decl.import_kind.is_type() {
            return;
        }
        let TSModuleReference::ExternalModuleReference(reference) = &decl.module_reference else {
            return;
        };
        if reference.expression.value.text() == BABEL_CORE_PACKAGE {
            self.insert_babel_core_binding(
                decl.id.name.to_string(),
                0,
                BabelCoreBindingKind::Namespace,
            );
        }
    }

    /// Record a direct `require('@babel/core')` declarator binding when the
    /// `require` callee is not shadowed by a parameter, catch binding, or
    /// non-`createRequire` local declaration.
    pub(in crate::visitor) fn record_babel_core_require_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        call: &CallExpression<'_>,
        source: &str,
    ) {
        if self.in_non_runtime_namespace()
            || source != BABEL_CORE_PACKAGE
            || !self.is_unshadowed_module_require_callee(&call.callee)
        {
            return;
        }
        let depth = self.nested_declaration_stack.len();
        self.record_babel_core_module_pattern(&declarator.id, depth);
    }

    /// Record awaited `import('@babel/core')`, member requires, wrapped
    /// requires, or destructured namespace bindings on a variable declarator.
    pub(in crate::visitor) fn record_babel_core_declarator_binding(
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
                if self.is_babel_core_require_expr(inner) {
                    self.record_babel_core_module_pattern(&declarator.id, depth);
                }
            }
            Expression::StaticMemberExpression(member) => {
                let Some(arg) = babel_core_options_arg(member.property.name.as_str()) else {
                    return;
                };
                if self.is_babel_core_namespace_expr(&member.object)
                    && let BindingPattern::BindingIdentifier(id) = &declarator.id
                {
                    self.insert_babel_core_binding(
                        id.name.to_string(),
                        depth,
                        BabelCoreBindingKind::ApiFunction(arg),
                    );
                }
            }
            Expression::AwaitExpression(_) => {
                if is_awaited_babel_core_import(inner) {
                    self.record_babel_core_module_pattern(&declarator.id, depth);
                }
            }
            Expression::Identifier(id)
                if self.babel_core_binding(id.name.as_str())
                    == Some(BabelCoreBindingKind::Namespace) =>
            {
                self.record_babel_core_module_pattern(&declarator.id, depth);
            }
            _ => {}
        }
    }

    /// Invalidate any tracked `@babel/core` binding that an assignment writes.
    pub(in crate::visitor) fn invalidate_babel_core_assignment(
        &mut self,
        target: &AssignmentTarget<'_>,
    ) {
        if self.const_specifiers.babel_core_bindings.is_empty() {
            return;
        }
        let mut names = Vec::new();
        collect_assignment_target_names(target, &mut names);
        let mut bindings = std::mem::take(&mut self.const_specifiers.babel_core_bindings);
        for name in names {
            invalidate_scoped_api_binding(self, &mut bindings, name);
        }
        self.const_specifiers.babel_core_bindings = bindings;
    }

    fn insert_babel_core_binding(
        &mut self,
        name: String,
        depth: usize,
        kind: BabelCoreBindingKind,
    ) {
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.babel_core_bindings,
            name,
            depth,
            catch_depth,
            kind,
        );
    }

    fn record_babel_core_module_pattern(&mut self, pattern: &BindingPattern<'_>, depth: usize) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.insert_babel_core_binding(
                    id.name.to_string(),
                    depth,
                    BabelCoreBindingKind::Namespace,
                );
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                for (local_name, source_name) in extract_object_pattern_bindings(obj_pat) {
                    if let Some(arg) = babel_core_options_arg(&source_name) {
                        self.insert_babel_core_binding(
                            local_name,
                            depth,
                            BabelCoreBindingKind::ApiFunction(arg),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn babel_core_binding(&self, name: &str) -> Option<BabelCoreBindingKind> {
        resolve_scoped_api_binding(self, &self.const_specifiers.babel_core_bindings, name)
    }

    fn is_babel_core_require_expr(&self, expr: &Expression<'_>) -> bool {
        self.try_extract_require(expr)
            .is_some_and(|(call, source)| {
                source == BABEL_CORE_PACKAGE
                    && self.is_unshadowed_module_require_callee(&call.callee)
            })
    }

    fn is_babel_core_namespace_expr(&self, expr: &Expression<'_>) -> bool {
        let inner = expr.get_inner_expression();
        match inner {
            Expression::Identifier(obj) => {
                self.babel_core_binding(obj.name.as_str()) == Some(BabelCoreBindingKind::Namespace)
            }
            Expression::AwaitExpression(_) => is_awaited_babel_core_import(inner),
            other => self.is_babel_core_require_expr(other),
        }
    }

    fn babel_core_call_options_arg(&self, callee: &Expression<'_>) -> Option<BabelCoreOptionsArg> {
        match callee.get_inner_expression() {
            Expression::Identifier(ident) => match self.babel_core_binding(ident.name.as_str())? {
                BabelCoreBindingKind::ApiFunction(arg) => Some(arg),
                BabelCoreBindingKind::Namespace => None,
            },
            Expression::StaticMemberExpression(member) => {
                let arg = babel_core_options_arg(member.property.name.as_str())?;
                self.is_babel_core_namespace_expr(&member.object)
                    .then_some(arg)
            }
            _ => None,
        }
    }

    /// Record package references for Babel plugins and presets named in a
    /// programmatic `@babel/core` call.
    pub(super) fn try_record_babel_core_plugins(&mut self, expr: &CallExpression<'_>) {
        let Some(options_arg) = self.babel_core_call_options_arg(&expr.callee) else {
            return;
        };
        let Some(options_obj) = babel_options_object(&expr.arguments, options_arg) else {
            return;
        };
        let packages = collect_babel_options_packages(options_obj);
        self.push_package_path_references(packages);
    }
}
