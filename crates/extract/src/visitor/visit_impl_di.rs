//! Framework DI and Angular render-entry capture.

use crate::visitor::VisitorFlags;
use oxc_ast::ast::*;

use crate::js_text::JsText;
use crate::visitor::{ImportPresenceFlags, join_dot};
use fallow_types::extract::{DiFramework, DiKeySite, DiRole};

use super::{
    ModuleInfoExtractor, angular_inject_is_optional, angular_param_inject_token,
    angular_param_is_optional, object_has_any_key, then_callback_member_class,
};

/// The methods of the runed `Context` class that return the context value, with
/// the number of arguments of a call.
pub(in crate::visitor) const CONTEXT_READS: [(&str, usize); 3] =
    [("get", 0), ("getOr", 1), ("set", 1)];

/// Whether `method` returns the value of a runed `Context`.
pub(in crate::visitor) fn is_context_read(method: &str) -> bool {
    CONTEXT_READS.iter().any(|(name, _)| *name == method)
}

/// The dotted callee of a call that can read a runed `Context`, such as
/// `Ctx.get` for `Ctx.get()`. The argument count excludes most other calls,
/// such as `map.get(key)`.
pub(in crate::visitor) fn context_read_callee(call: &CallExpression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let Expression::Identifier(object) = &member.object else {
        return None;
    };
    let method = member.property.name.as_str();
    CONTEXT_READS
        .contains(&(method, call.arguments.len()))
        .then(|| join_dot(object.name.as_str(), method))
}

/// `Ctx` and the value in `Ctx.set(value)`. The `set` method of a runed
/// `Context` returns its argument.
fn setter_argument<'e, 'a>(expr: &'e Expression<'a>) -> Option<(&'e str, &'e Expression<'a>)> {
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    let Expression::StaticMemberExpression(callee) = &call.callee else {
        return None;
    };
    let Expression::Identifier(context) = &callee.object else {
        return None;
    };
    let [argument] = call.arguments.as_slice() else {
        return None;
    };
    let value = argument.as_expression()?.get_inner_expression();
    (callee.property.name == "set").then(|| (context.name.as_str(), value))
}

impl ModuleInfoExtractor {
    /// The Svelte API returns its type argument directly. Other generic
    /// functions can return a wrapper or an unrelated value.
    pub(super) fn svelte_context_type(&self, init: &Expression<'_>) -> Option<String> {
        if !self.has_import_flag(crate::visitor::ImportPresenceFlags::HAS_SVELTE) {
            return None;
        }
        let Expression::CallExpression(call) = init else {
            return None;
        };
        if call.arguments.len() != 1 || !self.is_module_or_function_runtime_scope() {
            return None;
        }
        let [ty] = call.type_arguments.as_ref()?.params.as_slice() else {
            return None;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return None;
        };
        let name = callee.name.as_str();
        if self.nested_binding_shadows(name) || !self.imports_for_local(name).any(|import| {
            !import.is_type_only
                && import.source == "svelte"
                && matches!(import.imported_name(), super::ImportedName::Named(api) if api == "getContext")
        }) {
            return None;
        }
        super::extract_type_reference_name(ty)
    }

    /// Record a Svelte store binding, `$store` value alias, Svelte context read,
    /// or Pinia store for a variable declarator.
    pub(super) fn record_svelte_and_store_bindings(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if let BindingPattern::BindingIdentifier(id) = &declarator.id {
            let store_targets = self.svelte_store_types(declarator, init);
            if !store_targets.is_empty() {
                self.insert_svelte_store_bindings(id.name.as_str(), store_targets);
                return;
            }
            if let Some(dollar_store) = self.svelte_dollar_store_alias(init) {
                self.insert_class_binding_target_if_absent(id.name.to_string(), dollar_store);
                return;
            }
            if decl.kind == VariableDeclarationKind::Const
                && let Some(class) = self.svelte_context_type(init)
            {
                self.insert_scoped_class_binding_target(id.name.to_string(), class);
                return;
            }
        }
        self.record_pinia_store(declarator, init);
    }

    pub(super) fn insert_svelte_store_binding(&mut self, binding: String, target: String) {
        self.svelte_store_bindings.insert(binding.clone());
        self.insert_class_binding_target(binding, target);
    }

    fn insert_svelte_store_bindings(&mut self, binding: &str, targets: Vec<String>) {
        let mut iter = targets.into_iter();
        let Some(primary) = iter.next() else {
            return;
        };
        self.insert_svelte_store_binding(binding.to_owned(), primary);
        let extras: Vec<String> = iter.collect();
        if !extras.is_empty() {
            let entry = self
                .receiver_alias_alternatives
                .entry(binding.to_owned())
                .or_default();
            for extra in extras {
                if !entry.contains(&extra) {
                    entry.push(extra);
                }
            }
        }
    }

