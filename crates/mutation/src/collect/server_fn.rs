//! TanStack Start reads the calls from `createServerFn` to `handler` at compile time.
//! A mutation switch breaks that chain even when no mutant runs (#7842, #7854).
//! Only the calls must stay static. The collector still visits their arguments.
//! Callers pass bindings imported from other project modules via
//! `MutationOptions::server_fn_imports`, keyed by `(module_specifier, local_name)`.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression,
    ImportDeclarationSpecifier, Program, PropertyKey, Statement, VariableDeclarationKind,
};
use rustc_hash::FxHashMap;

use super::{callee_without_wrappers, pair};

/// Top-level imported TanStack Start bindings keyed by `(module_specifier, local_name)`.
pub type ServerFnImports = BTreeMap<(String, String), ServerFnBinding>;

/// A TanStack Start server-function binding imported from or exported by a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerFnBinding {
    /// The `createServerFn` factory function.
    Factory,
    /// A server-function builder produced by calling the factory or a builder method.
    Builder,
    /// A namespace object whose named properties resolve to Start bindings.
    Namespace(BTreeMap<String, Self>),
}

/// Top-level TanStack Start bindings exported directly by a single module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleServerFnExports {
    /// Exported names (including `"default"`) that resolve to a Start binding
    /// via direct package imports/re-exports, local `const` chains, or imported bindings.
    pub bindings: BTreeMap<String, ServerFnBinding>,
    /// Every locally declared or explicitly named value export in this module
    /// (including non-Start exports), so callers can apply ESM shadowing over `export *`.
    pub declared_exports: BTreeSet<String>,
}

/// True when `source` names a TanStack Start package that exports `createServerFn`.
#[must_use]
pub fn is_tanstack_start_package(source: &str) -> bool {
    matches!(
        source,
        "@tanstack/react-start"
            | "@tanstack/solid-start"
            | "@tanstack/start"
            | "@tanstack/start/client"
            | "@tanstack/vue-start"
            | "@tanstack/start-client-core"
    )
}

fn start_package_namespace() -> ServerFnBinding {
    ServerFnBinding::Namespace(BTreeMap::from([(
        "createServerFn".to_owned(),
        ServerFnBinding::Factory,
    )]))
}

#[derive(Clone)]
enum Value {
    Binding(ServerFnBinding),
    Method,
    Handler,
}

#[derive(Default)]
struct ServerFns {
    bindings: FxHashMap<String, Value>,
    calls: BTreeSet<(u32, u32)>,
    exports: BTreeMap<String, ServerFnBinding>,
    declared_exports: BTreeSet<String>,
    star_package_export: bool,
}

/// The Start compiler looks for server functions in module variable declarations
/// and default exports. A local constant or a top-level static import can name
/// the factory, a namespace, or an intermediate builder.
pub(super) fn calls(program: &Program<'_>, imported: &ServerFnImports) -> BTreeSet<(u32, u32)> {
    let mut server = ServerFns::default();
    server.seed_bindings(program, imported);
    if server.bindings.is_empty() {
        return server.calls;
    }
    server.scan_declarations(program, false);
    server.calls
}

/// Evaluates the direct TanStack Start exports of `program`, given the Start
/// bindings already resolved for its top-level static imports from other project modules.
pub fn exports(program: &Program<'_>, imported: &ServerFnImports) -> ModuleServerFnExports {
    let mut server = ServerFns::default();
    server.seed_bindings(program, imported);
    server.scan_package_re_exports(program);
    server.scan_declarations(program, true);
    server.scan_named_exports(program);
    if server.star_package_export && !server.declared_exports.contains("createServerFn") {
        server
            .exports
            .insert("createServerFn".to_owned(), ServerFnBinding::Factory);
    }
    ModuleServerFnExports {
        bindings: server.exports,
        declared_exports: server.declared_exports,
    }
}

