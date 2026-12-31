//! Scope-local binding state helpers for the visitor implementation.

use crate::visitor::{VisitorFlags, WalkOrderClass};
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_semantic::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::js_text::JsText;
use crate::template_usage::StaticSinkValue;
use fallow_types::extract::{SanitizerScope, SinkLiteralValue};

use super::super::helpers::{array_element_type_from_type, map_value_type_from_type};
use super::super::{ModuleInfoExtractor, ScopedFactoryLocal, SecurityPathSinkBinding};
use super::visit_constant_bindings::{LocalBinding, LocalConstValue};
use super::{sink_literal_value, static_sink_literal_to_string, unwrap_static_expr};

/// The longest string, in bytes, that a module binding or a folded template
/// literal keeps as a static sink literal.
///
/// Sink checks read short values such as a URL, a hash name or a shell
/// command. Without a cap, a chain of template literals that each read the
/// previous binding twice doubles the value at each declaration, and each
/// read of a binding copies its value again. A longer value is
/// [`StaticSinkValue::Long`]: it stays static, but its text is not kept.
const MAX_STATIC_SINK_LITERAL_BYTES: usize = 16 * 1024;

/// `value`, or [`StaticSinkValue::Long`] when it is a string past
/// [`MAX_STATIC_SINK_LITERAL_BYTES`].
pub(super) fn capped_static_sink_value(value: SinkLiteralValue) -> StaticSinkValue {
    match value {
        SinkLiteralValue::String(text) if text.len() > MAX_STATIC_SINK_LITERAL_BYTES => {
            StaticSinkValue::Long
        }
        value => StaticSinkValue::Known(value),
    }
}

#[derive(Default)]
struct FunctionVarRootCollector {
    roots: FxHashSet<String>,
}

impl<'a> Visit<'a> for FunctionVarRootCollector {
    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        if declaration.kind.is_var() {
            self.roots.extend(
                declaration
                    .declarations
                    .iter()
                    .flat_map(|declarator| declarator.id.get_binding_identifiers())
                    .map(|id| id.name.to_string()),
            );
        }
    }

    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _expression: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _class: &Class<'a>) {}

    fn visit_ts_namespace_declaration(&mut self, _declaration: &TSNamespaceDeclaration<'a>) {}

    fn visit_ts_external_module_declaration(
        &mut self,
        _declaration: &TSExternalModuleDeclaration<'a>,
    ) {
    }

    fn visit_ts_global_declaration(&mut self, _declaration: &TSGlobalDeclaration<'a>) {}
}

/// Whether a nested binding initialized with `expr` provably holds no class
/// instance: a primitive, a function, or an array or object literal built
/// only from such values. A type assertion can name a class, so it gives no
/// proof.
fn expression_holds_no_instance(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::ParenthesizedExpression(paren) => {
            expression_holds_no_instance(&paren.expression)
        }
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ClassExpression(_) => true,
        Expression::ArrayExpression(array) => array.elements.iter().all(|element| {
            element
                .as_expression()
                .is_some_and(expression_holds_no_instance)
        }),
        Expression::ObjectExpression(object) => {
            object.properties.iter().all(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    expression_holds_no_instance(&property.value)
                }
                ObjectPropertyKind::MethodProperty(_) => true,
                ObjectPropertyKind::SpreadProperty(_) => false,
            })
        }
        _ => false,
    }
}

/// Whether a binding annotated with `ty` provably holds no class instance: a
/// primitive, a literal or function type, or an array or union built only from
/// such types. TypeScript types are structural, so a class instance satisfies
/// a named type or a type literal with matching members. Neither gives proof.
fn type_holds_no_instance(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSStringKeyword(_)
        | TSType::TSNumberKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSBigIntKeyword(_)
        | TSType::TSSymbolKeyword(_)
        | TSType::TSNullKeyword(_)
        | TSType::TSUndefinedKeyword(_)
        | TSType::TSVoidKeyword(_)
        | TSType::TSNeverKeyword(_)
        | TSType::TSLiteralType(_)
        | TSType::TSTemplateLiteralType(_)
        | TSType::TSFunctionType(_) => true,
        TSType::TSParenthesizedType(paren) => type_holds_no_instance(&paren.type_annotation),
        TSType::TSArrayType(array) => type_holds_no_instance(&array.element_type),
        TSType::TSUnionType(union) => union.types.iter().all(type_holds_no_instance),
        _ => false,
    }
}

/// Whether a nested declarator binds a value that provably holds no class
/// instance, through its type annotation or its initializer.
fn declarator_holds_no_instance(declarator: &VariableDeclarator<'_>) -> bool {
    if let Some(annotation) = declarator.type_annotation.as_deref() {
        return type_holds_no_instance(&annotation.type_annotation);
    }
    declarator
        .init
        .as_ref()
        .is_some_and(expression_holds_no_instance)
}

impl ModuleInfoExtractor {
    pub(super) fn is_module_scope(&self) -> bool {
        self.block_depth == 0 && self.function_depth == 0 && self.namespace_depth == 0
    }

    /// Module-scope object literal `const` names for a class heritage check,
    /// or `None` in a nested scope, where a local binding can shadow them. A
    /// heritage call that takes one of them takes data, not a class to mix in.
    pub(in crate::visitor) fn heritage_objects(&self) -> Option<&FxHashSet<String>> {
        self.is_module_scope()
            .then_some(&self.module_plain_object_consts)
    }

    /// Record a module-scope `const` binding and its initializer.
    pub(in crate::visitor) fn record_module_const_values(
        &mut self,
        name: &str,
        init: &Expression<'_>,
    ) {
        self.record_static_package_values(name, init);
        self.record_package_resolution_const(name, init);
        if super::super::helpers::is_object_literal_initializer(init) {
            self.module_plain_object_consts.insert(name.to_string());
        }
    }

    pub(in crate::visitor) fn record_local_declaration_name(&mut self, name: &str) {
        self.local_declaration_names.insert(name.to_string());
    }