    /// Extract a local `$store` alias (`const q = $queue`) when `queue` is an
    /// imported binding or has a known class target. The alias holds the
    /// unwrapped value `T`, not the store wrapper, so it is not added to
    /// `svelte_store_bindings`.
    fn svelte_dollar_store_alias(&self, init: &Expression<'_>) -> Option<String> {
        let Expression::Identifier(id) = super::unwrap_static_expr(init) else {
            return None;
        };
        let store_name = id.name.as_str().strip_prefix('$')?;
        if store_name.is_empty() || store_name.starts_with('$') {
            return None;
        }
        if self.has_imported_local(store_name) || self.binding_target_names.contains_key(store_name)
        {
            Some(id.name.to_string())
        } else {
            None
        }
    }

    /// Extract the class types held by a Svelte store (`svelte/store`):
    /// `Writable<Queue | null>`, `Readable<Queue | null>`,
    /// `writable<Queue | null>(null)`, `readable<Queue | null>(...)`,
    /// `derived<..., Queue | null>(...)`, `writable(new Queue())`, or
    /// conditional/logical store initializers (`cond ? writable<T>(null) : store`).
    fn svelte_store_types(
        &self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) -> Vec<String> {
        if let Some(type_annotation) = declarator.type_annotation.as_deref()
            && let Some(class) = self.svelte_store_annotation_type(&type_annotation.type_annotation)
        {
            return vec![class];
        }
        let mut direct_classes = Vec::new();
        let mut branch_aliases = Vec::new();
        let mut has_store_call = false;
        self.collect_svelte_store_expr_targets(
            init,
            false,
            &mut direct_classes,
            &mut branch_aliases,
            &mut has_store_call,
        );
        if !has_store_call {
            return Vec::new();
        }
        let mut out = direct_classes;
        for alias in branch_aliases {
            if !out.contains(&alias) {
                out.push(alias);
            }
        }
        out
    }

    fn collect_svelte_store_expr_targets(
        &self,
        expr: &Expression<'_>,
        in_branch: bool,
        direct_classes: &mut Vec<String>,
        branch_aliases: &mut Vec<String>,
        has_store_call: &mut bool,
    ) {
        match super::unwrap_static_expr(expr) {
            Expression::ConditionalExpression(cond) => {
                self.collect_svelte_store_expr_targets(
                    &cond.consequent,
                    true,
                    direct_classes,
                    branch_aliases,
                    has_store_call,
                );
                self.collect_svelte_store_expr_targets(
                    &cond.alternate,
                    true,
                    direct_classes,
                    branch_aliases,
                    has_store_call,
                );
            }
            Expression::LogicalExpression(logical)
                if matches!(
                    logical.operator,
                    LogicalOperator::Or | LogicalOperator::Coalesce
                ) =>
            {
                self.collect_svelte_store_expr_targets(
                    &logical.left,
                    true,
                    direct_classes,
                    branch_aliases,
                    has_store_call,
                );
                self.collect_svelte_store_expr_targets(
                    &logical.right,
                    true,
                    direct_classes,
                    branch_aliases,
                    has_store_call,
                );
            }
            Expression::CallExpression(call) => {
                if let Some(class) = self.svelte_store_call_type(call) {
                    *has_store_call = true;
                    if !direct_classes.contains(&class) {
                        direct_classes.push(class);
                    }
                }
            }
            Expression::Identifier(id) if in_branch => {
                let name = id.name.as_str();
                if self.svelte_store_bindings.contains(name) {
                    *has_store_call = true;
                }
                if let Some(super::BindingTarget::Class(target)) =
                    self.binding_target_names.get(name)
                {
                    if !direct_classes.contains(target) {
                        direct_classes.push(target.clone());
                    }
                } else if self.has_imported_local(name) {
                    branch_aliases.push(name.to_owned());
                }
            }
            _ => {}
        }
    }

    fn svelte_store_call_type(&self, call: &CallExpression<'_>) -> Option<String> {
        if !self.has_import_flag(ImportPresenceFlags::HAS_SVELTE_STORE) {
            return None;
        }
        let store_fn = self.svelte_store_callee_name(&call.callee)?;
        if let Some(type_args) = call.type_arguments.as_deref() {
            let ty = if store_fn == "derived" {
                type_args.params.last()
            } else {
                type_args.params.first()
            };
            if let Some(class) = ty.and_then(super::extract_type_reference_name) {
                return Some(class);
            }
        }
        if matches!(store_fn, "writable" | "readable")
            && let Some(first_arg) = call.arguments.first().and_then(Argument::as_expression)
            && let Some(class) = super::constructed_class_name(first_arg)
        {
            return Some(class.to_string());
        }
        None
    }

