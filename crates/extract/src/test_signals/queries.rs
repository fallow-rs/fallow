//! Testing Library throwing query detection for `low-signal-test` (issue #6396).

use crate::JsText;
use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, BindingPattern, CallExpression, Expression,
    FormalParameters, ImportDeclarationSpecifier, Program, Statement, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;

use super::{TestOrSuiteKind, classify_call_kind, last_callee_name};

/// File-level Testing Library imports used to resolve throwing query calls.
#[derive(Default)]
pub(super) struct TestingLibraryImports {
    /// Local names bound by `import * as rtl from '@testing-library/...'`.
    namespaces: FxHashSet<String>,
    /// Local names imported as `screen` (including aliases).
    screen_bindings: FxHashSet<String>,
    /// Local names imported as `within` (including aliases).
    within_bindings: FxHashSet<String>,
    /// Local names imported as a render helper from `@testing-library/*`.
    render_bindings: FxHashSet<String>,
    /// Local names imported directly as a standard throwing query from `@testing-library/*`.
    throwing_query_bindings: FxHashSet<String>,
}

impl TestingLibraryImports {
    /// Collect Testing Library bindings from top-level imports.
    pub(super) fn from_program(program: &Program<'_>) -> Self {
        let mut imports = Self::default();
        for statement in &program.body {
            let Statement::ImportDeclaration(import) = statement else {
                continue;
            };
            let source = import.source.value.text();
            let is_tl_query_module = is_testing_library_query_module(&source);
            for specifier in import.specifiers.iter().flatten() {
                match specifier {
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        if is_tl_query_module {
                            imports.namespaces.insert(ns.local.name.to_string());
                        }
                    }
                    ImportDeclarationSpecifier::ImportSpecifier(named) => {
                        let imported = named.imported.name();
                        let imported = imported.as_str();
                        let local = named.local.name.to_string();
                        if imported == "screen" {
                            imports.screen_bindings.insert(local);
                        } else if imported == "within" {
                            imports.within_bindings.insert(local);
                        } else if is_tl_query_module && is_render_helper_name(imported) {
                            imports.render_bindings.insert(local);
                        } else if is_tl_query_module && is_standard_throwing_query(imported) {
                            imports.throwing_query_bindings.insert(local);
                        }
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
                }
            }
        }
        imports
    }
}

/// Scoped variable bindings for Testing Library query containers and destructured queries.
#[derive(Default)]
pub(super) struct QueryBindings {
    /// Variables bound to a Testing Library `render(...)` or `within(...)` result.
    containers: FxHashSet<String>,
    /// Variables bound to a throwing query function (e.g. destructured from `render()`).
    query_fns: FxHashSet<String>,
    /// Variables bound or reassigned to another value, shadowing outer bindings.
    shadowed: FxHashSet<String>,
}

