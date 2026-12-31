//! Lightweight lexical scope tracking for role-aware identifier tokenization.
//!
//! Classifies `IdentifierReference` nodes as local (bound by a non-import,
//! non-ambient declaration in a nested lexical scope), module-level (bound by
//! such a declaration at the top of the script), or free (imported, static
//! `require(...)`, ambient `declare`, or global) without running `oxc_semantic`
//! or mutating the shared parsed `Program`.
//!
//! A function or class also binds its own name inside its body, so a recursive
//! call is local.
//!
//! Tracks value and type namespaces separately so a generic type parameter such
//! as `function f<Math>() { return Math.random(); }` never turns the runtime
//! global `Math` into a renameable local. Also records free bindings in the
//! trail so an inner `require(...)`, import, or ambient declaration properly
//! shadows an outer local of the same name.

use oxc_ast::ast::{
    BindingIdentifier, BindingPattern, Declaration, ExportDefaultDeclarationKind, ForStatementInit,
    ForStatementLeft, FormalParameters, ImportDeclaration, ImportDeclarationSpecifier, Statement,
    TSTypeParameterDeclaration, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
};
use rustc_hash::FxHashMap;

use super::token_types::IdentifierRole;
use super::token_visitor::is_static_require_binding_declarator;

/// Flat, allocation-free lexical role map for one namespace (value or type).
///
/// Each entered scope saves a checkpoint into `trail` (`marks.push(trail.len())`).
/// Leaving a scope replays the trail in reverse to restore previous bindings,
/// supporting arbitrary shadowing between the roles.
#[derive(Default)]
struct RoleMap<'a> {
    active: FxHashMap<&'a str, IdentifierRole>,
    trail: Vec<(&'a str, Option<IdentifierRole>)>,
    marks: Vec<usize>,
}

impl<'a> RoleMap<'a> {
    fn enter(&mut self) {
        self.marks.push(self.trail.len());
    }

    fn leave(&mut self) {
        let Some(mark) = self.marks.pop() else {
            return;
        };
        for (name, previous) in self.trail.drain(mark..).rev() {
            match previous {
                Some(role) => {
                    self.active.insert(name, role);
                }
                None => {
                    self.active.remove(name);
                }
            }
        }
    }

    fn declare(&mut self, name: &'a str, is_local: bool) {
        let role = match (is_local, self.marks.len()) {
            (false, _) => IdentifierRole::Free,
            (true, 0 | 1) => IdentifierRole::ModuleLevel,
            (true, _) => IdentifierRole::Local,
        };
        let previous = self.active.insert(name, role);
        self.trail.push((name, previous));
    }

    fn role(&self, name: &str) -> IdentifierRole {
        self.active
            .get(name)
            .copied()
            .unwrap_or(IdentifierRole::Free)
    }
}

/// Dual-namespace lexical scope stack for value and type bindings.
pub(super) struct LocalScopeStack<'a> {
    enabled: bool,
    values: RoleMap<'a>,
    types: RoleMap<'a>,
}

impl Default for LocalScopeStack<'_> {
    fn default() -> Self {
        Self::new(true)
    }
}