    pub(super) fn svelte_store_annotation_type(&self, ty: &TSType<'_>) -> Option<String> {
        if !self.has_import_flag(ImportPresenceFlags::HAS_SVELTE_STORE) {
            return None;
        }
        let ty = match ty {
            TSType::TSParenthesizedType(paren) => &paren.type_annotation,
            other => other,
        };
        let TSType::TSTypeReference(type_ref) = ty else {
            return None;
        };
        let is_store_type = match &type_ref.type_name {
            TSTypeName::IdentifierReference(id) => {
                self.imports_for_local(id.name.as_str()).any(|import| {
                    import.source == "svelte/store"
                        && matches!(
                            import.imported_name(),
                            super::ImportedName::Named(name) if matches!(name, "Writable" | "Readable")
                        )
                })
            }
            TSTypeName::QualifiedName(qualified) => {
                let TSTypeName::IdentifierReference(ns) = &qualified.left else {
                    return None;
                };
                matches!(qualified.right.name.as_str(), "Writable" | "Readable")
                    && self.imports_for_local(ns.name.as_str()).any(|import| {
                        import.source == "svelte/store"
                            && matches!(import.imported_name(), super::ImportedName::Namespace)
                    })
            }
            TSTypeName::ThisExpression(_) => false,
        };
        if !is_store_type {
            return None;
        }
        let inner = type_ref.type_arguments.as_deref()?.params.first()?;
        super::extract_type_reference_name(inner)
    }

    fn svelte_store_callee_name(&self, callee: &Expression<'_>) -> Option<&'static str> {
        match callee {
            Expression::Identifier(id) => {
                self.imports_for_local(id.name.as_str()).find_map(|import| {
                    if import.is_type_only || import.source != "svelte/store" {
                        return None;
                    }
                    match import.imported_name() {
                        super::ImportedName::Named("writable") => Some("writable"),
                        super::ImportedName::Named("readable") => Some("readable"),
                        super::ImportedName::Named("derived") => Some("derived"),
                        _ => None,
                    }
                })
            }
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(ns) = &member.object else {
                    return None;
                };
                let api = match member.property.name.as_str() {
                    "writable" => "writable",
                    "readable" => "readable",
                    "derived" => "derived",
                    _ => return None,
                };
                let is_store_ns = self.imports_for_local(ns.name.as_str()).any(|import| {
                    !import.is_type_only
                        && import.source == "svelte/store"
                        && matches!(import.imported_name(), super::ImportedName::Namespace)
                });
                is_store_ns.then_some(api)
            }
            _ => None,
        }
    }

