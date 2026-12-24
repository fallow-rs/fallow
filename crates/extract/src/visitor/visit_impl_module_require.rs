//! `require` functions that resolve from the file itself.
//!
//! `createRequire(import.meta.url)` gives the same function as the CommonJS
//! `require`. Code can call it inline, or bind it to any name, so the name
//! `require` alone does not identify such a function. The check is syntactic:
//! a local function named `createRequire` also matches, and the cost is a
//! missed finding.
//!
//! A call with another base, such as `createRequire(process.cwd())`, resolves
//! from another directory. It is not a `require` function of this file.

use std::borrow::Cow;

use oxc_ast::ast::*;

use fallow_types::extract::RequireCallInfo;

use crate::js_text::JsText;

use super::super::ModuleInfoExtractor;

/// The name of the CommonJS `require` function.
pub(super) const REQUIRE: &str = "require";

const CREATE_REQUIRE: &str = "createRequire";
const FILE_URL_TO_PATH: &str = "fileURLToPath";
const NODE_MODULE_SOURCES: [&str; 2] = ["node:module", "module"];

fn is_node_module_source(source: &StringLiteral<'_>) -> bool {
    NODE_MODULE_SOURCES.contains(&source.value.text().as_ref())
}

pub(super) fn is_import_meta_url(expr: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = expr else {
        return false;
    };
    matches!(member.object, Expression::ImportMeta(_)) && member.property.name == "url"
}

fn is_import_meta_file(expr: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = expr else {
        return false;
    };
    matches!(member.object, Expression::ImportMeta(_))
        && matches!(member.property.name.as_str(), "url" | "filename" | "path")
}

fn is_file_url_to_path_of_import_meta(call: &CallExpression<'_>) -> bool {
    let callee_matches = match &call.callee {
        Expression::Identifier(callee) => callee.name == FILE_URL_TO_PATH,
        Expression::StaticMemberExpression(member) => member.property.name == FILE_URL_TO_PATH,
        _ => false,
    };
    callee_matches
        && matches!(
            call.arguments.as_slice(),
            [argument] if argument.as_expression().is_some_and(is_import_meta_url)
        )
}

/// Whether `argument` names the current file.
fn is_this_file_base(argument: &Argument<'_>) -> bool {
    match argument.as_expression() {
        Some(Expression::Identifier(base)) => base.name == "__filename",
        Some(Expression::CallExpression(call)) => is_file_url_to_path_of_import_meta(call),
        Some(expr) => is_import_meta_file(expr),
        None => false,
    }
}

/// Whether `expr` is `createRequire(<this file>)`, also through a member such
/// as `module.createRequire`. `is_alias` answers for another local name of
/// `createRequire`.
pub(super) fn is_this_file_create_require_call(
    expr: &Expression<'_>,
    is_alias: impl Fn(&str) -> bool,
) -> bool {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return false;
    };
    let callee_matches = match call.callee.get_inner_expression() {
        Expression::Identifier(callee) => {
            callee.name == CREATE_REQUIRE || is_alias(callee.name.as_str())
        }
        Expression::StaticMemberExpression(member) => member.property.name == CREATE_REQUIRE,
        _ => false,
    };
    callee_matches && matches!(call.arguments.as_slice(), [base] if is_this_file_base(base))
}

/// The other local name that `declarator` gives to `createRequire`, in
/// `const { createRequire: name } = require('node:module')`.
fn required_create_require_alias<'b>(declarator: &'b VariableDeclarator<'_>) -> Option<&'b str> {
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
        return None;
    };
    let Some(Expression::CallExpression(call)) = &declarator.init else {
        return None;
    };
    let Expression::Identifier(callee) = &call.callee else {
        return None;
    };
    let Some(Argument::StringLiteral(source)) = call.arguments.first() else {
        return None;
    };
    if callee.name != REQUIRE || !is_node_module_source(source) {
        return None;
    }
    pattern.properties.iter().find_map(|property| {
        let key = property.key.static_name()?;
        let BindingPattern::BindingIdentifier(local) = &property.value else {
            return None;
        };
        (key.text() == CREATE_REQUIRE).then_some(local.name.as_str())
    })
}

/// `true` when `declarator` binds the `require` function itself, as in
/// `const r = require`. A call through the other name is not visible.
fn binds_require_value(declarator: &VariableDeclarator<'_>) -> bool {
    matches!(
        declarator.init.as_ref().map(Expression::get_inner_expression),
        Some(Expression::Identifier(init)) if init.name == REQUIRE
    )
}