impl<'a> LocalScopeStack<'a> {
    /// Create a lexical scope stack. When `enabled` is false, all scope
    /// tracking methods are no-ops so runs that do not inspect
    /// `IdentifierRole` skip scope maps and hoisting pre-scans.
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            values: RoleMap::default(),
            types: RoleMap::default(),
        }
    }

    /// Push a new lexical scope checkpoint.
    #[inline]
    pub(super) fn enter(&mut self) {
        if !self.enabled {
            return;
        }
        self.values.enter();
        self.types.enter();
    }

    /// Pop the innermost lexical scope, restoring all shadowed bindings.
    #[inline]
    pub(super) fn leave(&mut self) {
        if !self.enabled {
            return;
        }
        self.values.leave();
        self.types.leave();
    }

    /// The role of a value reference to `name`. A disabled stack gives `Free`.
    #[inline]
    pub(super) fn value_role(&self, name: &str) -> IdentifierRole {
        self.values.role(name)
    }

    /// The role of a type reference to `name`. A disabled stack gives `Free`.
    #[inline]
    pub(super) fn type_role(&self, name: &str) -> IdentifierRole {
        self.types.role(name)
    }

    /// True when the file declares its own `require`, so a `require(...)` call
    /// is not a CommonJS import.
    #[inline]
    pub(super) fn shadows_require(&self) -> bool {
        self.value_role("require").is_local()
    }

    /// Record a value-only binding in the current scope.
    #[inline]
    pub(super) fn declare_value(&mut self, name: &'a str, is_local: bool) {
        if !self.enabled {
            return;
        }
        self.values.declare(name, is_local);
    }

    /// Record a type-only binding in the current scope.
    #[inline]
    pub(super) fn declare_type(&mut self, name: &'a str, is_local: bool) {
        if !self.enabled {
            return;
        }
        self.types.declare(name, is_local);
    }

    /// Record a dual value+type binding (class, enum, namespace, import).
    #[inline]
    pub(super) fn declare_both(&mut self, name: &'a str, is_local: bool) {
        if !self.enabled {
            return;
        }
        self.values.declare(name, is_local);
        self.types.declare(name, is_local);
    }

    /// Declare all value bindings introduced by a destructuring or identifier pattern.
    pub(super) fn declare_pattern(&mut self, pattern: &BindingPattern<'a>, is_local: bool) {
        if !self.enabled {
            return;
        }
        match pattern {
            BindingPattern::BindingIdentifier(ident) => {
                self.declare_value(ident.name.as_str(), is_local);
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    self.declare_pattern(&prop.value, is_local);
                }
                if let Some(rest) = &obj.rest {
                    self.declare_pattern(&rest.argument, is_local);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for elem in arr
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    self.declare_pattern(elem, is_local);
                }
                if let Some(rest) = &arr.rest {
                    self.declare_pattern(&rest.argument, is_local);
                }
            }
            BindingPattern::AssignmentPattern(assign) => {
                self.declare_pattern(&assign.left, is_local);
            }
        }
    }

    /// Declare all value bindings introduced by a function parameter list.
    pub(super) fn declare_params(&mut self, params: &FormalParameters<'a>, is_local: bool) {
        if !self.enabled {
            return;
        }
        for param in &params.items {
            self.declare_pattern(&param.pattern, is_local);
        }
        if let Some(rest) = &params.rest {
            self.declare_pattern(&rest.rest.argument, is_local);
        }
    }

    /// Declare generic type parameters in the type namespace of the current scope.
    pub(super) fn declare_type_params(
        &mut self,
        type_params: Option<&TSTypeParameterDeclaration<'a>>,
        is_local: bool,
    ) {
        if !self.enabled {
            return;
        }
        if let Some(type_params) = type_params {
            for param in &type_params.params {
                self.declare_type(param.name.name.as_str(), is_local);
            }
        }
    }

    /// Declare bindings from a variable declaration, classifying static
    /// `require('...')` bindings as non-local unless `require` is shadowed.
    pub(super) fn declare_variable_declaration(
        &mut self,
        decl: &VariableDeclaration<'a>,
        is_local: bool,
    ) {
        if !self.enabled {
            return;
        }
        let effective = is_local && !decl.declare;
        for declarator in &decl.declarations {
            self.declare_variable_declarator(declarator, effective);
        }
    }

    fn declare_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>, is_local: bool) {
        let is_cjs_require =
            is_static_require_binding_declarator(declarator) && !self.shadows_require();
        self.declare_pattern(&declarator.id, is_local && !is_cjs_require);
    }

    fn declare_optional_value(
        &mut self,
        is_local: bool,
        ambient: bool,
        id: Option<&BindingIdentifier<'a>>,
    ) {
        if let Some(id) = id {
            self.declare_value(id.name.as_str(), is_local && !ambient);
        }
    }

    fn declare_optional_both(
        &mut self,
        is_local: bool,
        ambient: bool,
        id: Option<&BindingIdentifier<'a>>,
    ) {
        if let Some(id) = id {
            self.declare_both(id.name.as_str(), is_local && !ambient);
        }
    }

    /// Pre-scan statements of a function body, program, static block, or module
    /// block: hoists nested `var` declarations into the current scope, then
    /// declares direct lexical statements.
    pub(super) fn declare_function_or_script_statements(
        &mut self,
        statements: &[Statement<'a>],
        is_local: bool,
    ) {
        if !self.enabled {
            return;
        }
        self.declare_hoisted_vars(statements, is_local);
        self.declare_block_statements(statements, is_local);
    }

    /// Pre-scan direct lexical statements of a block or switch body.
    pub(super) fn declare_block_statements(
        &mut self,
        statements: &[Statement<'a>],
        is_local: bool,
    ) {
        if !self.enabled {
            return;
        }
        for stmt in statements {
            self.declare_statement(stmt, is_local);
        }
    }

    /// Collect function/script-scoped `var` bindings from nested control-flow
    /// blocks without crossing into nested functions, classes, or static blocks.
    fn declare_hoisted_vars(&mut self, statements: &[Statement<'a>], is_local: bool) {
        for stmt in statements {
            self.collect_vars_in_statement(stmt, is_local);
        }
    }

    fn collect_vars_in_statement(&mut self, stmt: &Statement<'a>, is_local: bool) {
        match stmt {
            Statement::VariableDeclaration(decl) if decl.kind == VariableDeclarationKind::Var => {
                self.declare_variable_declaration(decl, is_local);
            }
            Statement::ExportDeclaration(export) => {
                if let Declaration::VariableDeclaration(decl) = &export.declaration
                    && decl.kind == VariableDeclarationKind::Var
                {
                    self.declare_variable_declaration(decl, is_local);
                }
            }
            Statement::BlockStatement(block) => {
                self.declare_hoisted_vars(&block.body, is_local);
            }
            Statement::IfStatement(if_stmt) => {
                self.collect_vars_in_statement(&if_stmt.consequent, is_local);
                if let Some(alt) = &if_stmt.alternate {
                    self.collect_vars_in_statement(alt, is_local);
                }
            }
            Statement::SwitchStatement(stmt) => {
                for case in &stmt.cases {
                    self.declare_hoisted_vars(&case.consequent, is_local);
                }
            }
            Statement::TryStatement(stmt) => {
                self.collect_vars_in_try(stmt, is_local);
            }
            Statement::WithStatement(stmt) => {
                self.collect_vars_in_statement(&stmt.body, is_local);
            }
            Statement::LabeledStatement(stmt) => {
                self.collect_vars_in_statement(&stmt.body, is_local);
            }
            _ => self.collect_vars_in_loop(stmt, is_local),
        }
    }

    fn collect_vars_in_try(&mut self, stmt: &oxc_ast::ast::TryStatement<'a>, is_local: bool) {
        self.declare_hoisted_vars(&stmt.block.body, is_local);
        if let Some(handler) = &stmt.handler {
            self.declare_hoisted_vars(&handler.body.body, is_local);
        }
        if let Some(finalizer) = &stmt.finalizer {
            self.declare_hoisted_vars(&finalizer.body, is_local);
        }
    }

    fn collect_vars_in_loop(&mut self, stmt: &Statement<'a>, is_local: bool) {
        match stmt {
            Statement::ForStatement(for_stmt) => {
                if let Some(ForStatementInit::VariableDeclaration(decl)) = &for_stmt.init
                    && decl.kind == VariableDeclarationKind::Var
                {
                    self.declare_variable_declaration(decl, is_local);
                }
                self.collect_vars_in_statement(&for_stmt.body, is_local);
            }
            Statement::ForInStatement(for_in) => {
                self.collect_vars_in_for_left(&for_in.left, is_local);
                self.collect_vars_in_statement(&for_in.body, is_local);
            }
            Statement::ForOfStatement(for_of) => {
                self.collect_vars_in_for_left(&for_of.left, is_local);
                self.collect_vars_in_statement(&for_of.body, is_local);
            }
            Statement::WhileStatement(stmt) => {
                self.collect_vars_in_statement(&stmt.body, is_local);
            }
            Statement::DoWhileStatement(stmt) => {
                self.collect_vars_in_statement(&stmt.body, is_local);
            }
            _ => {}
        }
    }

    fn collect_vars_in_for_left(&mut self, left: &ForStatementLeft<'a>, is_local: bool) {
        if let ForStatementLeft::VariableDeclaration(decl) = left
            && decl.kind == VariableDeclarationKind::Var
        {
            self.declare_variable_declaration(decl, is_local);
        }
    }

    fn declare_statement(&mut self, stmt: &Statement<'a>, is_local: bool) {
        match stmt {
            Statement::VariableDeclaration(decl) if decl.kind != VariableDeclarationKind::Var => {
                self.declare_variable_declaration(decl, is_local);
            }
            Statement::FunctionDeclaration(func) => {
                self.declare_optional_value(is_local, func.declare, func.id.as_ref());
            }
            Statement::ClassDeclaration(class) => {
                self.declare_optional_both(is_local, class.declare, class.id.as_ref());
            }
            Statement::TSEnumDeclaration(decl) => {
                self.declare_both(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Statement::TSInterfaceDeclaration(decl) => {
                self.declare_type(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Statement::TSTypeAliasDeclaration(decl) => {
                self.declare_type(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Statement::TSNamespaceDeclaration(decl) => {
                self.declare_both(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Statement::ImportDeclaration(import) => {
                self.declare_import(import);
            }
            Statement::TSImportEqualsDeclaration(import) => {
                self.declare_both(import.id.name.as_str(), false);
            }
            Statement::ExportDeclaration(export) => {
                self.declare_declaration(&export.declaration, is_local);
            }
            Statement::ExportDefaultDeclaration(export) => {
                self.declare_export_default(&export.declaration, is_local);
            }
            _ => {}
        }
    }

    fn declare_import(&mut self, import: &ImportDeclaration<'a>) {
        let Some(specifiers) = &import.specifiers else {
            return;
        };
        for spec in specifiers {
            let name = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(s) => s.local.name.as_str(),
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => s.local.name.as_str(),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => s.local.name.as_str(),
            };
            self.declare_both(name, false);
        }
    }

    fn declare_export_default(&mut self, decl: &ExportDefaultDeclarationKind<'a>, is_local: bool) {
        match decl {
            ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                self.declare_optional_value(is_local, func.declare, func.id.as_ref());
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.declare_optional_both(is_local, class.declare, class.id.as_ref());
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(decl) => {
                self.declare_type(decl.id.name.as_str(), is_local && !decl.declare);
            }
            _ => {}
        }
    }

    fn declare_declaration(&mut self, decl: &Declaration<'a>, is_local: bool) {
        match decl {
            Declaration::VariableDeclaration(decl) if decl.kind != VariableDeclarationKind::Var => {
                self.declare_variable_declaration(decl, is_local);
            }
            Declaration::FunctionDeclaration(func) => {
                self.declare_optional_value(is_local, func.declare, func.id.as_ref());
            }
            Declaration::ClassDeclaration(class) => {
                self.declare_optional_both(is_local, class.declare, class.id.as_ref());
            }
            Declaration::TSEnumDeclaration(decl) => {
                self.declare_both(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Declaration::TSInterfaceDeclaration(decl) => {
                self.declare_type(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Declaration::TSTypeAliasDeclaration(decl) => {
                self.declare_type(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Declaration::TSNamespaceDeclaration(decl) => {
                self.declare_both(decl.id.name.as_str(), is_local && !decl.declare);
            }
            Declaration::TSImportEqualsDeclaration(import) => {
                self.declare_both(import.id.name.as_str(), false);
            }
            Declaration::VariableDeclaration(_)
            | Declaration::TSExternalModuleDeclaration(_)
            | Declaration::TSGlobalDeclaration(_) => {}
        }
    }
}