    /// Collect the top-level locals that hold `new Context()` from `runed`. A
    /// class can use a context that the module declares after it.
    pub(super) fn record_program_runed_contexts(&mut self, program: &Program<'_>) {
        let constructors: Vec<&str> = program
            .body
            .iter()
            .filter_map(|statement| match statement {
                Statement::ImportDeclaration(import) if import.source.value == "runed" => {
                    import.specifiers.as_ref()
                }
                _ => None,
            })
            .flatten()
            .filter_map(|specifier| match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier)
                    if specifier.imported.name() == "Context" =>
                {
                    Some(specifier.local.name.as_str())
                }
                _ => None,
            })
            .collect();
        if constructors.is_empty() {
            return;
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
                if let BindingPattern::BindingIdentifier(id) = &declarator.id
                    && let Some(Expression::NewExpression(new_expr)) = declarator
                        .init
                        .as_ref()
                        .map(Expression::get_inner_expression)
                    && let Expression::Identifier(callee) = &new_expr.callee
                    && constructors.contains(&callee.name.as_str())
                {
                    self.runed_context_locals.insert(id.name.to_string());
                }
            }
        }
    }

    /// The public members of `class`. A static method that puts a new instance
    /// into a runed context, such as `return Ctx.set(new Self())`, returns that
    /// instance.
    pub(in crate::visitor) fn class_members(
        &self,
        class: &Class<'_>,
        is_angular_class: bool,
    ) -> Vec<crate::MemberInfo> {
        let mut members =
            super::extract_class_members(class, is_angular_class, self.heritage_objects());
        if !self.is_module_scope() {
            return members;
        }
        for element in &class.body.body {
            if let ClassElement::MethodDefinition(method) = element
                && method.r#static
                && self.returns_instance_through_context(class, method)
                && let Some(name) = method.key.static_name()
                && let Some(member) = members
                    .iter_mut()
                    .find(|member| member.is_static && name == member.name.as_str())
            {
                member.is_instance_returning_static = true;
            }
        }
        members
    }

    /// Whether the last statement of `method` is `return Ctx.set(new Self())`.
    /// One instance can go into two contexts: `A.set(B.set(new Self()))`.
    ///
    /// `Ctx` is a runed context of this module or an import. The module of an
    /// import is not known here, and an imported object whose `set` returns a
    /// different object is rare.
    fn returns_instance_through_context(
        &self,
        class: &Class<'_>,
        method: &MethodDefinition<'_>,
    ) -> bool {
        let Some(body) = method.value.body.as_ref() else {
            return false;
        };
        let Some(Statement::ReturnStatement(ret)) = body.statements.last() else {
            return false;
        };
        let Some(mut expr) = ret.argument.as_ref().map(Expression::get_inner_expression) else {
            return false;
        };
        let mut contexts = 0;
        while let Some((context, value)) = setter_argument(expr) {
            if !(self.runed_context_locals.contains(context) || self.has_imported_local(context))
                || super::visit_factory_returns::formal_params_bind_identifier(
                    &method.value.params,
                    context,
                )
                || super::visit_factory_returns::statements_declare_identifier(
                    &body.statements,
                    context,
                )
            {
                return false;
            }
            contexts += 1;
            expr = value;
        }
        let class_name = class.id.as_ref().map(|id| id.name.as_str());
        contexts > 0 && crate::visitor::helpers::is_self_construction_expression(expr, class_name)
    }

    /// Whether `name` can be a runed `Context`: an import, or a local of a
    /// module that imports `runed`. Each other `x.get()` stays out of the
    /// factory candidates, which have a limit for each module.
    pub(super) fn can_hold_runed_context(&self, name: &str) -> bool {
        self.has_import_flag(ImportPresenceFlags::HAS_RUNED) || self.imports_factory_local(name)
    }

    /// Record a context object or a pair of context functions that declares its
    /// value type. Each function that gives the value then counts as a factory
    /// of that type:
    ///
    /// - `const Ctx = new Context<T>('key')` with `Context` from `runed` gives
    ///   `Ctx.get()`, `Ctx.getOr(fallback)` and `Ctx.set(value)`.
    /// - `const [getT, setT] = createContext<T>()` from `svelte` gives `getT()`
    ///   and `setT(value)`.
    /// - `const Ctx = createContext<T>(...)` from `react` gives `useContext(Ctx)`
    ///   and `use(Ctx)`.
    /// - `const Key: InjectionKey<T> = Symbol()` with `InjectionKey` from `vue`
    ///   or `@vue/runtime-core` gives `inject(Key)`.
    pub(super) fn record_typed_context(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if !self.is_module_scope() {
            return;
        }
        let init = super::unwrap_static_expr(init);
        if let BindingPattern::BindingIdentifier(id) = &declarator.id
            && let Some(value_type) = self.vue_injection_key_type(declarator)
        {
            self.typed_context_keys.insert(id.name.to_string());
            self.strict_factory_return_functions
                .insert(id.name.to_string(), value_type.clone());
            self.factory_return_functions
                .insert(id.name.to_string(), value_type);
            return;
        }
        let readers: Vec<String> = match (&declarator.id, init) {
            (BindingPattern::BindingIdentifier(id), Expression::NewExpression(new_expr))
                if matches!(&new_expr.callee, Expression::Identifier(callee)
                    if self.is_named_import_from(callee.name.as_str(), "runed", "Context")) =>
            {
                CONTEXT_READS
                    .iter()
                    .map(|(method, _)| join_dot(id.name.as_str(), method))
                    .collect()
            }
            (BindingPattern::ArrayPattern(pair), Expression::CallExpression(call))
                if matches!(&call.callee, Expression::Identifier(callee)
                    if self.is_named_import_from(callee.name.as_str(), "svelte", "createContext")) =>
            {
                pair.elements
                    .iter()
                    .take(2)
                    .filter_map(ArrayPatternElement::as_binding_pattern)
                    .filter_map(BindingPattern::get_identifier_name)
                    .map(|name| name.to_string())
                    .collect()
            }
            (BindingPattern::BindingIdentifier(id), Expression::CallExpression(call))
                if self.is_react_api_callee(&call.callee, "createContext") =>
            {
                self.typed_context_keys.insert(id.name.to_string());
                vec![id.name.to_string()]
            }
            _ => return,
        };
        let type_arguments = match init {
            Expression::NewExpression(new_expr) => new_expr.type_arguments.as_deref(),
            Expression::CallExpression(call) => call.type_arguments.as_deref(),
            _ => None,
        };
        let Some(value_type) = type_arguments
            .and_then(|arguments| arguments.params.first())
            .and_then(super::extract_type_reference_name)
        else {
            return;
        };
        for reader in readers {
            self.strict_factory_return_functions
                .insert(reader.clone(), value_type.clone());
            self.factory_return_functions
                .insert(reader, value_type.clone());
        }
    }

    /// The class name from `const Key: InjectionKey<T> = ...` where `InjectionKey`
    /// is imported from `vue` or `@vue/runtime-core`.
    fn vue_injection_key_type(&self, declarator: &VariableDeclarator<'_>) -> Option<String> {
        let annotation = declarator.type_annotation.as_deref()?;
        let TSType::TSTypeReference(type_ref) = &annotation.type_annotation else {
            return None;
        };
        let is_vue_key = match &type_ref.type_name {
            TSTypeName::IdentifierReference(ident) => {
                let name = ident.name.as_str();
                self.imports_for_local(name).any(|import| {
                    matches!(import.source.as_str(), "vue" | "@vue/runtime-core")
                        && matches!(import.imported_name(), super::ImportedName::Named(n) if n == "InjectionKey")
                })
            }
            TSTypeName::QualifiedName(qualified) if qualified.right.name == "InjectionKey" => {
                matches!(&qualified.left, TSTypeName::IdentifierReference(ns)
                if self.imports_for_local(ns.name.as_str()).any(|import| {
                    matches!(import.source.as_str(), "vue" | "@vue/runtime-core")
                        && matches!(import.imported_name(), super::ImportedName::Namespace)
                }))
            }
            _ => false,
        };
        if !is_vue_key {
            return None;
        }
        type_ref
            .type_arguments
            .as_deref()?
            .params
            .first()
            .and_then(super::extract_type_reference_name)
    }

    /// Whether `callee` is `<api>` or `React.<api>` imported from `react`.
    fn is_react_api_callee(&self, callee: &Expression<'_>, api: &str) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(ident) => {
                let name = ident.name.as_str();
                !self.nested_scope_shadows(name) && self.is_named_import_from(name, "react", api)
            }
            Expression::StaticMemberExpression(member) if member.property.name == api => {
                let Expression::Identifier(obj) = member.object.get_inner_expression() else {
                    return false;
                };
                let name = obj.name.as_str();
                !self.nested_scope_shadows(name)
                    && self.imports_for_local(name).any(|import| {
                        !import.is_type_only
                            && import.source == "react"
                            && matches!(
                                import.imported_name(),
                                super::ImportedName::Default | super::ImportedName::Namespace
                            )
                    })
            }
            _ => false,
        }
    }

    /// Whether `callee` is `inject` imported from `vue` or `@vue/runtime-core`.
    fn is_vue_inject_callee(&self, callee: &Expression<'_>) -> bool {
        let Expression::Identifier(ident) = callee.get_inner_expression() else {
            return false;
        };
        let name = ident.name.as_str();
        !self.nested_scope_shadows(name)
            && (self.is_named_import_from(name, "vue", "inject")
                || self.is_named_import_from(name, "@vue/runtime-core", "inject"))
    }

    /// The context key binding read by React `useContext(Key)` / `use(Key)` or
    /// Vue `inject(Key)`. Returns the key name (`Key` or `ns.Key`) so the call
    /// flows through the same factory-return credit path as direct factory calls.
    pub(in crate::visitor) fn typed_context_key_callee(
        &self,
        call: &CallExpression<'_>,
    ) -> Option<String> {
        let is_reader = if call.arguments.len() == 1 {
            self.is_react_api_callee(&call.callee, "useContext")
                || self.is_react_api_callee(&call.callee, "use")
                || self.is_vue_inject_callee(&call.callee)
        } else if matches!(call.arguments.len(), 2 | 3) {
            self.is_vue_inject_callee(&call.callee)
        } else {
            false
        };
        if !is_reader {
            return None;
        }
        let key_expr = call
            .arguments
            .first()?
            .as_expression()?
            .get_inner_expression();
        match key_expr {
            Expression::Identifier(ident) => {
                let name = ident.name.as_str();
                (!self.factory_import_is_shadowed(name)).then(|| name.to_string())
            }
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(obj) = member.object.get_inner_expression() else {
                    return None;
                };
                let obj_name = obj.name.as_str();
                (self.is_active_namespace_binding(obj_name)
                    && !self.namespace_like_binding_is_shadowed(obj_name))
                .then(|| join_dot(obj_name, member.property.name.as_str()))
            }
            _ => None,
        }
    }

    /// Classify a call as a framework DI provide / inject site, gating each
    /// named-callee form on its import provenance. The app-level
    /// `*.provide(KEY, value)` member form is FN-preferring (no provenance gate),
    /// since a captured provide can only suppress a finding, never create one.
    fn classify_di_call_site(&self, expr: &CallExpression<'_>) -> Option<(DiFramework, DiRole)> {
        match &expr.callee {
            Expression::Identifier(callee) => {
                if !self.import_index.has_di_import() {
                    return None;
                }
                let name = callee.name.as_str();
                if self.nested_scope_shadows(name) {
                    None
                } else if name == "provide"
                    && (self.is_named_import_from(name, "vue", "provide")
                        || self.is_named_import_from(name, "@vue/runtime-core", "provide"))
                {
                    Some((DiFramework::Vue, DiRole::Provide))
                } else if name == "inject"
                    && (self.is_named_import_from(name, "vue", "inject")
                        || self.is_named_import_from(name, "@vue/runtime-core", "inject"))
                {
                    Some((DiFramework::Vue, DiRole::Inject))
                } else if name == "setContext"
                    && self.is_named_import_from(name, "svelte", "setContext")
                {
                    Some((DiFramework::Svelte, DiRole::Provide))
                } else if name == "getContext"
                    && self.is_named_import_from(name, "svelte", "getContext")
                {
                    Some((DiFramework::Svelte, DiRole::Inject))
                } else if name == "inject"
                    && self.is_named_import_from(name, "@angular/core", "inject")
                {
                    Some((DiFramework::Angular, DiRole::Inject))
                } else {
                    None
                }
            }
            Expression::StaticMemberExpression(member)
                if member.property.name == "provide" && expr.arguments.len() == 2 =>
            {
                Some((DiFramework::Vue, DiRole::Provide))
            }
            _ => None,
        }
    }

    pub(super) fn record_di_key_site(&mut self, expr: &CallExpression<'_>) {
        let Some((framework, role)) = self.classify_di_call_site(expr) else {
            return;
        };

        // Angular `inject(TOKEN, { optional: true })`: an optional inject is
        // designed to be unprovided (it returns null), so it is never a dead
        // link. Drop the site entirely. Other frameworks have no such 2nd-arg
        // shape, so this check is Angular-only.
        if framework == DiFramework::Angular
            && role == DiRole::Inject
            && angular_inject_is_optional(expr)
        {
            return;
        }

        let Some(first) = expr.arguments.first() else {
            return;
        };
        match first {
            Argument::Identifier(ident) if !self.nested_scope_shadows(ident.name.as_str()) => {
                self.di_key_sites.push(DiKeySite {
                    key_local: ident.name.to_string(),
                    role,
                    framework,
                    span_start: expr.span.start,
                });
            }
            Argument::StringLiteral(_) => {}
            Argument::TemplateLiteral(t) if t.expressions.is_empty() => {}
            _ => {
                if role == DiRole::Provide {
                    self.flags = self.flags.with(VisitorFlags::HAS_DYNAMIC_PROVIDE);
                }
            }
        }
    }

    /// Record an Angular `@Inject(TOKEN)` constructor-parameter decorator as a
    /// `(Angular, Inject)` `DiKeySite` keyed on the TOKEN identifier. Abstains
    /// when the same parameter also carries an `@Optional()` decorator.
    pub(super) fn record_angular_param_inject(&mut self, param: &FormalParameter<'_>) {
        if param.decorators.is_empty() {
            return;
        }
        let is_named_import = |local: &str, source: &str, imported: &str| {
            self.is_named_import_from(local, source, imported)
        };
        if angular_param_is_optional(param, &is_named_import) {
            return;
        }
        let token = param
            .decorators
            .iter()
            .find_map(|decorator| angular_param_inject_token(decorator, &is_named_import));
        let Some(token) = token else {
            return;
        };
        self.di_key_sites.push(DiKeySite {
            key_local: token.to_string(),
            role: DiRole::Inject,
            framework: DiFramework::Angular,
            span_start: param.span.start,
        });
    }

    /// Record Angular provider wiring as `(Angular, Provide)` DI sites from an
    /// object literal. Dynamic provider shapes set the project-wide provide
    /// abstain because they may supply any token.
    pub(super) fn record_angular_provider_object(&mut self, obj: &ObjectExpression<'_>) {
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                continue;
            };
            if p.key.static_name().is_some_and(|name| name == "providers")
                && let Expression::ArrayExpression(arr) = &p.value
                && arr
                    .elements
                    .iter()
                    .any(|elem| matches!(elem, ArrayExpressionElement::SpreadElement(_)))
            {
                self.flags = self.flags.with(VisitorFlags::HAS_DYNAMIC_PROVIDE);
            }
        }

        if !object_has_any_key(obj, &["useClass", "useValue", "useFactory", "useExisting"]) {
            return;
        }
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                continue;
            };
            if !p.key.static_name().is_some_and(|name| name == "provide") {
                continue;
            }
            match &p.value {
                Expression::Identifier(ident)
                    if !self.nested_scope_shadows(ident.name.as_str()) =>
                {
                    self.di_key_sites.push(DiKeySite {
                        key_local: ident.name.to_string(),
                        role: DiRole::Provide,
                        framework: DiFramework::Angular,
                        span_start: p.span.start,
                    });
                }
                _ => {
                    self.flags = self.flags.with(VisitorFlags::HAS_DYNAMIC_PROVIDE);
                }
            }
        }
    }

    /// Flag `importProvidersFrom(...)` / `makeEnvironmentProviders(...)` calls
    /// as a project-wide provide abstain: both build an opaque provider bundle
    /// that can supply any token.
    pub(super) fn record_angular_dynamic_providers(&mut self, expr: &CallExpression<'_>) {
        if !self.has_import_flag(crate::visitor::ImportPresenceFlags::HAS_ANGULAR) {
            return;
        }
        let Expression::Identifier(callee) = &expr.callee else {
            return;
        };
        let name = callee.name.as_str();
        if (name == "importProvidersFrom"
            && self.is_named_import_from(name, "@angular/core", "importProvidersFrom"))
            || (name == "makeEnvironmentProviders"
                && self.is_named_import_from(name, "@angular/core", "makeEnvironmentProviders"))
        {
            self.flags = self.flags.with(VisitorFlags::HAS_DYNAMIC_PROVIDE);
        }
    }

    /// Drop `di_key_sites` whose key is a module-scope const bound to a string
    /// literal (string identity, abstain). Run at finalize so a const declared
    /// after the inject/provide call is still resolved.
    pub(in crate::visitor) fn finalize_di_key_sites(&mut self) {
        if self.string_keyed_di_consts.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.di_key_sites);
        self.di_key_sites = sites
            .into_iter()
            .filter(|site| !self.string_keyed_di_consts.contains(&site.key_local))
            .collect();
    }

    /// Capture Angular route / bootstrap component class references from an
    /// object property. These are render-equivalent entry points the Angular
    /// `unrendered-component` detector abstains on.
    pub(super) fn record_angular_entry_component_refs(&mut self, prop: &ObjectProperty<'_>) {
        let Some(key) = prop.key.static_name() else {
            return;
        };
        match &*key.text() {
            "component" => {
                if let Expression::Identifier(ident) = &prop.value {
                    self.angular_entry_component_refs
                        .push(ident.name.to_string());
                }
            }
            "loadComponent" => {
                if let Some(name) = then_callback_member_class(&prop.value) {
                    self.angular_entry_component_refs.push(name);
                }
            }
            "bootstrap" => {
                if let Expression::ArrayExpression(arr) = &prop.value {
                    for elem in &arr.elements {
                        if let ArrayExpressionElement::Identifier(ident) = elem {
                            self.angular_entry_component_refs
                                .push(ident.name.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Flag a dynamic Angular component render (`*.createComponent(...)` or a
    /// bare `createComponent(...)`). This drives the Angular
    /// `unrendered-component` detector's project-wide abstain.
    pub(super) fn record_angular_dynamic_component_render(&mut self, expr: &CallExpression<'_>) {
        let is_create_component = match &expr.callee {
            Expression::StaticMemberExpression(member) => {
                member.property.name.as_str() == "createComponent"
            }
            Expression::Identifier(ident) => ident.name.as_str() == "createComponent",
            _ => false,
        };
        if is_create_component {
            self.flags = self.flags.with(VisitorFlags::HAS_DYNAMIC_COMPONENT_RENDER);
        }
    }

    /// Capture the bootstrapped component class from `bootstrapApplication(Foo,
    /// ...)` (the standalone Angular bootstrap entry).
    pub(super) fn record_angular_bootstrap_call(&mut self, expr: &CallExpression<'_>) {
        let Expression::Identifier(callee) = &expr.callee else {
            return;
        };
        if callee.name.as_str() != "bootstrapApplication" {
            return;
        }
        if let Some(Argument::Identifier(ident)) = expr.arguments.first() {
            self.angular_entry_component_refs
                .push(ident.name.to_string());
        }
    }

    /// Check whether `decorator` is an Angular metadata decorator (`@Component`,
    /// `@NgModule`, `@Directive`, or `@Pipe`). When so, record the spans of its
    /// `imports`, `declarations`, and `exports` properties so identifier
    /// references inside them are excluded from runtime value-use tracking.
    pub(super) fn enter_angular_metadata_decorator(&mut self, decorator: &Decorator<'_>) -> bool {
        let Expression::CallExpression(call) = &decorator.expression else {
            return false;
        };
        let Expression::Identifier(id) = &call.callee else {
            return false;
        };
        if !matches!(
            id.name.as_str(),
            "Component" | "NgModule" | "Directive" | "Pipe"
        ) {
            return false;
        }
        if let Some(Argument::ObjectExpression(obj)) = call.arguments.first() {
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else {
                    continue;
                };
                if p.key.static_name().is_some_and(|key| {
                    matches!(key.as_str(), Some("imports" | "declarations" | "exports"))
                }) {
                    self.angular_metadata_registration_prop_spans.insert(p.span);
                }
            }
        }
        true
    }

    pub(super) fn walk_object_property_with_angular_metadata(&mut self, prop: &ObjectProperty<'_>) {
        let in_angular_metadata_reg = !self.angular_metadata_registration_prop_spans.is_empty()
            && self
                .angular_metadata_registration_prop_spans
                .contains(&prop.span);
        if in_angular_metadata_reg {
            self.angular_metadata_registration_depth += 1;
        }
        oxc_ast_visit::walk::walk_object_property(self, prop);
        if in_angular_metadata_reg {
            self.angular_metadata_registration_depth -= 1;
        }
    }

    pub(super) fn walk_decorator_with_angular_metadata(&mut self, decorator: &Decorator<'_>) {
        let is_angular_meta = self.enter_angular_metadata_decorator(decorator);
        if is_angular_meta {
            self.angular_decorator_depth += 1;
        }
        oxc_ast_visit::walk::walk_decorator(self, decorator);
        if is_angular_meta {
            self.angular_decorator_depth -= 1;
        }
    }

    /// Track runtime value references in Angular modules outside `imports`,
    /// `declarations`, and `exports` metadata so `unrendered-component` can
    /// distinguish dialog/drawer value uses from metadata-only registrations.
    pub(super) fn record_angular_value_reference(&mut self, ident: &IdentifierReference<'_>) {
        if self.ts_type_depth > 0 || self.angular_metadata_registration_depth > 0 {
            return;
        }
        if !self.has_import_flag(ImportPresenceFlags::HAS_ANGULAR)
            && self.angular_metadata_registration_prop_spans.is_empty()
        {
            return;
        }
        let name = ident.name.as_str();
        if !self.angular_non_metadata_value_refs.contains(name) {
            self.angular_non_metadata_value_refs
                .insert(name.to_string());
        }
        if self.angular_decorator_depth == 0
            && !self.angular_outside_decorator_value_refs.contains(name)
        {
            self.angular_outside_decorator_value_refs
                .insert(name.to_string());
        }
    }

    /// Finalize `angular_metadata_only_refs` for imported bindings that have no
    /// runtime value reference outside Angular metadata, and credit same-file
    /// `@Component` classes referenced as values outside Angular decorators.
    pub(in crate::visitor) fn finalize_angular_metadata_refs(&mut self) {
        if !self.has_import_flag(ImportPresenceFlags::HAS_ANGULAR)
            && self.angular_metadata_registration_prop_spans.is_empty()
        {
            return;
        }
        let mut metadata_only: Vec<String> = Vec::new();
        for import in &self.imports {
            if import.is_type_only {
                continue;
            }
            let local = import.local_name();
            if local.is_empty() || self.angular_non_metadata_value_refs.contains(local) {
                continue;
            }
            metadata_only.push(local.to_string());
        }
        metadata_only.sort();
        metadata_only.dedup();
        self.angular_metadata_only_refs = metadata_only;

        for component in &self.angular_component_selectors {
            if self
                .angular_outside_decorator_value_refs
                .contains(&component.class_name)
            {
                self.angular_entry_component_refs
                    .push(component.class_name.clone());
            }
        }
    }
}
