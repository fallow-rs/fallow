//! TanStack Start reads the calls from `createServerFn` to `handler` at compile time.
//! A mutation switch breaks that chain even when no mutant runs (#7842).
//! Only the calls must stay static. The collector still visits their arguments.
//! The collector cannot resolve a factory from another project module.

use std::collections::BTreeSet;

use oxc_ast::ast::{
    Declaration, Expression, ImportDeclarationSpecifier, Program, Statement,
    VariableDeclarationKind,
};
use rustc_hash::FxHashMap;

use super::{callee_without_wrappers, pair};

#[derive(Clone, Copy)]
enum Binding {
    Namespace,
    Factory,
    Builder,
    Handler,
}

#[derive(Default)]
struct ServerFns<'a> {
    bindings: FxHashMap<&'a str, Binding>,
    calls: BTreeSet<(u32, u32)>,
}

/// The Start compiler looks for server functions in module variable declarations.
/// A local constant can name the factory or an intermediate builder.
pub(super) fn calls(program: &Program<'_>) -> BTreeSet<(u32, u32)> {
    let mut server = ServerFns::default();
    for statement in &program.body {
        if let Statement::ImportDeclaration(import) = statement
            && !import.import_kind.is_type()
            && matches!(
                import.source.value.as_str(),
                Some(
                    "@tanstack/react-start"
                        | "@tanstack/solid-start"
                        | "@tanstack/start"
                        | "@tanstack/start/client"
                        | "@tanstack/vue-start"
                        | "@tanstack/start-client-core"
                )
            )
            && let Some(specifiers) = &import.specifiers
        {
            server.add_imports(specifiers);
        }
    }
    if server.bindings.is_empty() {
        return server.calls;
    }
    for statement in &program.body {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            other => other.as_declaration(),
        };
        let Some(Declaration::VariableDeclaration(vars)) = declaration else {
            continue;
        };
        for var in &vars.declarations {
            if let Some(init) = &var.init
                && let Some(binding) = server.record_calls(init)
                && vars.kind == VariableDeclarationKind::Const
                && let Some(id) = var.id.get_binding_identifier()
            {
                server.bindings.insert(id.name.as_str(), binding);
            }
        }
    }
    server.calls
}

impl<'a> ServerFns<'a> {
    fn add_imports(&mut self, specifiers: &'a [ImportDeclarationSpecifier<'_>]) {
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type()
                        && named.imported.name() == "createServerFn" =>
                {
                    self.bindings
                        .insert(named.local.name.as_str(), Binding::Factory);
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                    self.bindings
                        .insert(namespace.local.name.as_str(), Binding::Namespace);
                }
                _ => {}
            }
        }
    }

    /// Record the calls along the receiver and return the value that the expression produces.
    fn record_calls(&mut self, expression: &Expression<'_>) -> Option<Binding> {
        match callee_without_wrappers(expression) {
            Expression::Identifier(id) => self.bindings.get(id.name.as_str()).copied(),
            Expression::StaticMemberExpression(member) => {
                match (
                    self.record_calls(&member.object)?,
                    member.property.name.as_str(),
                ) {
                    (Binding::Namespace, "createServerFn") => Some(Binding::Factory),
                    (Binding::Builder, "middleware" | "validator" | "inputValidator" | "type") => {
                        Some(Binding::Factory)
                    }
                    (Binding::Builder, "handler") => Some(Binding::Handler),
                    _ => None,
                }
            }
            Expression::CallExpression(call) => {
                let callee = self.record_calls(&call.callee)?;
                if matches!(callee, Binding::Namespace) {
                    return None;
                }
                self.calls.insert(pair(call.span));
                // A handler returns a normal function. Calls to it can mutate.
                (!matches!(callee, Binding::Handler)).then_some(Binding::Builder)
            }
            _ => None,
        }
    }
}