impl ServerFns {
    /// Seeds bindings strictly from top-level static `import` declarations in
    /// `program`. Matching `(source, local)` prevents function-local dynamic
    /// `import()`/`require()` bindings or sibling component script blocks from
    /// leaking into unrelated module scopes.
    fn seed_bindings(
        &mut self,
        program: &Program<'_>,
        imported: &BTreeMap<(String, String), ServerFnBinding>,
    ) {
        for statement in &program.body {
            let Statement::ImportDeclaration(import) = statement else {
                continue;
            };
            if import.import_kind.is_type() {
                continue;
            }
            let Some(source) = import.source.value.as_str() else {
                continue;
            };
            let Some(specifiers) = &import.specifiers else {
                continue;
            };
            if is_tanstack_start_package(source) {
                self.add_package_imports(specifiers);
            } else if !imported.is_empty() {
                self.add_project_imports(source, specifiers, imported);
            }
        }
    }

    fn add_package_imports(&mut self, specifiers: &[ImportDeclarationSpecifier<'_>]) {
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type()
                        && named.imported.name() == "createServerFn" =>
                {
                    self.bindings.insert(
                        named.local.name.to_string(),
                        Value::Binding(ServerFnBinding::Factory),
                    );
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                    self.bindings.insert(
                        namespace.local.name.to_string(),
                        Value::Binding(start_package_namespace()),
                    );
                }
                _ => {}
            }
        }
    }

    fn add_project_imports(
        &mut self,
        source: &str,
        specifiers: &[ImportDeclarationSpecifier<'_>],
        imported: &BTreeMap<(String, String), ServerFnBinding>,
    ) {
        for specifier in specifiers {
            let local = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if !named.import_kind.is_type() =>
                {
                    named.local.name.as_str()
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    default.local.name.as_str()
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                    namespace.local.name.as_str()
                }
                ImportDeclarationSpecifier::ImportSpecifier(_) => continue,
            };
            if let Some(binding) = imported
                .iter()
                .find(|((spec, name), _)| spec == source && name == local)
                .map(|(_, binding)| binding)
            {
                self.bindings
                    .insert(local.to_owned(), Value::Binding(binding.clone()));
            }
        }
    }

    fn scan_package_re_exports(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            match statement {
                Statement::ExportFromDeclaration(export) if !export.export_kind.is_type() => {
                    let from_start = export
                        .source
                        .value
                        .as_str()
                        .is_some_and(is_tanstack_start_package);
                    for specifier in &export.specifiers {
                        if specifier.export_kind.is_type() {
                            continue;
                        }
                        let exported = specifier.exported.name().to_string();
                        self.declared_exports.insert(exported.clone());
                        if from_start && specifier.local.name() == "createServerFn" {
                            self.exports.insert(exported, ServerFnBinding::Factory);
                        }
                    }
                }
                Statement::ExportAllDeclaration(export) if !export.export_kind.is_type() => {
                    let from_start = export
                        .source
                        .value
                        .as_str()
                        .is_some_and(is_tanstack_start_package);
                    if let Some(alias) = &export.exported {
                        let exported = alias.name().to_string();
                        self.declared_exports.insert(exported.clone());
                        if from_start {
                            self.exports.insert(exported, start_package_namespace());
                        }
                    } else if from_start {
                        self.star_package_export = true;
                    }
                }
                _ => {}
            }
        }
    }

    fn scan_declarations(&mut self, program: &Program<'_>, track_exports: bool) {
        for statement in &program.body {
            match statement {
                Statement::ExportDeclaration(export) => {
                    if track_exports {
                        record_declared_export_names(
                            &export.declaration,
                            &mut self.declared_exports,
                        );
                    }
                    if let Declaration::VariableDeclaration(vars) = &export.declaration {
                        self.scan_variable_declaration(vars, track_exports);
                    }
                }
                Statement::VariableDeclaration(vars) => {
                    self.scan_variable_declaration(vars, false);
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if track_exports
                        && !matches!(
                            export.declaration,
                            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                        )
                    {
                        self.declared_exports.insert("default".to_owned());
                    }
                    if let Some(expr) = export.declaration.as_expression()
                        && let Some(Value::Binding(binding)) = self.record_calls(expr)
                        && track_exports
                    {
                        self.exports.insert("default".to_owned(), binding);
                    }
                }
                _ => {}
            }
        }
    }

    fn scan_variable_declaration(
        &mut self,
        vars: &oxc_ast::ast::VariableDeclaration<'_>,
        exported: bool,
    ) {
        for var in &vars.declarations {
            if let Some(init) = &var.init
                && let Some(value) = self.record_calls(init)
                && vars.kind == VariableDeclarationKind::Const
            {
                self.bind_pattern(&var.id, &value, exported);
            }
        }
    }

    fn bind_pattern(&mut self, pattern: &BindingPattern<'_>, value: &Value, exported: bool) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.to_string();
                self.bindings.insert(name.clone(), value.clone());
                if exported && let Value::Binding(binding) = value {
                    self.exports.insert(name, binding.clone());
                }
            }
            BindingPattern::ObjectPattern(object) => {
                let Value::Binding(ServerFnBinding::Namespace(members)) = value else {
                    return;
                };
                for property in &object.properties {
                    let key = match &property.key {
                        PropertyKey::StaticIdentifier(id) => id.name.as_str(),
                        PropertyKey::StaticStringLiteral(literal) => {
                            let Some(key) = literal.value.as_str() else {
                                continue;
                            };
                            key
                        }
                        _ => continue,
                    };
                    if let Some(member) = members.get(key) {
                        self.bind_pattern(
                            &property.value,
                            &Value::Binding(member.clone()),
                            exported,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_named_exports(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let Statement::ExportNamedDeclaration(export) = statement else {
                continue;
            };
            if export.export_kind.is_type() {
                continue;
            }
            for specifier in &export.specifiers {
                if specifier.export_kind.is_type() {
                    continue;
                }
                let exported = specifier.exported.name().to_string();
                self.declared_exports.insert(exported.clone());
                if let Some(Value::Binding(binding)) =
                    self.bindings.get(specifier.local.name().as_str())
                {
                    self.exports.insert(exported, binding.clone());
                }
            }
        }
    }

    /// Record the calls along the receiver and return the value that the expression produces.
    fn record_calls(&mut self, expression: &Expression<'_>) -> Option<Value> {
        match callee_without_wrappers(expression) {
            Expression::Identifier(id) => self.bindings.get(id.name.as_str()).cloned(),
            Expression::StaticMemberExpression(member) => {
                match (
                    self.record_calls(&member.object)?,
                    member.property.name.as_str(),
                ) {
                    (Value::Binding(ServerFnBinding::Namespace(members)), prop) => {
                        members.get(prop).cloned().map(Value::Binding)
                    }
                    (
                        Value::Binding(ServerFnBinding::Builder),
                        "middleware" | "validator" | "inputValidator" | "type",
                    ) => Some(Value::Method),
                    (Value::Binding(ServerFnBinding::Builder), "handler") => Some(Value::Handler),
                    _ => None,
                }
            }
            Expression::CallExpression(call) => {
                let callee = self.record_calls(&call.callee)?;
                if matches!(callee, Value::Binding(ServerFnBinding::Namespace(_))) {
                    return None;
                }
                self.calls.insert(pair(call.span));
                // A handler returns a normal function. Calls to it can mutate.
                (!matches!(callee, Value::Handler))
                    .then_some(Value::Binding(ServerFnBinding::Builder))
            }
            _ => None,
        }
    }
}

fn record_declared_export_names(declaration: &Declaration<'_>, names: &mut BTreeSet<String>) {
    match declaration {
        Declaration::VariableDeclaration(vars) if !vars.declare => {
            for declarator in &vars.declarations {
                names.extend(
                    declarator
                        .id
                        .get_binding_identifiers()
                        .into_iter()
                        .map(|id| id.name.to_string()),
                );
            }
        }
        Declaration::FunctionDeclaration(func) if !func.declare => {
            if let Some(id) = &func.id {
                names.insert(id.name.to_string());
            }
        }
        Declaration::ClassDeclaration(class) if !class.declare => {
            if let Some(id) = &class.id {
                names.insert(id.name.to_string());
            }
        }
        Declaration::TSEnumDeclaration(enm) if !enm.declare => {
            names.insert(enm.id.name.to_string());
        }
        _ => {}
    }
}
