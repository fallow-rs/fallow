//! Provenance of `@orpc/server` procedure builders (issue #6751).
//!
//! A builder is a value import of `os` or `implement`, or a `const` whose
//! initializer is a call or member chain on a builder. A name alone is no
//! proof, because `node:os` is also imported as `os`.

use oxc_ast::ast::*;
use rustc_hash::FxHashMap;

use crate::js_text::JsText;
use crate::visitor::VisitorFlags;

use super::super::super::ModuleInfoExtractor;
use super::super::extract_object_pattern_bindings;
use super::visit_vite_config::{
    ScopedApiBinding, insert_scoped_api_binding, resolve_scoped_api_binding,
};

const ORPC_SERVER_PACKAGE: &str = "@orpc/server";

/// Provenance of a local binding that comes from `@orpc/server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum OrpcBindingKind {
    /// `os`, `implement`, or a chain on one of them.
    Builder,
    /// A namespace or whole-module binding of `@orpc/server`.
    Namespace,
}

fn is_orpc_builder_export(name: &str) -> bool {
    matches!(name, "os" | "implement")
}

/// Whether `source` names a module of the project and not a package.
fn is_project_module_source(source: &str) -> bool {
    ["./", "../", "@/", "~/", "#"]
        .iter()
        .any(|prefix| source.starts_with(prefix))
        || matches!(source, "." | "..")
}

/// Whether the name of an import from a project module follows the oRPC
/// convention for a shared builder, for example `authedProcedure`.
fn is_shared_builder_name(imported: &str) -> bool {
    let lower = imported.to_ascii_lowercase();
    lower == "os" || lower.ends_with("orpc") || lower.ends_with("procedure")
}

fn has_runtime_specifier(decl: &ImportDeclaration<'_>) -> bool {
    !decl.import_kind.is_type()
        && decl.specifiers.as_ref().is_none_or(|specifiers| {
            specifiers.iter().any(|specifier| {
                !matches!(
                    specifier,
                    ImportDeclarationSpecifier::ImportSpecifier(named)
                        if named.import_kind.is_type()
                )
            })
        })
}

/// Whether `expr` is a call with the package name as its first argument. This
/// test rejects almost every initializer before the `require` lookup.
fn is_orpc_server_call(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::CallExpression(call)
        if matches!(call.arguments.first(), Some(Argument::StringLiteral(source))
            if source.value.text() == ORPC_SERVER_PACKAGE))
}