    pub(in crate::visitor) fn is_module_or_function_runtime_scope(&self) -> bool {
        self.namespace_depth == 0
    }

    /// Whether the root of `object` names a nested binding that provably holds
    /// no class instance. `binding_target_names` is module-flat, so a read of
    /// such a shadow must not resolve through the class binding of the same
    /// name in an outer or sibling scope.
    pub(in crate::visitor) fn class_binding_root_is_shadowed(&self, object: &str) -> bool {
        let root = object.split_once('.').map_or(object, |(root, _)| root);
        if self.this_result_local_is_shadowed(root) {
            return true;
        }
        if self.shadowed_reads.is_module_alias(root) && self.nested_scope_shadows(root) {
            return true;
        }
        self.nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(root))
            .and_then(|index| self.scoped_non_instance_bindings.get(index))
            .is_some_and(|scope| scope.contains(root))
    }

    /// Whether a read of `object` at this point of the walk must not resolve
    /// through a class binding: its root is a nested shadow, or the read is
    /// at module scope and only a nested scope declares the class binding of
    /// its root (issue #4603). Call it only during the walk: the finalize
    /// pass runs at depth zero.
    pub(in crate::visitor) fn walk_read_is_shadowed(&self, object: &str) -> bool {
        let root = object.split_once('.').map_or(object, |(root, _)| root);
        self.class_binding_root_is_shadowed(object)
            || (self.is_module_scope() && self.shadowed_reads.is_nested_only(root))
    }

    /// Record the nested declarators of `var` that provably hold no class
    /// instance. Call it together with `record_nested_declaration_names`.
    pub(super) fn record_non_instance_declarators(&mut self, var: &VariableDeclaration<'_>) {
        if self.namespace_depth > 0 {
            return;
        }
        let Some(scope) = self.scoped_non_instance_bindings.last_mut() else {
            return;
        };
        for declarator in &var.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && declarator_holds_no_instance(declarator)
            {
                scope.insert(id.name.to_string());
            }
        }
    }

    /// A class binding under the root of `binding` disproves the shadow that
    /// the declaring scope recorded for the root. It also rebinds a `this`
    /// result local with the name of the root in the current frame.
    fn clear_non_instance_binding(&mut self, binding: &str) {
        let root = binding.split_once('.').map_or(binding, |(root, _)| root);
        self.mark_this_result_local_rebound(root);
        if let Some(index) = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(root))
            && let Some(scope) = self.scoped_non_instance_bindings.get_mut(index)
        {
            scope.remove(root);
        }
    }

    /// Record a read of `member` on the name path `object`. A receiver whose
    /// root is a nested shadow keeps its raw access but never resolves through
    /// the module-flat class bindings.
    pub(in crate::visitor) fn push_receiver_member_access(
        &mut self,
        object: String,
        member: String,
    ) {
        let scope = self.receiver_read_scope(&object);
        self.record_passed_on_read(&object);
        self.push_scoped_member_access(crate::MemberAccess { object, member }, scope);
    }

    pub(in crate::visitor) fn receiver_read_scope(
        &self,
        object: &str,
    ) -> super::visit_value_alias::ReceiverReadScope {
        let root = object.split_once('.').map_or(object, |(root, _)| root);
        super::visit_value_alias::ReceiverReadScope {
            class_root: self.class_binding_root_is_shadowed(object),
            // A module alias can follow the function that shadows its name,
            // so the finalize pass decides once it knows every module alias.
            nested_root: self.nested_scope_shadows(root),
            // A nested class binding can follow the read in the walk, so the
            // finalize pass decides once it knows every nested binding.
            module_scope: self.is_module_scope(),
        }
    }

    pub(in crate::visitor) fn push_scoped_member_access(
        &mut self,
        access: crate::MemberAccess,
        scope: super::visit_value_alias::ReceiverReadScope,
    ) {
        let index = self.member_accesses.len();
        let reads = &mut self.shadowed_reads;
        if scope.class_root {
            reads.class_roots.insert(index);
        }
        if scope.nested_root {
            reads.nested_roots.insert(index);
        }
        if scope.module_scope {
            reads.module_scope.insert(index);
        }
        self.member_accesses.push(access);
    }

    pub(in crate::visitor) fn insert_class_binding_target(
        &mut self,
        binding: String,
        target: String,
    ) {
        self.clear_non_instance_binding(&binding);
        self.track_binding_scope(&binding);
        self.save_outer_class(&binding);
        self.walk_order_class_bindings
            .insert(binding.clone(), WalkOrderClass::Known(target.clone()));
        self.last_class_bindings
            .insert(binding.clone(), target.clone());
        let target = super::super::BindingTarget::Class(target);
        self.binding_target_names
            .entry(binding)
            .and_modify(|existing| {
                if *existing != target {
                    *existing = super::super::BindingTarget::Ambiguous;
                }
            })
            .or_insert(target);
    }

    pub(in crate::visitor) fn insert_class_binding_target_if_absent(
        &mut self,
        binding: String,
        target: String,
    ) {
        self.clear_non_instance_binding(&binding);
        self.track_binding_scope(&binding);
        if !self.binding_target_names.contains_key(&binding) {
            self.save_outer_class(&binding);
            self.walk_order_class_bindings
                .entry(binding.clone())
                .or_insert_with(|| WalkOrderClass::Known(target.clone()));
            self.last_class_bindings
                .insert(binding.clone(), target.clone());
        }
        self.binding_target_names
            .entry(binding)
            .or_insert(super::super::BindingTarget::Class(target));
    }

    /// Templates and paths use the first class in the module map. A read
    /// in this scope also needs the class of its own declaration.
    pub(in crate::visitor) fn insert_scoped_class_binding_target(
        &mut self,
        binding: String,
        target: String,
    ) {
        self.clear_non_instance_binding(&binding);
        self.track_binding_scope(&binding);
        self.save_outer_class(&binding);
        // An annotation or a factory can already supply the class of this
        // declaration. A possible store call must keep that class.
        self.walk_order_class_bindings
            .entry(binding.clone())
            .or_insert_with(|| WalkOrderClass::Known(target.clone()));
        if !self.binding_target_names.contains_key(&binding) {
            self.last_class_bindings
                .insert(binding.clone(), target.clone());
        }
        self.binding_target_names
            .entry(binding)
            .or_insert(super::super::BindingTarget::Class(target));
    }

    /// The direct binding scopes already put each `var` in its function
    /// and each lexical declaration in its block. Save the outer class once.
    pub(super) fn save_outer_class(&mut self, binding: &str) {
        let root = binding.split_once('.').map_or(binding, |(root, _)| root);
        if let Some(owner) = self
            .scoped_direct_object_binding_roots
            .iter()
            .rposition(|roots| roots.contains(root))
        {
            self.saved_class_bindings[owner]
                .entry(binding.to_string())
                .or_insert_with(|| self.walk_order_class_bindings.remove(binding));
        }
    }

    fn restore_class_bindings(&mut self) {
        let Some(saved) = self.saved_class_bindings.pop() else {
            return;
        };
        for (name, previous) in saved {
            if let Some(class) = previous {
                self.walk_order_class_bindings.insert(name, class);
            } else {
                self.walk_order_class_bindings.remove(&name);
            }
        }
    }

    /// Track whether only a nested scope declares the class binding
    /// `binding`. Call it before the binding map takes `binding`. An
    /// assignment in a nested scope to an outer name does not declare it. A
    /// `var` in a block of module scope hoists to module scope.
    ///
    /// A module-scope binding with the name of a nested-only binding is
    /// another binding, so it replaces the nested class binding. Otherwise
    /// the module-scope reads resolve through the nested class.
    fn track_binding_scope(&mut self, binding: &str) {
        let hoisted_var = self.function_depth == 0
            && self.namespace_depth == 0
            && self.shadowed_reads.module_vars.contains(binding);
        if self.is_module_scope() || hoisted_var {
            if self.shadowed_reads.nested_only_bindings.remove(binding) {
                self.binding_target_names.remove(binding);
                self.walk_order_class_bindings.remove(binding);
                self.last_class_bindings.remove(binding);
            }
        } else if !binding.contains('.')
            && self.nested_scope_shadows(binding)
            && !self.binding_target_names.contains_key(binding)
        {
            self.shadowed_reads
                .nested_only_bindings
                .insert(binding.to_string());
        }
    }

    pub(super) fn nested_scope_shadows(&self, name: &str) -> bool {
        self.nested_declaration_stack
            .iter()
            .rev()
            .any(|scope| scope.contains(name))
    }

    /// Whether a dotted receiver (`Ns.Class`) starts with an import local that
    /// a nested declaration shadows. The analysis credits `Ns.Class.member`
    /// through the import of `Ns`, so a shadowed root must not emit the access.
    pub(in crate::visitor) fn namespace_import_root_is_shadowed(&self, object: &str) -> bool {
        object.split_once('.').is_some_and(|(root, _)| {
            self.nested_scope_shadows(root)
                && (self.namespace_import_locals.contains(root) || self.has_imported_local(root))
        })
    }

    /// Whether `name` is currently bound to a namespace import, CJS require
    /// namespace, or dynamic `import()` namespace in an active scope.
    pub(in crate::visitor) fn is_active_namespace_binding(&self, name: &str) -> bool {
        self.namespace_import_locals.contains(name)
            || self.module_namespace_binding_names.contains(name)
            || self
                .scoped_namespace_binding_names
                .iter()
                .any(|scope| scope.contains(name))
    }

    pub(in crate::visitor) fn namespace_like_binding_is_shadowed(&self, name: &str) -> bool {
        if let Some(owner) = self
            .scoped_namespace_binding_names
            .iter()
            .rposition(|scope| scope.contains(name))
        {
            return self
                .nested_declaration_stack
                .iter()
                .skip(owner + 1)
                .any(|scope| scope.contains(name));
        }
        if self.module_namespace_binding_names.contains(name)
            || self.namespace_import_locals.contains(name)
            || self.default_import_locals.contains(name)
        {
            return self.nested_scope_shadows(name) || self.is_catch_param_name(name);
        }
        self.namespace_binding_names
            .iter()
            .any(|local| local == name)
    }

    pub(in crate::visitor) fn record_namespace_binding_name(&mut self, name: String) {
        self.namespace_binding_names.push(name.clone());
        if let Some(scope) = self.scoped_namespace_binding_names.last_mut() {
            scope.insert(name);
        } else {
            self.module_namespace_binding_names.insert(name);
        }
    }

    /// Record a namespace binding that an assignment fills, in the scope that
    /// declares the binding rather than the scope of the assignment. A reader
    /// in a sibling function then sees the same binding, not a shadow.
    pub(in crate::visitor) fn record_assigned_namespace_binding_name(&mut self, name: String) {
        self.namespace_binding_names.push(name.clone());
        let declaring_scope = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(&name));
        match declaring_scope.and_then(|index| self.scoped_namespace_binding_names.get_mut(index)) {
            Some(scope) => {
                scope.insert(name);
            }
            None => {
                self.module_namespace_binding_names.insert(name);
            }
        }
    }

    pub(super) fn record_sanitizer_binding(&mut self, name: &str, scope: Option<SanitizerScope>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if self.is_module_scope() {
            self.module_sanitizer_bindings
                .insert(name.to_string(), scope);
            return;
        }
        if let Some(bindings) = self.sanitizer_binding_stack.last_mut() {
            bindings.insert(name.to_string(), scope);
        }
    }

    pub(super) fn record_literal_allowlist_binding(&mut self, name: &str, trusted: bool) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if self.is_module_scope() {
            self.module_literal_allowlist_bindings
                .insert(name.to_string(), trusted);
            return;
        }
        if let Some(bindings) = self.literal_allowlist_binding_stack.last_mut() {
            bindings.insert(name.to_string(), trusted);
        }
    }

    pub(super) fn literal_allowlist_binding(&self, name: &str) -> bool {
        for bindings in self.literal_allowlist_binding_stack.iter().rev() {
            if let Some(trusted) = bindings.get(name) {
                return *trusted;
            }
        }
        self.module_literal_allowlist_bindings
            .get(name)
            .copied()
            .unwrap_or(false)
    }

    pub(super) fn record_static_sink_literal_binding(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        // A string `const` in any scope can also name a dynamic import.
        self.record_const_specifier(decl, declarator, init);
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if !self.is_module_scope() {
            self.record_local_const_value(decl, declarator, init);
            return;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        // A lexical loop head binding at module level is not a module binding.
        if self.local_binding_shadows(id.name.as_str()) {
            return;
        }
        let enum_prefix = static_enum_member_key(id.name.as_str(), "");
        if self.module_static_sink_literals.contains_key(&enum_prefix) {
            self.module_static_sink_literals
                .retain(|key, _| !key.starts_with(&enum_prefix));
        }
        if decl.kind != VariableDeclarationKind::Const {
            self.module_static_sink_literals.remove(id.name.as_str());
            self.module_trusted_path_bindings.remove(id.name.as_str());
            return;
        }
        if self.is_trusted_static_path_expr(init) {
            self.module_trusted_path_bindings
                .insert(id.name.to_string());
        } else {
            self.module_trusted_path_bindings.remove(id.name.as_str());
        }
        if let Some(value) = self.static_sink_value(init) {
            let value = match value {
                StaticSinkValue::Known(value) => capped_static_sink_value(value),
                StaticSinkValue::Long => StaticSinkValue::Long,
            };
            self.module_static_sink_literals
                .insert(id.name.to_string(), value);
        } else {
            self.module_static_sink_literals.remove(id.name.as_str());
        }
    }

    /// Record a string enum member as a module-scope sink literal. The key
    /// `Enum.MEMBER` cannot collide with a plain identifier binding. The marker
    /// key `Enum.` lets a later binding of the same name drop the members.
    pub(in crate::visitor) fn record_static_enum_member_literal(
        &mut self,
        enum_name: &str,
        member_name: &str,
        value: String,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        self.module_static_sink_literals
            .entry(static_enum_member_key(enum_name, ""))
            .or_insert(StaticSinkValue::Known(SinkLiteralValue::Null));
        self.module_static_sink_literals.insert(
            static_enum_member_key(enum_name, member_name),
            capped_static_sink_value(SinkLiteralValue::String(value)),
        );
    }

    fn static_enum_member_value(
        &self,
        object: &Expression<'_>,
        member: &str,
    ) -> Option<StaticSinkValue> {
        let Expression::Identifier(object) = unwrap_static_expr(object) else {
            return None;
        };
        if member.is_empty()
            || self.namespace_depth > 0
            || self.local_binding_shadows(object.name.as_str())
        {
            return None;
        }
        let key = static_enum_member_key(object.name.as_str(), member);
        self.module_static_sink_literals
            .get(&key)
            .or_else(|| self.markup.sink_literal(&key, object.name.as_str()))
            .cloned()
    }

    /// Whether a nested scope declares `name`. The direct object binding roots
    /// also hold catch parameters, loop head bindings, and namespace locals,
    /// which `nested_declaration_stack` does not track.
    pub(super) fn local_binding_shadows(&self, name: &str) -> bool {
        self.nested_scope_shadows(name)
            || self
                .scoped_direct_object_binding_roots
                .iter()
                .any(|roots| roots.contains(name))
    }

    /// The static value of the binding `name`: an equality guard, then the
    /// innermost function or block `const`, then a module binding.
    fn identifier_static_sink_value(&self, name: &str) -> Option<StaticSinkValue> {
        if let Some(value) = self.equality_guard_value(name) {
            return Some(value);
        }
        match self.local_const_binding(name) {
            LocalBinding::Local(Some(LocalConstValue::Static(value))) => {
                return Some(value.clone());
            }
            LocalBinding::Local(_) => return None,
            LocalBinding::NotLocal => {}
        }
        if self.local_binding_shadows(name) {
            return None;
        }
        self.module_static_sink_literals
            .get(name)
            .or_else(|| self.markup.sink_literal(name, name))
            .cloned()
    }

    /// The static value of `expr` with its text, or `None` when `expr` is
    /// not static or is a static string too long to keep.
    pub(super) fn static_sink_literal_value(
        &self,
        expr: &Expression<'_>,
    ) -> Option<SinkLiteralValue> {
        self.static_sink_value(expr)?.known()
    }

    /// The static value of `expr`, also a static string too long to keep, or
    /// `None` when `expr` is not static.
    pub(super) fn static_sink_value(&self, expr: &Expression<'_>) -> Option<StaticSinkValue> {
        if let Some(value) = sink_literal_value(expr) {
            return Some(StaticSinkValue::Known(value));
        }
        match unwrap_static_expr(expr) {
            Expression::Identifier(ident) => self.identifier_static_sink_value(ident.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                self.static_enum_member_value(&member.object, member.property.name.as_str())
            }
            Expression::ComputedMemberExpression(member) => {
                let Expression::StringLiteral(property) = unwrap_static_expr(&member.expression)
                else {
                    return None;
                };
                self.static_enum_member_value(&member.object, &property.value.text())
            }
            Expression::UnaryExpression(unary)
                if unary.operator == UnaryOperator::UnaryNegation
                    || unary.operator == UnaryOperator::UnaryPlus =>
            {
                let SinkLiteralValue::Integer(value) =
                    self.static_sink_literal_value(&unary.argument)?
                else {
                    return None;
                };
                let value = if unary.operator == UnaryOperator::UnaryNegation {
                    value.checked_neg()?
                } else {
                    value
                };
                Some(StaticSinkValue::Known(SinkLiteralValue::Integer(value)))
            }
            Expression::CallExpression(call) => {
                let Expression::Identifier(callee) = &call.callee else {
                    return None;
                };
                if callee.name != "String"
                    || call.arguments.len() != 1
                    || self.nested_scope_shadows(callee.name.as_str())
                    || self.local_declaration_names.contains(callee.name.as_str())
                {
                    return None;
                }
                let arg = call.arguments.first()?.as_expression()?;
                Some(match self.static_sink_value(arg)? {
                    StaticSinkValue::Known(value) => StaticSinkValue::Known(
                        SinkLiteralValue::String(static_sink_literal_to_string(&value)),
                    ),
                    StaticSinkValue::Long => StaticSinkValue::Long,
                })
            }
            Expression::TemplateLiteral(template) => self.static_template_value(template),
            _ => None,
        }
    }

    /// The folded value of a template literal. Once the text passes
    /// [`MAX_STATIC_SINK_LITERAL_BYTES`], the fold stops the copy and only
    /// checks that the other parts are static.
    fn static_template_value(&self, template: &TemplateLiteral<'_>) -> Option<StaticSinkValue> {
        let mut value = String::new();
        let mut long = false;
        for (index, quasi) in template.quasis.iter().enumerate() {
            let cooked = quasi.value.cooked?;
            if !long {
                value.push_str(&cooked.text());
            }
            if let Some(expression) = template.expressions.get(index) {
                match self.static_sink_value(expression)? {
                    StaticSinkValue::Known(part) if !long => {
                        value.push_str(&static_sink_literal_to_string(&part));
                    }
                    StaticSinkValue::Known(_) => {}
                    StaticSinkValue::Long => long = true,
                }
            }
            if value.len() > MAX_STATIC_SINK_LITERAL_BYTES {
                long = true;
                value = String::new();
            }
        }
        Some(if long {
            StaticSinkValue::Long
        } else {
            StaticSinkValue::Known(SinkLiteralValue::String(value))
        })
    }

    pub(super) fn record_risky_regex_binding(&mut self, name: &str, pattern: Option<String>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if self.is_module_scope() {
            self.module_risky_regex_bindings
                .insert(name.to_string(), pattern);
            return;
        }
        if let Some(bindings) = self.risky_regex_binding_stack.last_mut() {
            bindings.insert(name.to_string(), pattern);
        }
    }

    pub(super) fn risky_regex_binding(&self, name: &str) -> Option<&str> {
        for bindings in self.risky_regex_binding_stack.iter().rev() {
            if let Some(pattern) = bindings.get(name) {
                return pattern.as_deref();
            }
        }
        self.module_risky_regex_bindings
            .get(name)
            .and_then(Option::as_deref)
    }

    pub(super) fn record_path_sink_binding(
        &mut self,
        name: &str,
        binding: Option<SecurityPathSinkBinding>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if self.is_module_scope() {
            self.module_path_sink_bindings
                .insert(name.to_string(), binding);
            return;
        }
        if let Some(bindings) = self.path_sink_binding_stack.last_mut() {
            bindings.insert(name.to_string(), binding);
        }
    }

    pub(super) fn path_sink_binding(&self, name: &str) -> Option<SecurityPathSinkBinding> {
        for bindings in self.path_sink_binding_stack.iter().rev() {
            if let Some(binding) = bindings.get(name) {
                return *binding;
            }
        }
        self.module_path_sink_bindings
            .get(name)
            .and_then(|binding| *binding)
    }

    pub(super) fn record_path_relative_binding(&mut self, name: &str, target: Option<String>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if self.is_module_scope() {
            self.module_path_relative_bindings
                .insert(name.to_string(), target);
            return;
        }
        if let Some(bindings) = self.path_relative_binding_stack.last_mut() {
            bindings.insert(name.to_string(), target);
        }
    }

    pub(super) fn path_relative_binding(&self, name: &str) -> Option<&str> {
        for bindings in self.path_relative_binding_stack.iter().rev() {
            if let Some(target) = bindings.get(name) {
                return target.as_deref();
            }
        }
        self.module_path_relative_bindings
            .get(name)
            .and_then(Option::as_deref)
    }

    pub(super) fn sanitizer_scope_for_identifier(&self, name: &str) -> Option<SanitizerScope> {
        for bindings in self.sanitizer_binding_stack.iter().rev() {
            if let Some(scope) = bindings.get(name) {
                return *scope;
            }
        }
        self.module_sanitizer_bindings
            .get(name)
            .and_then(|scope| *scope)
    }

    pub(super) fn record_nested_declaration_names<'a>(
        &mut self,
        declarations: impl IntoIterator<Item = &'a BindingIdentifier<'a>>,
    ) {
        if self.namespace_depth > 0 {
            return;
        }
        let Some(scope) = self.nested_declaration_stack.last_mut() else {
            return;
        };
        scope.extend(declarations.into_iter().map(|id| id.name.to_string()));
    }

    pub(super) fn preseed_nested_declarations(&mut self, statements: &[Statement<'_>]) {
        for statement in statements {
            if let Some(declaration) = statement.as_declaration() {
                self.record_nested_declaration(declaration);
                self.record_passed_on_declaration(declaration);
            }
        }
    }

    /// Record the `var` names that hoist to module scope, also from a block,
    /// and the module locals whose declaration does not show the value.
    /// An SFC or Astro file visits each script with one extractor, so the
    /// names of every script add up.
    pub(super) fn record_module_vars<'a>(
        &mut self,
        statements: &oxc_allocator::Vec<'a, Statement<'a>>,
    ) {
        // A function can read a module binding declared later in the file.
        for statement in statements {
            if let Statement::ExportDeclaration(export) = statement {
                self.record_top_level_declaration_space(&export.declaration);
            } else if let Some(declaration) = statement.as_declaration() {
                self.record_top_level_declaration_space(declaration);
                self.record_passed_on_declaration(declaration);
            }
        }
        self.shadowed_reads
            .module_vars
            .extend(Self::var_binding_roots(statements));
    }

    pub(super) fn var_binding_roots<'a>(
        statements: &oxc_allocator::Vec<'a, Statement<'a>>,
    ) -> FxHashSet<String> {
        let mut collector = FunctionVarRootCollector::default();
        collector.visit_statements(statements);
        collector.roots
    }

    pub(super) fn push_function_declaration_scope(&mut self, params: &FormalParameters<'_>) {
        if let Some(rest) = &params.rest {
            self.record_direct_object_binding_scope_roots(
                rest.rest
                    .argument
                    .get_binding_identifiers()
                    .into_iter()
                    .map(|id| id.name.to_string()),
            );
        }
        if self.namespace_depth > 0 {
            return;
        }

        let mut scope = FxHashSet::default();
        let mut non_instance_scope = FxHashSet::default();
        // Array-typed parameters (`items: Item[]`) mapped to their element class,
        // so a `for...of` loop or `.map`/`.forEach` callback over the parameter in
        // the function body credits the item's member accesses onto the class.
        // Recorded here (before the body walk) rather than in
        // `visit_formal_parameter`: at param-visit time the function-body scoped
        // frame is not yet pushed, so a top-level function's array params would be
        // silently dropped. See issue #1793.
        let mut array_element_scope: FxHashMap<String, String> = FxHashMap::default();
        let mut map_value_scope: FxHashMap<String, String> = FxHashMap::default();
        for param in &params.items {
            scope.extend(
                param
                    .pattern
                    .get_binding_identifiers()
                    .into_iter()
                    .map(|id| id.name.to_string()),
            );
            if let BindingPattern::BindingIdentifier(id) = &param.pattern
                && let Some(type_annotation) = param.type_annotation.as_deref()
                && type_holds_no_instance(&type_annotation.type_annotation)
            {
                non_instance_scope.insert(id.name.to_string());
            }
            if let BindingPattern::BindingIdentifier(id) = &param.pattern
                && let Some(type_annotation) = param.type_annotation.as_deref()
                && let Some(element) =
                    array_element_type_from_type(&type_annotation.type_annotation)
            {
                array_element_scope.insert(id.name.to_string(), element);
            }
            if let BindingPattern::BindingIdentifier(id) = &param.pattern
                && let Some(type_annotation) = param.type_annotation.as_deref()
                && let Some(value) = map_value_type_from_type(&type_annotation.type_annotation)
                && let Some(value) = self.resolve_class_type_param(&value)
            {
                map_value_scope.insert(id.name.to_string(), value);
            }
        }
        if !self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            let sanitizer_scope = scope
                .iter()
                .map(|name| (name.clone(), None))
                .collect::<FxHashMap<_, _>>();
            let allowlist_scope = scope
                .iter()
                .map(|name| (name.clone(), false))
                .collect::<FxHashMap<_, _>>();
            let risky_regex_scope = scope
                .iter()
                .map(|name| (name.clone(), None))
                .collect::<FxHashMap<_, _>>();
            let path_sink_scope = scope
                .iter()
                .map(|name| (name.clone(), None))
                .collect::<FxHashMap<_, _>>();
            let path_relative_scope = scope
                .iter()
                .map(|name| (name.clone(), None))
                .collect::<FxHashMap<_, _>>();
            self.constant_bindings.push_frame();
            self.sanitizer_binding_stack.push(sanitizer_scope);
            self.literal_allowlist_binding_stack.push(allowlist_scope);
            self.risky_regex_binding_stack.push(risky_regex_scope);
            self.path_sink_binding_stack.push(path_sink_scope);
            self.path_relative_binding_stack.push(path_relative_scope);
        }
        let param_sink_bindings = self.collect_parameter_sink_bindings(params);
        self.nested_declaration_stack.push(scope);
        self.const_specifiers.push_frame();
        self.push_scoped_alias_frames_with_sink_bindings(param_sink_bindings);
        self.scoped_non_instance_bindings.push(non_instance_scope);
        self.scoped_import_reloads.push(FxHashSet::default());
        self.scoped_namespace_binding_names
            .push(FxHashSet::default());
        self.scoped_array_binding_element_types
            .push(array_element_scope);
        self.scoped_factory_return_locals.push(FxHashMap::default());
        if let Some(map_scope) = self.scoped_map_binding_value_types.last_mut() {
            map_scope.extend(map_value_scope);
        }
        if !self.literal_keys_inactive() {
            let literal_key_scope = self.parameter_literal_key_scope(params);
            self.literal_keys.stack.push(literal_key_scope);
        }
        self.record_passed_on_parameters(params);
    }

    /// Open the nested scope frames of a block. Outside a namespace only.
    pub(super) fn push_nested_scope_frames(&mut self) {
        self.nested_declaration_stack.push(FxHashSet::default());
        self.const_specifiers.push_frame();
        self.push_scoped_alias_frames();
        self.scoped_non_instance_bindings.push(FxHashSet::default());
        self.scoped_import_reloads.push(FxHashSet::default());
        self.scoped_namespace_binding_names
            .push(FxHashSet::default());
        self.scoped_array_binding_element_types
            .push(FxHashMap::default());
        self.scoped_factory_return_locals.push(FxHashMap::default());
        if !self.literal_keys_inactive() {
            self.literal_keys.stack.push(FxHashMap::default());
        }
        if !self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            self.constant_bindings.push_frame();
            self.sanitizer_binding_stack.push(FxHashMap::default());
            self.literal_allowlist_binding_stack
                .push(FxHashMap::default());
            self.risky_regex_binding_stack.push(FxHashMap::default());
            self.path_sink_binding_stack.push(FxHashMap::default());
            self.path_relative_binding_stack.push(FxHashMap::default());
        }
    }

    /// Close the frames that [`Self::push_nested_scope_frames`] opened.
    pub(super) fn pop_nested_scope_frames(&mut self) {
        self.nested_declaration_stack.pop();
        self.const_specifiers.pop_frame();
        self.pop_scoped_alias_frames();
        self.scoped_non_instance_bindings.pop();
        self.scoped_import_reloads.pop();
        self.scoped_namespace_binding_names.pop();
        self.scoped_array_binding_element_types.pop();
        self.scoped_factory_return_locals.pop();
        if !self.literal_keys_inactive() {
            self.literal_keys.stack.pop();
        }
        if !self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            self.constant_bindings.pop_frame();
            self.sanitizer_binding_stack.pop();
            self.literal_allowlist_binding_stack.pop();
            self.risky_regex_binding_stack.pop();
            self.path_sink_binding_stack.pop();
            self.path_relative_binding_stack.pop();
        }
    }

    /// Record the declaration in a loop head (`for (const s of list)`). A
    /// lexical declaration opens its own frame, which the loop scope owns, so
    /// the loop variable hides an outer binding of the same name. A `var`
    /// joins the current frame. Returns whether a frame was opened; pass it to
    /// [`Self::pop_loop_head_scope`].
    pub(super) fn push_loop_head_scope(
        &mut self,
        declaration: Option<&VariableDeclaration<'_>>,
    ) -> bool {
        let Some(declaration) = declaration else {
            return false;
        };
        if self.namespace_depth > 0 {
            return false;
        }
        let lexical = declaration.kind.is_lexical();
        if lexical {
            self.push_nested_scope_frames();
        }
        self.record_nested_scope_declarators(declaration);
        self.record_non_instance_declarators(declaration);
        lexical
    }

    pub(super) fn pop_loop_head_scope(&mut self, pushed: bool) {
        if pushed {
            self.pop_nested_scope_frames();
        }
    }

    pub(super) fn pop_function_declaration_scope(&mut self) {
        if self.namespace_depth == 0 {
            self.pop_nested_scope_frames();
        }
    }

    pub(super) fn push_direct_object_binding_scope(&mut self, roots: FxHashSet<String>) {
        self.direct_object_binding_generation =
            self.direct_object_binding_generation.saturating_add(1);
        self.scoped_direct_object_binding_roots.push(roots);
        self.saved_class_bindings.push(FxHashMap::default());
        self.scoped_map_binding_value_types
            .push(FxHashMap::default());
        self.scoped_direct_object_binding_targets
            .push(FxHashMap::default());
        self.scoped_direct_object_binding_generations
            .push(FxHashMap::default());
        self.scoped_direct_object_binding_paths_by_root
            .push(FxHashMap::default());
    }

    pub(super) fn push_var_owner_direct_object_binding_scope(&mut self, roots: FxHashSet<String>) {
        self.push_direct_object_binding_scope(roots);
    }

    pub(super) fn pop_direct_object_binding_scope(&mut self) {
        self.direct_object_binding_generation =
            self.direct_object_binding_generation.saturating_add(1);
        self.scoped_direct_object_binding_roots.pop();
        self.restore_class_bindings();
        self.scoped_map_binding_value_types.pop();
        self.scoped_direct_object_binding_targets.pop();
        self.scoped_direct_object_binding_generations.pop();
        self.scoped_direct_object_binding_paths_by_root.pop();
        self.close_this_result_local_frames(self.scoped_direct_object_binding_roots.len());
    }

    pub(super) fn record_direct_object_binding_scope_roots(
        &mut self,
        roots: impl IntoIterator<Item = String>,
    ) {
        if let Some(scope) = self.scoped_direct_object_binding_roots.last_mut() {
            let previous_len = scope.len();
            scope.extend(roots);
            if scope.len() != previous_len {
                self.direct_object_binding_generation =
                    self.direct_object_binding_generation.saturating_add(1);
            }
        }
    }

    pub(super) fn record_node_module_register_url_binding(
        &mut self,
        name: String,
        sources: Vec<String>,
    ) {
        let entry = self
            .node_module_register_url_bindings
            .entry(name)
            .or_default();
        for source in sources {
            if !entry.contains(&source) {
                entry.push(source);
            }
        }
    }

    pub(super) fn node_module_register_url_binding(&self, name: &str) -> Vec<String> {
        self.node_module_register_url_bindings
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    /// Push a lexical type-parameter scope when `type_parameters` declares any
    /// parameters, run `f`, and pop it.
    pub(super) fn with_type_param_scope(
        &mut self,
        type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
        f: impl FnOnce(&mut Self),
    ) {
        let pushed = self.push_type_param_scope(type_parameters);
        f(self);
        if pushed {
            self.active_type_param_scopes.pop();
        }
    }

    pub(super) fn push_type_param_scope(
        &mut self,
        type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
    ) -> bool {
        let Some(params) = type_parameters else {
            return false;
        };
        if params.params.is_empty() {
            return false;
        }
        self.active_type_param_scopes.push(
            params
                .params
                .iter()
                .map(|param| param.name.name.to_string())
                .collect(),
        );
        true
    }

    pub(super) fn pop_type_param_scope(&mut self) {
        self.active_type_param_scopes.pop();
    }

    fn is_active_type_param(&self, name: &str) -> bool {
        self.active_type_param_scopes
            .iter()
            .rev()
            .any(|scope| scope.iter().any(|param| param == name))
    }

    /// Record literal indexed type access (`A['handler']`, `(typeof A)['m']`)
    /// unless the referenced identifier is shadowed by an enclosing type
    /// parameter or value binding.
    pub(super) fn record_ts_indexed_access_type(&mut self, it: &TSIndexedAccessType<'_>) {
        fn indexed_object<'b>(ty: &'b TSType<'b>) -> Option<(&'b str, bool)> {
            match ty {
                TSType::TSParenthesizedType(paren) => indexed_object(&paren.type_annotation),
                TSType::TSTypeReference(type_ref) => match &type_ref.type_name {
                    TSTypeName::IdentifierReference(ident) => Some((ident.name.as_str(), false)),
                    _ => None,
                },
                TSType::TSTypeQuery(query) => match &query.expr_name {
                    TSTypeQueryExprName::IdentifierReference(ident) => {
                        Some((ident.name.as_str(), true))
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        fn collect_literal_index_members<'b>(ty: &'b TSType<'b>, out: &mut Vec<String>) {
            match ty {
                TSType::TSParenthesizedType(paren) => {
                    collect_literal_index_members(&paren.type_annotation, out);
                }
                TSType::TSLiteralType(lit) => {
                    if let TSLiteral::StringLiteral(s) = &lit.literal {
                        out.push(s.value.text().into_owned());
                    }
                }
                TSType::TSUnionType(union) => {
                    for member_ty in &union.types {
                        collect_literal_index_members(member_ty, out);
                    }
                }
                _ => {}
            }
        }
        let Some((object, is_typeof)) = indexed_object(&it.object_type) else {
            return;
        };
        let shadowed = if is_typeof {
            self.nested_scope_shadows(object) || self.is_catch_param_name(object)
        } else {
            self.is_active_type_param(object)
        };
        if shadowed {
            return;
        }
        let mut members = Vec::new();
        collect_literal_index_members(&it.index_type, &mut members);
        for member in members {
            self.member_accesses
                .push(fallow_types::extract::MemberAccess {
                    object: object.to_string(),
                    member,
                });
        }
    }

    pub(super) fn record_ts_mapped_type(&mut self, it: &TSMappedType<'_>) {
        if let TSType::TSTypeReference(type_ref) = &it.constraint
            && let TSTypeName::IdentifierReference(ident) = &type_ref.type_name
        {
            self.push_whole_object_use(ident.name.to_string());
        }
        if let TSType::TSTypeOperatorType(op) = &it.constraint
            && op.operator == TSTypeOperatorOperator::Keyof
            && let TSType::TSTypeQuery(query) = &op.type_annotation
            && let TSTypeQueryExprName::IdentifierReference(ident) = &query.expr_name
        {
            self.push_whole_object_use(ident.name.to_string());
        }
    }

    pub(super) fn record_ts_type_reference(&mut self, it: &TSTypeReference<'_>) {
        if let TSTypeName::IdentifierReference(name) = &it.type_name
            && name.name == "Record"
            && let Some(type_args) = &it.type_arguments
            && let Some(first_arg) = type_args.params.first()
            && let TSType::TSTypeReference(key_ref) = first_arg
            && let TSTypeName::IdentifierReference(key_ident) = &key_ref.type_name
        {
            self.push_whole_object_use(key_ident.name.to_string());
        }
    }

    /// Record a local that holds or can hold a factory result in the current
    /// lexical scope frame so sibling scopes never share bindings.
    pub(super) fn record_scoped_factory_local(
        &mut self,
        local_name: String,
        binding: ScopedFactoryLocal,
    ) {
        if let Some(scope) = self.scoped_factory_return_locals.last_mut() {
            scope.insert(local_name, binding);
        } else {
            self.module_factory_return_locals
                .insert(local_name, binding);
        }
    }

    /// The innermost unshadowed binding of `name` that holds or can hold a
    /// factory result.
    pub(super) fn lexical_factory_local(&self, name: &str) -> Option<&ScopedFactoryLocal> {
        if self.is_catch_param_name(name) {
            return None;
        }
        let owner = self
            .scoped_factory_return_locals
            .iter()
            .rposition(|scope| scope.contains_key(name));
        let Some(owner) = owner else {
            return if self.nested_scope_shadows(name) {
                None
            } else {
                self.module_factory_return_locals.get(name)
            };
        };
        let is_shadowed = self
            .nested_declaration_stack
            .iter()
            .skip(owner + 1)
            .any(|scope| scope.contains(name));
        if is_shadowed {
            return None;
        }
        self.scoped_factory_return_locals[owner].get(name)
    }

    /// Resolve a member read (`s.member` or `s.orders.member`) against the
    /// innermost unshadowed lexical factory binding of `s`.
    pub(super) fn record_scoped_factory_member_access(&mut self, object_name: &str, member: &str) {
        let Some((callee_name, property_path, awaited)) = self.scoped_factory_result(object_name)
        else {
            return;
        };
        if let Some(path) = property_path {
            self.factory_scoped_object_property_accesses.push((
                callee_name,
                path,
                member.to_string(),
                awaited,
            ));
        } else {
            self.factory_unnamed_result_accesses
                .push((callee_name, member.to_string(), awaited));
        }
    }

    /// Resolve an opaque use (`Object.keys(s)`, `{ ...s.orders }`) against the
    /// innermost unshadowed lexical factory binding of `s`.
    pub(super) fn record_scoped_factory_whole_object_use(&mut self, object_name: &str) {
        if let Some(result) = self.scoped_factory_result(object_name) {
            self.factory_scoped_whole_object_uses.push(result);
        }
    }

    /// The callee, the property path and the `await` state of the factory call
    /// that gives `object_name` (`s` or `s.orders`) its value in lexical scope.
    fn scoped_factory_result(&self, object_name: &str) -> Option<(String, Option<String>, bool)> {
        let (root, property_path) = match object_name.split_once('.') {
            Some((root, path)) => (root, Some(path.to_string())),
            None => (object_name, None),
        };
        match self.lexical_factory_local(root)? {
            ScopedFactoryLocal::Call {
                callee_name,
                awaited,
                ..
            } => Some((callee_name.clone(), property_path, *awaited)),
            ScopedFactoryLocal::PassedOn => None,
        }
    }
}

fn static_enum_member_key(enum_name: &str, member_name: &str) -> String {
    format!("{enum_name}.{member_name}")
}

/// The declaration in the head of a `for...of` or `for...in` loop, if any.
pub(super) fn loop_head_declaration<'s, 'a>(
    left: &'s ForStatementLeft<'a>,
) -> Option<&'s VariableDeclaration<'a>> {
    match left {
        ForStatementLeft::VariableDeclaration(declaration) => Some(declaration),
        _ => None,
    }
}

/// The names that a loop head declares with `let`, `const` or `using`. A `var`
/// belongs to the function, so it gives no name.
pub(super) fn lexical_head_names(
    declaration: Option<&VariableDeclaration<'_>>,
) -> FxHashSet<String> {
    declaration
        .filter(|declaration| declaration.kind.is_lexical())
        .into_iter()
        .flat_map(|declaration| &declaration.declarations)
        .flat_map(|declarator| declarator.id.get_binding_identifiers())
        .map(|id| id.name.to_string())
        .collect()
}