impl QueryBindings {
    /// Record bindings introduced by a variable declarator.
    pub(super) fn record_declarator(
        &mut self,
        decl: &VariableDeclarator<'_>,
        imports: &TestingLibraryImports,
        outer: Option<&Self>,
    ) {
        let init = decl.init.as_ref();
        match &decl.id {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.as_str();
                if init.is_some_and(|expr| is_container_expr(expr, imports)) {
                    self.mark_container(name);
                } else if init.is_some_and(|expr| is_throwing_query_ref(expr, imports, self, outer))
                {
                    self.mark_query_fn(name);
                } else {
                    self.mark_shadowed(name);
                }
            }
            BindingPattern::ObjectPattern(obj) => {
                let from_known_container = init.is_some_and(|expr| {
                    is_container_expr(expr, imports)
                        || is_screen_expr(expr, imports, self, outer)
                        || is_container_ident(expr, self, outer)
                });
                let from_call = init.is_some_and(|expr| {
                    matches!(unwrap_await_parens(expr), Expression::CallExpression(_))
                });
                for prop in &obj.properties {
                    let key = prop.key.static_name();
                    if let Some(local) = binding_ident_name(&prop.value) {
                        let is_query = key.is_some_and(|k| {
                            let k = k.text();
                            (from_known_container && has_throwing_query_prefix(&k))
                                || (from_call && is_standard_throwing_query(&k))
                        });
                        if is_query {
                            self.mark_query_fn(local);
                        } else {
                            self.mark_shadowed(local);
                        }
                    } else {
                        self.shadow_pattern(&prop.value);
                    }
                }
                if let Some(rest) = &obj.rest {
                    self.shadow_pattern(&rest.argument);
                }
            }
            other => self.shadow_pattern(other),
        }
    }

    /// Update provenance when a variable is reassigned.
    pub(super) fn record_assignment(
        &mut self,
        assign: &AssignmentExpression<'_>,
        imports: &TestingLibraryImports,
    ) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left {
            let name = id.name.as_str();
            if is_container_expr(&assign.right, imports) {
                self.mark_container(name);
            } else {
                self.mark_shadowed(name);
            }
        }
    }

    /// Mark every parameter binding of a callback as shadowed so outer
    /// file-level bindings do not leak into test fixtures.
    pub(super) fn record_params(&mut self, params: &FormalParameters<'_>) {
        for item in &params.items {
            self.shadow_pattern(&item.pattern);
        }
        if let Some(rest) = &params.rest {
            self.shadow_pattern(&rest.rest.argument);
        }
    }

    fn mark_container(&mut self, name: &str) {
        self.containers.insert(name.to_owned());
        self.query_fns.remove(name);
        self.shadowed.remove(name);
    }

    fn mark_query_fn(&mut self, name: &str) {
        self.query_fns.insert(name.to_owned());
        self.containers.remove(name);
        self.shadowed.remove(name);
    }

    fn mark_shadowed(&mut self, name: &str) {
        self.containers.remove(name);
        self.query_fns.remove(name);
        self.shadowed.insert(name.to_owned());
    }

    fn shadow_pattern(&mut self, pattern: &BindingPattern<'_>) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.mark_shadowed(id.name.as_str()),
            BindingPattern::AssignmentPattern(assign) => self.shadow_pattern(&assign.left),
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    self.shadow_pattern(&prop.value);
                }
                if let Some(rest) = &obj.rest {
                    self.shadow_pattern(&rest.argument);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for elem in arr
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    self.shadow_pattern(elem);
                }
                if let Some(rest) = &arr.rest {
                    self.shadow_pattern(&rest.argument);
                }
            }
        }
    }

    fn is_container(&self, name: &str, outer: Option<&Self>) -> bool {
        if self.containers.contains(name) {
            return true;
        }
        !self.shadowed.contains(name) && outer.is_some_and(|o| o.containers.contains(name))
    }

    fn is_query_fn(
        &self,
        name: &str,
        outer: Option<&Self>,
        imports: &TestingLibraryImports,
    ) -> bool {
        if self.query_fns.contains(name) {
            return true;
        }
        if self.shadowed.contains(name) {
            return false;
        }
        if outer.is_some_and(|o| o.query_fns.contains(name)) {
            return true;
        }
        if outer.is_some_and(|o| o.shadowed.contains(name)) {
            return false;
        }
        imports.throwing_query_bindings.contains(name)
    }

    fn is_unshadowed(&self, name: &str, outer: Option<&Self>) -> bool {
        !self.shadowed.contains(name) && !outer.is_some_and(|o| o.shadowed.contains(name))
    }
}

/// Collect query bindings declared at file, suite, or hook scope.
/// Test bodies and helper functions are skipped so local bindings never leak
/// across tests.
pub(super) fn collect_file_query_bindings(
    program: &Program<'_>,
    imports: &TestingLibraryImports,
) -> QueryBindings {
    let mut collector = FileQueryBindingCollector {
        imports,
        bindings: QueryBindings::default(),
    };
    collector.visit_program(program);
    collector.bindings
}

struct FileQueryBindingCollector<'a> {
    imports: &'a TestingLibraryImports,
    bindings: QueryBindings,
}

impl<'a> Visit<'a> for FileQueryBindingCollector<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(
            classify_call_kind(call),
            Some(
                TestOrSuiteKind::Test { .. }
                    | TestOrSuiteKind::Skipped {
                        is_suite: false,
                        ..
                    }
            )
        ) {
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        // Descend only into anonymous suite/hook callbacks, not named helper functions.
        if func.id.is_some() {
            return;
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &VariableDeclarator<'a>) {
        self.bindings.record_declarator(decl, self.imports, None);
        walk::walk_variable_declarator(self, decl);
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        self.bindings.record_assignment(assign, self.imports);
        walk::walk_assignment_expression(self, assign);
    }
}

/// Return true when `call` invokes a Testing Library throwing query
/// (`getBy*`, `getAllBy*`, `findBy*`, `findAllBy*`).
pub(super) fn is_throwing_query_call(
    call: &CallExpression<'_>,
    imports: &TestingLibraryImports,
    local: &QueryBindings,
    file: Option<&QueryBindings>,
) -> bool {
    match call.callee.without_parentheses() {
        Expression::Identifier(id) => local.is_query_fn(id.name.as_str(), file, imports),
        Expression::StaticMemberExpression(member) => {
            let method = member.property.name.as_str();
            if !has_throwing_query_prefix(method) {
                return false;
            }
            let object = member.object.without_parentheses();
            if is_screen_expr(object, imports, local, file) || is_container_expr(object, imports) {
                return true;
            }
            let Expression::Identifier(id) = object else {
                return false;
            };
            let receiver = id.name.as_str();
            if local.is_container(receiver, file) {
                return true;
            }
            imports.namespaces.contains(receiver)
                && local.is_unshadowed(receiver, file)
                && is_standard_throwing_query(method)
        }
        _ => false,
    }
}