impl ModuleInfoExtractor {
    /// Record the module-level names of `createRequire` and of the `require`
    /// functions of this file. A function body above the declaration reads
    /// them, so a walk in source order is too late.
    pub(super) fn record_program_module_require_names(&mut self, program: &Program<'_>) {
        self.record_imported_create_require_names(program);
        for statement in &program.body {
            let declaration = match statement {
                Statement::ExportDeclaration(export) => Some(&export.declaration),
                _ => statement.as_declaration(),
            };
            let Some(Declaration::VariableDeclaration(var)) = declaration else {
                continue;
            };
            for declarator in &var.declarations {
                if binds_require_value(declarator) {
                    self.mark_opaque_load_escape();
                }
                if let Some(alias) = required_create_require_alias(declarator) {
                    self.create_require_aliases.insert(alias.to_string());
                }
                if let Some(name) = self.this_file_require_binding(declarator) {
                    self.module_require_aliases.insert(name.to_string());
                }
            }
        }
    }

    fn record_imported_create_require_names(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let Statement::ImportDeclaration(decl) = statement else {
                continue;
            };
            if decl.import_kind.is_type() || !is_node_module_source(&decl.source) {
                continue;
            }
            for specifier in decl.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(named) = specifier
                    && !named.import_kind.is_type()
                    && named.imported.name() == CREATE_REQUIRE
                {
                    self.create_require_aliases
                        .insert(named.local.name.to_string());
                }
            }
        }
    }

    /// The name of the binding when `declarator` binds a `require` function of
    /// this file.
    fn this_file_require_binding<'b>(
        &self,
        declarator: &'b VariableDeclarator<'_>,
    ) -> Option<&'b str> {
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return None;
        };
        let init = declarator.init.as_ref()?;
        is_this_file_create_require_call(init, |name| self.is_create_require_alias(name))
            .then_some(id.name.as_str())
    }

    fn is_create_require_alias(&self, name: &str) -> bool {
        self.create_require_aliases.contains(name)
            && !self.nested_scope_shadows(name)
            && !self.is_catch_param_name(name)
    }

    /// Whether the innermost declaration of `name` binds a `require` function
    /// of this file. Each scope records a nested binding of this kind as a
    /// declaration too, so a binding with the same name in an inner scope hides
    /// it, and a binding of this kind still hides an outer import.
    fn is_require_alias(&self, name: &str) -> bool {
        match self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(name))
        {
            Some(index) => self
                .scoped_require_aliases
                .get(index)
                .and_then(|scope| scope.get(name))
                .is_some_and(|&catch_depth| !self.is_catch_param_name_since(catch_depth, name)),
            None => self.module_require_aliases.contains(name) && !self.is_catch_param_name(name),
        }
    }

    /// Whether a top-level statement in `program` declares a non-ambient
    /// `require` binding that is not a proven `createRequire(<this file>)`.
    ///
    /// Used by pre-walk program scans that run before `local_declaration_names`
    /// is populated during AST traversal.
    pub(in crate::visitor) fn program_shadows_module_require(&self, program: &Program<'_>) -> bool {
        program.body.iter().any(|statement| match statement {
            Statement::ImportDeclaration(decl) if !decl.import_kind.is_type() => {
                decl.specifiers.iter().flatten().any(|spec| match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(named) => {
                        !named.import_kind.is_type() && named.local.name == REQUIRE
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(default_spec) => {
                        default_spec.local.name == REQUIRE
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        ns.local.name == REQUIRE
                    }
                })
            }
            Statement::TSImportEqualsDeclaration(decl) => {
                !decl.import_kind.is_type() && decl.id.name == REQUIRE
            }
            Statement::FunctionDeclaration(func) => {
                !func.declare && func.id.as_ref().is_some_and(|id| id.name == REQUIRE)
            }
            Statement::ClassDeclaration(class) => {
                !class.declare && class.id.as_ref().is_some_and(|id| id.name == REQUIRE)
            }
            Statement::VariableDeclaration(decl) => self.var_decl_shadows_module_require(decl),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSImportEqualsDeclaration(decl) => {
                    !decl.import_kind.is_type() && decl.id.name == REQUIRE
                }
                Declaration::FunctionDeclaration(func) => {
                    !func.declare && func.id.as_ref().is_some_and(|id| id.name == REQUIRE)
                }
                Declaration::ClassDeclaration(class) => {
                    !class.declare && class.id.as_ref().is_some_and(|id| id.name == REQUIRE)
                }
                Declaration::VariableDeclaration(decl) => {
                    self.var_decl_shadows_module_require(decl)
                }
                _ => false,
            },
            _ => false,
        })
    }

    fn var_decl_shadows_module_require(&self, decl: &VariableDeclaration<'_>) -> bool {
        if decl.declare {
            return false;
        }
        decl.declarations.iter().any(|declarator| {
            self.this_file_require_binding(declarator) != Some(REQUIRE)
                && declarator
                    .id
                    .get_binding_identifiers()
                    .iter()
                    .any(|id| id.name == REQUIRE)
        })
    }

    /// Whether `expr` is a `require` function of this file: the inline call,
    /// or a binding of that call with any name.
    pub(super) fn is_this_file_require(&self, expr: &Expression<'_>) -> bool {
        match expr.get_inner_expression() {
            Expression::Identifier(id) => self.is_require_alias(id.name.as_str()),
            inner => {
                is_this_file_create_require_call(inner, |name| self.is_create_require_alias(name))
            }
        }
    }

    /// Whether `callee` is a real module `require` function at the current
    /// scope: a proven `createRequire` binding/call of this file, or an
    /// unshadowed `require` identifier.
    pub(in crate::visitor) fn is_unshadowed_module_require_callee(
        &self,
        callee: &Expression<'_>,
    ) -> bool {
        if self.is_this_file_require(callee) {
            return true;
        }
        if !matches!(
            callee.get_inner_expression(),
            Expression::Identifier(ident) if ident.name == REQUIRE
        ) {
            return false;
        }
        let local_non_ambient =
            self.local_declaration_names.contains(REQUIRE) && !self.opaque_loads.ambient_require;
        !self.nested_scope_shadows(REQUIRE)
            && !self.is_catch_param_name(REQUIRE)
            && !local_non_ambient
    }

    fn is_require_load_callee(&self, callee: &Expression<'_>) -> bool {
        matches!(callee, Expression::Identifier(ident) if ident.name == REQUIRE)
            || self.is_this_file_require(callee)
    }

    /// Whether `callee` loads a module for a source that is not a string
    /// literal. A local binding named `require`, such as a parameter or a
    /// helper function, is not the module loader.
    fn is_unknown_source_load_callee(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(ident) if ident.name == REQUIRE => {
                self.is_this_file_require(callee)
                    || !(self.nested_scope_shadows(REQUIRE)
                        || (self.local_declaration_names.contains(REQUIRE)
                            && !self.opaque_loads.ambient_require))
            }
            Expression::StaticMemberExpression(member) => {
                member.property.name == REQUIRE
                    && matches!(
                        member.object.get_inner_expression(),
                        Expression::Identifier(object)
                            if matches!(object.name.as_str(), "module" | "globalThis" | "global")
                    )
            }
            _ => self.is_this_file_require(callee),
        }
    }

    /// The call and the specifier when `init` is a load with a string literal.
    pub(super) fn try_extract_require<'a, 'b>(
        &self,
        init: &'b Expression<'a>,
    ) -> Option<(&'b CallExpression<'a>, Cow<'b, str>)> {
        let Expression::CallExpression(call) = init else {
            return None;
        };
        let Some(Argument::StringLiteral(lit)) = call.arguments.first() else {
            return None;
        };
        self.is_require_load_callee(&call.callee)
            .then(|| (&**call, lit.value.text()))
    }

    pub(super) fn record_bare_require_call(&mut self, expr: &CallExpression<'_>) {
        let Some(first) = expr.arguments.first() else {
            return;
        };
        let Argument::StringLiteral(lit) = first else {
            // A `require` call gives no edge and no pattern for a source that
            // is not a string literal, so the call can load any module.
            let data = first
                .as_expression()
                .is_some_and(super::visit_dynamic_imports::loads_data_file);
            if !data && self.is_unknown_source_load_callee(&expr.callee) {
                self.mark_opaque_module_load(expr.span);
            }
            return;
        };
        if !self.handled_require_spans.contains(&expr.span)
            && self.is_require_load_callee(&expr.callee)
        {
            self.require_calls.push(RequireCallInfo {
                source: lit.value.text().into_owned(),
                span: expr.span,
                source_span: lit.span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_type_only: false,
            });
        }
    }

    /// Record the declarators of `var` as declarations of the nested scope.
    ///
    /// A nested `require` from `createRequire(<this file>)` resolves from the
    /// same file as the module `require`, so it is not a shadow. Another base,
    /// such as `createRequire(join(dir, 'x.json'))`, stays a shadow. The same
    /// binding with another name stays a declaration of its scope, and the
    /// scope also records it as a `require` function.
    pub(super) fn record_nested_scope_declarators(&mut self, var: &VariableDeclaration<'_>) {
        for declarator in &var.declarations {
            let require_binding = self.this_file_require_binding(declarator);
            if require_binding == Some(REQUIRE) {
                continue;
            }
            self.record_nested_declaration_names(declarator.id.get_binding_identifiers());
            let catch_depth = self.catch_scope_depth();
            if let Some(name) = require_binding
                && self.namespace_depth == 0
                && let Some(scope) = self.scoped_require_aliases.last_mut()
            {
                scope.insert(name.to_string(), catch_depth);
            }
        }
    }
}