impl ModuleInfoExtractor {
    /// Pre-register the top-level imports and `const` builders before the body
    /// walk, so a function that comes before a builder also resolves it.
    pub(in crate::visitor) fn record_program_orpc_bindings(&mut self, program: &Program<'_>) {
        self.const_specifiers.orpc_bindings.clear();
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let imports_orpc_server = program.body.iter().any(|statement| {
            matches!(statement, Statement::ImportDeclaration(decl)
                if decl.source.value.text() == ORPC_SERVER_PACKAGE && has_runtime_specifier(decl))
        });
        if imports_orpc_server {
            for statement in &program.body {
                if let Statement::ImportDeclaration(decl) = statement {
                    self.record_orpc_import_declaration(decl);
                }
            }
        }
        for statement in &program.body {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => declaration,
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => declaration,
                    _ => continue,
                },
                _ => continue,
            };
            for declarator in &declaration.declarations {
                let Some(init) = &declarator.init else {
                    continue;
                };
                if is_orpc_server_call(init)
                    && let Some((call, source)) = self.try_extract_require(init)
                {
                    self.record_orpc_require_binding(declaration.kind, declarator, call, &source);
                } else {
                    self.record_orpc_declarator_binding(declaration.kind, declarator, init);
                }
            }
        }
    }

    fn record_orpc_import_declaration(&mut self, decl: &ImportDeclaration<'_>) {
        if decl.import_kind.is_type() {
            return;
        }
        let source = decl.source.value.text();
        let is_package = source == ORPC_SERVER_PACKAGE;
        if !is_package && !is_project_module_source(&source) {
            return;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type() =>
                {
                    let imported = named.imported.name();
                    let is_builder = if is_package {
                        is_orpc_builder_export(&imported)
                    } else {
                        is_shared_builder_name(&imported)
                    };
                    if is_builder {
                        self.insert_orpc_binding(&named.local.name, OrpcBindingKind::Builder);
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) if is_package => {
                    self.insert_orpc_binding(&namespace.local.name, OrpcBindingKind::Namespace);
                }
                _ => {}
            }
        }
    }

    /// Record a `const` that holds a `require('@orpc/server')` result, in the
    /// scope that declares it.
    pub(in crate::visitor) fn record_orpc_require_binding(
        &mut self,
        kind: VariableDeclarationKind,
        declarator: &VariableDeclarator<'_>,
        call: &CallExpression<'_>,
        source: &str,
    ) {
        if source != ORPC_SERVER_PACKAGE
            || kind != VariableDeclarationKind::Const
            || self.flags.contains(VisitorFlags::SKIP_SECURITY)
            || self.in_non_runtime_namespace()
            || !self.is_unshadowed_module_require_callee(&call.callee)
        {
            return;
        }
        self.insert_orpc_declarator(declarator, OrpcBindingKind::Namespace);
    }

    /// Record a `const` that holds a builder chain, in the scope that declares
    /// it. A chain needs an earlier binding, so most modules stop at the first
    /// test.
    pub(in crate::visitor) fn record_orpc_declarator_binding(
        &mut self,
        kind: VariableDeclarationKind,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if self.const_specifiers.orpc_bindings.is_empty()
            || kind != VariableDeclarationKind::Const
            || self.in_non_runtime_namespace()
        {
            return;
        }
        if let Some(binding) = self.orpc_expression_kind(init) {
            self.insert_orpc_declarator(declarator, binding);
        }
    }

    fn insert_orpc_declarator(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        binding: OrpcBindingKind,
    ) {
        match &declarator.id {
            BindingPattern::BindingIdentifier(id) => self.insert_orpc_binding(&id.name, binding),
            BindingPattern::ObjectPattern(pattern) if binding == OrpcBindingKind::Namespace => {
                for (local, exported) in extract_object_pattern_bindings(pattern) {
                    if is_orpc_builder_export(&exported) {
                        self.insert_orpc_binding(&local, OrpcBindingKind::Builder);
                    }
                }
            }
            _ => {}
        }
    }

    fn insert_orpc_binding(&mut self, name: &str, kind: OrpcBindingKind) {
        let depth = self.nested_declaration_stack.len();
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.orpc_bindings,
            name.to_owned(),
            depth,
            catch_depth,
            kind,
        );
    }

    /// The oRPC provenance of an identifier, a member chain or a call chain.
    fn orpc_expression_kind(&self, expr: &Expression<'_>) -> Option<OrpcBindingKind> {
        if self.const_specifiers.orpc_bindings.is_empty() {
            return None;
        }
        match expr.get_inner_expression() {
            Expression::Identifier(ident) => resolve_scoped_api_binding(
                self,
                &self.const_specifiers.orpc_bindings,
                ident.name.as_str(),
            ),
            Expression::StaticMemberExpression(member) => {
                match self.orpc_expression_kind(&member.object)? {
                    OrpcBindingKind::Builder => Some(OrpcBindingKind::Builder),
                    OrpcBindingKind::Namespace => {
                        is_orpc_builder_export(member.property.name.as_str())
                            .then_some(OrpcBindingKind::Builder)
                    }
                }
            }
            Expression::CallExpression(call) => self
                .orpc_expression_kind(&call.callee)
                .filter(|kind| *kind == OrpcBindingKind::Builder),
            _ => None,
        }
    }

    fn is_orpc_builder_method_call(&self, call: &CallExpression<'_>, methods: &[&str]) -> bool {
        if self.const_specifiers.orpc_bindings.is_empty() {
            return false;
        }
        matches!(call.callee.get_inner_expression(), Expression::StaticMemberExpression(member)
            if methods.contains(&member.property.name.as_str())
                && self.orpc_expression_kind(&member.object) == Some(OrpcBindingKind::Builder))
    }

    /// Whether `call` registers the handler of an oRPC procedure.
    pub(in crate::visitor) fn is_orpc_procedure_call(&self, call: &CallExpression<'_>) -> bool {
        self.is_orpc_builder_method_call(call, &["handler", "route"])
    }

    /// Whether `call` attaches or defines an oRPC middleware (`os.use` or
    /// `os.middleware`).
    pub(in crate::visitor) fn is_orpc_middleware_call(&self, call: &CallExpression<'_>) -> bool {
        self.is_orpc_builder_method_call(call, &["use", "middleware"])
    }

    /// Whether `call` sets the input schema of an oRPC procedure.
    pub(in crate::visitor) fn is_orpc_input_call(&self, call: &CallExpression<'_>) -> bool {
        !call.arguments.is_empty() && self.is_orpc_builder_method_call(call, &["input"])
    }
}

/// Resolve the top-level oRPC provenance of `expr` while respecting locally
/// shadowed names during the pre-walk `ProgramNameFacts` pass.
pub(in crate::visitor) fn top_level_orpc_expression_kind(
    orpc_bindings: &FxHashMap<String, Vec<ScopedApiBinding<OrpcBindingKind>>>,
    is_shadowed: &impl Fn(&str) -> bool,
    expr: &Expression<'_>,
) -> Option<OrpcBindingKind> {
    if orpc_bindings.is_empty() {
        return None;
    }
    match expr.get_inner_expression() {
        Expression::Identifier(ident) => {
            let name = ident.name.as_str();
            if is_shadowed(name) {
                return None;
            }
            orpc_bindings.get(name)?.last().map(|entry| entry.kind)
        }
        Expression::StaticMemberExpression(member) => {
            match top_level_orpc_expression_kind(orpc_bindings, is_shadowed, &member.object)? {
                OrpcBindingKind::Builder => Some(OrpcBindingKind::Builder),
                OrpcBindingKind::Namespace => is_orpc_builder_export(member.property.name.as_str())
                    .then_some(OrpcBindingKind::Builder),
            }
        }
        Expression::CallExpression(call) => {
            top_level_orpc_expression_kind(orpc_bindings, is_shadowed, &call.callee)
                .filter(|kind| *kind == OrpcBindingKind::Builder)
        }
        _ => None,
    }
}