fn is_throwing_query_ref(
    expr: &Expression<'_>,
    imports: &TestingLibraryImports,
    local: &QueryBindings,
    outer: Option<&QueryBindings>,
) -> bool {
    match expr.without_parentheses() {
        Expression::Identifier(id) => local.is_query_fn(id.name.as_str(), outer, imports),
        Expression::StaticMemberExpression(member) => {
            let method = member.property.name.as_str();
            if !has_throwing_query_prefix(method) {
                return false;
            }
            let object = member.object.without_parentheses();
            is_screen_expr(object, imports, local, outer)
                || is_container_expr(object, imports)
                || is_container_ident(object, local, outer)
        }
        _ => false,
    }
}

fn is_screen_expr(
    expr: &Expression<'_>,
    imports: &TestingLibraryImports,
    local: &QueryBindings,
    outer: Option<&QueryBindings>,
) -> bool {
    match expr.without_parentheses() {
        Expression::Identifier(id) => {
            let name = id.name.as_str();
            (name == "screen" || imports.screen_bindings.contains(name))
                && local.is_unshadowed(name, outer)
        }
        Expression::StaticMemberExpression(member) => {
            member.property.name == "screen"
                && matches!(
                    member.object.without_parentheses(),
                    Expression::Identifier(ns)
                        if imports.namespaces.contains(ns.name.as_str())
                            && local.is_unshadowed(ns.name.as_str(), outer)
                )
        }
        _ => false,
    }
}

fn is_container_ident(
    expr: &Expression<'_>,
    local: &QueryBindings,
    outer: Option<&QueryBindings>,
) -> bool {
    matches!(
        expr.without_parentheses(),
        Expression::Identifier(id) if local.is_container(id.name.as_str(), outer)
    )
}

fn is_container_expr(expr: &Expression<'_>, imports: &TestingLibraryImports) -> bool {
    let Expression::CallExpression(call) = unwrap_await_parens(expr) else {
        return false;
    };
    let Some(name) = last_callee_name(&call.callee) else {
        return false;
    };
    name == "within"
        || imports.within_bindings.contains(name)
        || is_render_helper_name(name)
        || imports.render_bindings.contains(name)
}

fn unwrap_await_parens<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expr = expr.without_parentheses();
        if let Expression::AwaitExpression(await_expr) = expr {
            expr = &await_expr.argument;
        } else {
            return expr;
        }
    }
}

fn binding_ident_name<'a>(pattern: &'a BindingPattern<'a>) -> Option<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        BindingPattern::AssignmentPattern(assign) => binding_ident_name(&assign.left),
        _ => None,
    }
}

fn is_testing_library_query_module(source: &str) -> bool {
    source.starts_with("@testing-library/")
        && !source.starts_with("@testing-library/jest-dom")
        && !source.starts_with("@testing-library/user-event")
}

fn has_throwing_query_prefix(name: &str) -> bool {
    strip_throwing_query_prefix(name)
        .is_some_and(|suffix| suffix.starts_with(|ch: char| ch.is_ascii_uppercase()))
}

fn strip_throwing_query_prefix(name: &str) -> Option<&str> {
    name.strip_prefix("getBy")
        .or_else(|| name.strip_prefix("getAllBy"))
        .or_else(|| name.strip_prefix("findBy"))
        .or_else(|| name.strip_prefix("findAllBy"))
}

fn is_standard_throwing_query(name: &str) -> bool {
    let Some(suffix) = strip_throwing_query_prefix(name) else {
        return false;
    };
    matches!(
        suffix,
        "Role"
            | "LabelText"
            | "PlaceholderText"
            | "Text"
            | "DisplayValue"
            | "AltText"
            | "Title"
            | "TestId"
            | "HintText"
            | "A11yHint"
            | "AccessibilityHint"
            | "A11yRole"
            | "AccessibilityRole"
            | "A11yState"
            | "AccessibilityState"
            | "A11yValue"
            | "AccessibilityValue"
    )
}

fn is_render_helper_name(name: &str) -> bool {
    name == "render"
        || name
            .strip_prefix("render")
            .is_some_and(|rest| rest.starts_with(|ch: char| ch.is_ascii_uppercase() || ch == '_'))
        || name.ends_with("Render")
}
