//! Factory returns, injection tokens, the literal allowlist of mutating
//! calls, and the element and value types of bindings that the visitor
//! records during the walk.

use super::*;
use crate::visitor::VisitorFlags;
use fallow_types::extract::SanitizerScope;

impl ModuleInfoExtractor {
    /// Record a same-file function whose body returns `new Class()` so a later
    /// `const x = <name>()` binding can resolve to that class. Module scope only;
    /// imported / re-exported factory wrappers are out of scope (issue #1441).
    pub(super) fn record_factory_return_function(
        &mut self,
        name: &str,
        input: FactoryReturnFunctionInput<'_, '_>,
    ) {
        if !self.is_module_scope() {
            return;
        }
        let Some(body) = input.body else {
            return;
        };
        // A cross-module factory must hand back the class instance synchronously:
        // an `async` fn returns `Promise<T>` and a generator returns an iterator,
        // so `const x = make(); x.member` would be on the wrong type. Such
        // factories are excluded from the STRICT (cross-module) map; the same-file
        // (loose) maps below are unaffected. See #1441 (Part A).
        let strict_eligible = !input.is_async && !input.is_generator;
        // An `async` factory hands back a promise of the class. It is exported
        // through its own strict map and binds only an awaited call result.
        let returns_promise = input.is_async && !input.is_generator;
        if returns_promise {
            self.promise_factory_functions.insert(name.to_string());
        } else if input.is_generator {
            self.generator_factory_functions.insert(name.to_string());
        }
        // The unanimous proof also covers a body whose only `return new X()`
        // sits in a branch before a final `throw` (issue #5298).
        if let Some(class_name) = function_body_returns_new_class(body)
            .or_else(|| function_body_returns_new_class_unanimous(body))
        {
            // An all-paths-unanimous, non-falling-through proof additionally
            // qualifies this factory for cross-module export (see
            // `strict_factory_return_functions`); the same-file map below keeps
            // the looser last-return semantics.
            if strict_eligible
                && let Some(unanimous_class) = function_body_returns_new_class_unanimous(body)
            {
                self.strict_factory_return_functions
                    .insert(name.to_string(), unanimous_class);
            } else if returns_promise
                && let Some(unanimous_class) = function_body_returns_new_class_unanimous(body)
            {
                self.strict_async_factory_return_functions
                    .insert(name.to_string(), unanimous_class);
            }
            self.factory_return_functions
                .insert(name.to_string(), class_name);
        } else if let Some(returned_id) = function_body_returns_identifier(body, input.params) {
            // The alias is eligible for STRICT promotion only when it returns
            // synchronously and the body cannot fall through to `undefined`. The
            // class is value-proven later in `resolve_factory_return_aliases`.
            if strict_eligible && function_body_is_terminal(body) {
                self.strict_alias_eligible.insert(name.to_string());
                // Collect assignments to the returned id from THIS function's own
                // body (not nested functions), tying the value-proof to the alias
                // function, an assignment in a sibling/unrelated function must not
                // prove it. See #1441 (Part A).
                let mut assignments = Vec::new();
                collect_self_scope_assignments(body.statements(), &returned_id, &mut assignments);
                if !assignments.is_empty() {
                    self.alias_in_body_assignments
                        .insert(name.to_string(), assignments);
                }
            }
            self.factory_return_alias_functions
                .insert(name.to_string(), returned_id);
        } else if strict_eligible
            && let Some(return_type) = input.return_type
            && let Some(class_name) = extract_type_annotation_name(return_type)
        {
            // #1744: no body value-proof (`return registry.get() as Ctrl`), but
            // the function's explicit return-TYPE annotation names a class. Trust
            // the declared contract as a TYPE claim: TypeScript enforces that every
            // return conforms to the annotation, so the returned value IS an
            // instance of that class. This deliberately widens the #1441
            // value-vs-type doctrine (which rejects a returned-IDENTIFIER's
            // variable annotation, `let api: RESTApi`, because an assignment can
            // contradict it) because a FUNCTION return-type annotation is the
            // author's own compiler-checked contract, not a contradictable local.
            // It stays over-credit-safe: the analyze layer credits only when the
            // name resolves to a real class-with-members export, so a wrong
            // annotation (an interface, a primitive, a different class) is a
            // harmless no-op, a false negative at worst, never a false positive.
            self.strict_factory_return_functions
                .insert(name.to_string(), class_name.clone());
            self.factory_return_functions
                .insert(name.to_string(), class_name);
        } else if returns_promise
            && let Some(return_type) = input.return_type
            && let Some(class_name) = return_type_element_name(&return_type.type_annotation)
        {
            // `async function load(): Promise<Gauge>`: the same compiler-checked
            // contract as the sync arm above, for the awaited value.
            self.strict_async_factory_return_functions
                .insert(name.to_string(), class_name.clone());
            self.factory_return_functions
                .insert(name.to_string(), class_name);
        }

        // Object-literal return (`return { orders: factory.ordersPage }`): capture
        // the shape for the object-property member-crediting join. Orthogonal to
        // the single-class arms above (a function returns one or the other), so it
        // is checked unconditionally. Strict (cross-module) eligibility additionally
        // requires a terminal body, so `const ui = createUi()` cannot bind a value
        // the factory only returns on some paths. See issue #1858.
        if self
            .flags
            .contains(VisitorFlags::CAPTURE_FACTORY_PROPERTIES)
            && strict_eligible
            && function_body_is_terminal(body)
        {
            self.prepare_factory_property_observations(input.binding_span, input.params, body);
            self.prepare_factory_result_observation(name, input.binding_span, body);
        }
        let properties = function_body_returns_object_shape(body, input.params, returns_promise);
        if let Some(properties) = &properties {
            if !returned_object_literal_is_final(body) {
                self.changeable_factory_object_shapes
                    .insert(name.to_string());
            }
            let is_strict_eligible = strict_eligible && function_body_is_terminal(body);
            self.factory_return_object_candidates.push(
                crate::visitor::FactoryReturnObjectCandidate {
                    fn_name: name.to_string(),
                    is_strict_eligible,
                    properties: properties.clone(),
                },
            );
        }
        if (strict_eligible || returns_promise)
            && properties.is_none()
            && function_body_is_terminal(body)
        {
            self.record_factory_pass_through(name, body, input.params);
        }
        self.record_factory_binding_producer(name, input, body, properties, returns_promise);
        if strict_eligible
            && (self.strict_factory_return_functions.contains_key(name)
                || self.strict_alias_eligible.contains(name))
            && let Some(callback) =
                self.callback_body_proof(body, input.params.span, input.return_type)
        {
            self.retain_callback_result(name, input.binding_span, callback);
        }
    }

    fn record_factory_pass_through(
        &mut self,
        name: &str,
        body: BodyRef<'_, '_>,
        params: &FormalParameters<'_>,
    ) {
        let pass_through = visit_factory_returns::function_body_returned_call(body)
            .and_then(|(call, awaited)| {
                let reader_root = match call.callee.get_inner_expression() {
                    Expression::Identifier(id) => Some(id.name.as_str()),
                    Expression::StaticMemberExpression(member) => {
                        match member.object.get_inner_expression() {
                            Expression::Identifier(obj) => Some(obj.name.as_str()),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if reader_root.is_some_and(|root| {
                    visit_factory_returns::is_call_root_shadowed_in_body(
                        root,
                        body.statements(),
                        params,
                    )
                }) {
                    return None;
                }
                self.typed_context_key_callee(call)
                    .filter(|callee| {
                        !visit_factory_returns::is_call_root_shadowed_in_body(
                            callee,
                            body.statements(),
                            params,
                        )
                    })
                    .map(|callee| (callee, awaited))
            })
            .or_else(|| function_body_returns_call_of(body, params));
        if let Some((callee, awaited)) = pass_through
            && callee != name
        {
            self.factory_pass_through_functions
                .insert(name.to_string(), callee);
            if awaited {
                self.factory_pass_through_awaits.insert(name.to_string());
            }
        }
    }

    fn record_factory_binding_producer(
        &mut self,
        name: &str,
        input: FactoryReturnFunctionInput<'_, '_>,
        body: BodyRef<'_, '_>,
        properties: Option<Vec<(String, crate::visitor::ObjectPropValueRef)>>,
        returns_promise: bool,
    ) {
        if self
            .flags
            .contains(VisitorFlags::CAPTURE_SUBCLASS_PROVENANCE)
            || self
                .flags
                .contains(VisitorFlags::CAPTURE_FACTORY_PROPERTIES)
        {
            self.record_binding_declaration(name, input.binding_span);
            let result = visit_factory_returns::function_body_returns_new_class_target(body)
                .map(
                    |(target_name, target_reference_span)| crate::visitor::BindingClassProof {
                        builtin_containers: std::sync::Arc::default(),
                        target_name,
                        target_reference_span,
                        requirements: crate::visitor::BindingRequirements::Empty,
                    },
                )
                .or_else(|| {
                    input.return_type.and_then(|annotation| {
                        let (target_name, target_reference_span) = if returns_promise {
                            let (name, origin) =
                                crate::visitor::helpers::return_type_element_target(
                                    &annotation.type_annotation,
                                )?;
                            (name, origin?)
                        } else {
                            (
                                extract_type_annotation_name(annotation)?,
                                crate::visitor::helpers::extract_type_reference_origin(
                                    &annotation.type_annotation,
                                )?,
                            )
                        };
                        Some(crate::visitor::BindingClassProof {
                            builtin_containers: std::sync::Arc::default(),
                            target_name,
                            target_reference_span,
                            requirements: crate::visitor::BindingRequirements::Empty,
                        })
                    })
                });
            let shape = properties
                .into_iter()
                .flatten()
                .filter_map(|(path, value)| {
                    let crate::visitor::ObjectPropValueRef::Class(
                        target_name,
                        Some(target_reference_span),
                    ) = value
                    else {
                        return None;
                    };
                    Some((
                        path,
                        crate::visitor::BindingClassProof {
                            builtin_containers: std::sync::Arc::default(),
                            target_name,
                            target_reference_span,
                            requirements: crate::visitor::BindingRequirements::Empty,
                        },
                    ))
                })
                .collect();
            self.register_binding_producer(
                name,
                crate::visitor::BindingProducer {
                    name: name.to_string(),
                    declaration_span: input.binding_span,
                    result,
                    shape,
                    is_async: input.is_async,
                    is_generator: input.is_generator,
                    is_static_method: false,
                },
            );
        }
    }

    /// Capture `const local = callee(...)` or `const local = await callee(...)`
    /// (bare-identifier callee) as a factory return candidate. `resolve_factory_return_candidates` keeps only those
    /// whose callee is a known same-file `new Class()` factory or an imported
    /// callee (cross-module). See issue #1441.
    ///
    /// Not scope-gated, mirroring the `const n = new Class()` instance binding:
    /// the consumer is commonly inside a setup/composable function, and
    /// `binding_target_names` is module-flat by design.
    pub(super) fn record_factory_return_candidate(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if let BindingPattern::ObjectPattern(pattern) = &declarator.id {
            self.record_static_factory_pattern(pattern, init);
        }
        let Some((callee_name, awaited)) = self.factory_candidate_call(init) else {
            return;
        };

        match &declarator.id {
            // Per-module breadth cap (issue #1843 follow-up): the guard stops
            // recording once at capacity so a pathological bundle cannot grow the
            // candidate set (and its finalize scan) without bound. At capacity the
            // arm falls through to the no-op `_ =>` arm, identical to skipping.
            BindingPattern::BindingIdentifier(id)
                if self.factory_return_candidates.len() < self.factory_candidate_limit() =>
            {
                if self
                    .flags
                    .contains(VisitorFlags::CAPTURE_SUBCLASS_PROVENANCE)
                {
                    let call = match unwrap_static_expr(init) {
                        Expression::AwaitExpression(expression) => {
                            unwrap_static_expr(&expression.argument)
                        }
                        expression => expression,
                    };
                    if let Expression::CallExpression(call) = call
                        && let Expression::Identifier(reference) = &call.callee
                        && let Some(value) = self.capture_binding_producer_call(
                            reference.name.as_str(),
                            reference.span,
                            awaited,
                        )
                    {
                        self.attach_captured_binding_value(id.name.as_str(), value);
                    }
                }
                self.record_scoped_factory_local(
                    id.name.to_string(),
                    crate::visitor::ScopedFactoryLocal::Call {
                        callee_name: callee_name.clone(),
                        awaited,
                        candidate: Some(self.factory_return_candidates.len()),
                    },
                );
                self.factory_local_names.insert(id.name.to_string());
                self.factory_return_candidates
                    .push(crate::visitor::FactoryReturnCandidate {
                        local_name: id.name.to_string(),
                        local_start: id.span.start,
                        callee_name,
                        awaited,
                        property_path: None,
                        is_passed_on: false,
                    });
            }
            // `const { a, b } = useApi()`. The instance is never named, so queue one
            // direct factory-result access per statically named key. Dropping this
            // shape is what reported every member of a destructured factory result
            // as unused.
            BindingPattern::ObjectPattern(pattern) => {
                let Some(keys) = crate::visitor::destructured_static_keys(pattern) else {
                    // A rest element or computed key can read any property.
                    if !awaited {
                        self.factory_whole_object_candidates.push(callee_name);
                    }
                    return;
                };
                let call = match unwrap_static_expr(init) {
                    Expression::AwaitExpression(expression) => {
                        unwrap_static_expr(&expression.argument)
                    }
                    expression => expression,
                };
                let captured = if let Expression::CallExpression(call) = call
                    && let Expression::Identifier(reference) = &call.callee
                {
                    self.capture_binding_producer_call(
                        reference.name.as_str(),
                        reference.span,
                        awaited,
                    )
                } else {
                    None
                };
                self.record_destructured_property_candidates(pattern, &callee_name, awaited);
                for key in keys {
                    if let Some(id) = captured {
                        self.pending_subclass_member_accesses.push(
                            crate::visitor::PendingSubclassMemberAccess {
                                proof: crate::visitor::SubclassAccessProof::Value {
                                    id,
                                    requirements: crate::visitor::BindingRequirements::Empty,
                                },
                                member: key.clone(),
                            },
                        );
                    }
                    self.factory_unnamed_result_accesses
                        .push((callee_name.clone(), key, awaited));
                }
            }
            _ => {}
        }
    }

    /// Record `const { key: local } = callee()` so that a read on `local`
    /// resolves through the `key` property of the factory result (issue
    /// #5298).
    fn record_destructured_property_candidates(
        &mut self,
        pattern: &ObjectPattern<'_>,
        callee_name: &str,
        awaited: bool,
    ) {
        let is_context_read = self.is_context_read_name(callee_name);
        for property in &pattern.properties {
            if self.factory_return_candidates.len() >= self.factory_candidate_limit()
                || (is_context_read && self.context_read_candidates >= MAX_CONTEXT_READ_CANDIDATES)
            {
                return;
            }
            let Some(key) = property.key.static_name() else {
                continue;
            };
            // A default value (`{ key: local = other }`) can replace the
            // property, so only a plain binding is followed.
            let BindingPattern::BindingIdentifier(local) = &property.value else {
                continue;
            };
            self.factory_return_candidates
                .push(crate::visitor::FactoryReturnCandidate {
                    local_name: local.name.to_string(),
                    local_start: local.span.start,
                    callee_name: callee_name.to_string(),
                    awaited,
                    property_path: Some(key.text().into_owned()),
                    is_passed_on: false,
                });
            self.context_read_candidates += usize::from(is_context_read);
        }
    }

    /// The callee of `init` when it is `callee()`, `await callee()`, or a
    /// Svelte `$derived(...)` / `$derived.by(() => ...)` wrapping one, and
    /// whether the call is awaited.
    pub(super) fn factory_call(&self, init: &Expression<'_>) -> Option<(String, bool)> {
        let init = Self::unwrap_svelte_derived_expr(init);
        let (call, awaited) = match init {
            Expression::AwaitExpression(await_expr) => (&await_expr.argument, true),
            _ => (init, false),
        };
        let callee_name = self.factory_call_callee_name(self.class_carrying_init(call))?;
        Some((callee_name, awaited))
    }

    /// Unwrap `$derived(expr)` and `$derived.by(() => expr)` to the inner value
    /// expression. Returns `expr` unchanged for all other shapes.
    pub(super) fn unwrap_svelte_derived_expr<'b, 'a>(
        expr: &'b Expression<'a>,
    ) -> &'b Expression<'a> {
        let unwrapped = unwrap_static_expr(expr);
        let Expression::CallExpression(call) = unwrapped else {
            return expr;
        };
        match &call.callee {
            Expression::Identifier(id) if id.name == "$derived" => call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .map_or(expr, unwrap_static_expr),
            Expression::StaticMemberExpression(member)
                if member.property.name == "by"
                    && matches!(&member.object, Expression::Identifier(id) if id.name == "$derived") =>
            {
                let Some(arg) = call.arguments.first().and_then(Argument::as_expression) else {
                    return expr;
                };
                match unwrap_static_expr(arg) {
                    Expression::ArrowFunctionExpression(arrow) => {
                        if let Some(concise) = arrow.get_expression() {
                            unwrap_static_expr(concise)
                        } else if let ArrowFunctionBody::FunctionBody(block) = &arrow.body
                            && count_returns_in_statements(&block.statements) == 1
                            && let Some(ret) = visit_factory_returns::first_return_arg_in_statements(
                                &block.statements,
                            )
                        {
                            unwrap_static_expr(ret)
                        } else {
                            expr
                        }
                    }
                    Expression::FunctionExpression(func) => {
                        if let Some(body) = func.body.as_deref()
                            && count_returns_in_statements(&body.statements) == 1
                            && let Some(ret) = visit_factory_returns::first_return_arg_in_statements(
                                &body.statements,
                            )
                        {
                            unwrap_static_expr(ret)
                        } else {
                            expr
                        }
                    }
                    _ => expr,
                }
            }
            _ => expr,
        }
    }

    /// The callee of a bare `identifier(...)` call, a typed framework context
    /// reader (`useContext(Key)`, `inject(Key)`), or an unshadowed
    /// `namespace.exportName(...)` call where `namespace` is a proven
    /// namespace import or dynamic-import namespace binding. The read of a
    /// runed context (`Ctx.get()`) also matches. Other object method calls and
    /// call-of-a-call (`f()()`) are never matched.
    pub(super) fn factory_call_callee_name(&self, expression: &Expression<'_>) -> Option<String> {
        let Expression::CallExpression(call) = expression.get_inner_expression() else {
            return None;
        };
        if let Some(key_callee) = self.typed_context_key_callee(call) {
            return Some(key_callee);
        }
        match call.callee.get_inner_expression() {
            Expression::Identifier(callee) => {
                let name = callee.name.as_str();
                (!self.factory_import_is_shadowed(name)).then(|| name.to_string())
            }
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(object) = member.object.get_inner_expression() else {
                    return None;
                };
                let object_name = object.name.as_str();
                if !self.is_active_namespace_binding(object_name)
                    || self.namespace_like_binding_is_shadowed(object_name)
                {
                    return super::visit_di::context_read_callee(call).filter(|_| {
                        self.can_hold_runed_context(object_name)
                            && !self.nested_binding_shadows(object_name)
                    });
                }
                Some(format!("{object_name}.{}", member.property.name))
            }
            _ => None,
        }
    }

    /// Whether a parameter or a nested local hides the import `name`, so that
    /// a call of `name` is not a call of the imported factory. A type-only
    /// import has no value to hide: next to `import type { Store }`, the local
    /// `const { Store } = await import('./store')` is the class. A nested
    /// binding that loads the export again does not hide it.
    pub(super) fn factory_import_is_shadowed(&self, name: &str) -> bool {
        self.nested_binding_replaces_import(name)
            && (self
                .imports_for_local(name)
                .any(|import| !import.is_type_only)
                || self.markup_imports_factory(name))
    }

    /// Whether the innermost nested binding of `name` holds another value than
    /// the import of that name.
    fn nested_binding_replaces_import(&self, name: &str) -> bool {
        self.is_catch_param_name(name)
            || self
                .nested_declaration_stack
                .iter()
                .rposition(|scope| scope.contains(name))
                .and_then(|frame| self.scoped_import_reloads.get(frame))
                .is_some_and(|reloads| !reloads.contains(name))
    }

    /// Record the declarators of `var` that can hold the value of the import
    /// with the same name. The module of the read does not matter, because a
    /// helper can load it.
    pub(super) fn record_import_reloads(&mut self, var: &VariableDeclaration<'_>) {
        if self.namespace_depth > 0 || self.scoped_import_reloads.is_empty() {
            return;
        }
        let mut reloads = Vec::new();
        for declarator in &var.declarations {
            match &declarator.id {
                BindingPattern::BindingIdentifier(id) => {
                    let name = id.name.as_str();
                    let is_reload = match &declarator.init {
                        None => self.imports_property(name, None),
                        Some(init) => loaded_property(init)
                            .is_some_and(|property| self.imports_property(name, Some(property))),
                    };
                    if is_reload {
                        reloads.push(name.to_string());
                    }
                }
                pattern => {
                    let mut reads = Vec::new();
                    property_reads(pattern, &mut reads);
                    for (property, local) in reads {
                        if self.imports_property(&local, Some(&property)) {
                            reloads.push(local);
                        }
                    }
                }
            }
        }
        if let Some(frame) = self.scoped_import_reloads.last_mut() {
            frame.extend(reloads);
        }
    }

    fn imports_property(&self, local: &str, property: Option<&str>) -> bool {
        self.imports_for_local(local).any(|import| {
            if import.is_type_only {
                return false;
            }
            match property {
                None => true,
                Some(property) => match import.imported_name() {
                    ImportedName::Named(name) => name == property,
                    ImportedName::Default => property == "default",
                    _ => false,
                },
            }
        })
    }

    /// Whether `name` in `name.create()` is not the import or class of that
    /// name. A template local has no declaration in the snippet.
    pub(super) fn static_call_root_is_shadowed(&self, name: &str) -> bool {
        self.markup.has_local(name) || self.factory_import_is_shadowed(name)
    }

    /// Whether a nested scope declares `name`. A catch parameter is in no
    /// declaration scope, so it has its own check.
    pub(super) fn nested_binding_shadows(&self, name: &str) -> bool {
        self.nested_scope_shadows(name) || self.is_catch_param_name(name)
    }

    /// Record a class field initialized by a static factory call
    /// (`field = Manager.getInstance()`, `#priv = Manager.getInstance()`).
    pub(super) fn record_property_static_factory_candidate(
        &mut self,
        this_key: &str,
        value: &Expression<'_>,
    ) {
        if let Expression::CallExpression(call) = unwrap_static_expr(value)
            && let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression()
            && let Expression::Identifier(callee_object) = member.object.get_inner_expression()
            && !self.static_call_root_is_shadowed(callee_object.name.as_str())
        {
            self.factory_call_candidates
                .push(crate::visitor::FactoryCallCandidate {
                    local_name: this_key.to_string(),
                    local_start: u32::MAX,
                    callee_object: callee_object.name.to_string(),
                    callee_method: member.property.name.to_string(),
                });
        }
    }

    /// Record `target = [await] callee(...)` as a factory return candidate so a
    /// module `let` assigned in a setup hook credits the factory's class.
    pub(super) fn record_factory_return_assignment(&mut self, expr: &AssignmentExpression<'_>) {
        if expr.operator != AssignmentOperator::Assign {
            return;
        }
        let AssignmentTarget::AssignmentTargetIdentifier(target) = &expr.left else {
            return;
        };
        if self.factory_return_candidates.len() >= self.factory_candidate_limit() {
            return;
        }
        let Some((callee_name, awaited)) = self.factory_candidate_call(&expr.right) else {
            return;
        };
        self.factory_return_candidates
            .push(crate::visitor::FactoryReturnCandidate {
                local_name: target.name.to_string(),
                local_start: target.span.start,
                callee_name,
                awaited,
                property_path: None,
                is_passed_on: false,
            });
    }

    /// The [`Self::factory_call`] of an initializer. Counts a possible context
    /// read toward its own limit, and gives nothing above that limit.
    fn factory_candidate_call(&mut self, init: &Expression<'_>) -> Option<(String, bool)> {
        let (callee_name, awaited) = self.factory_call(init)?;
        if self.is_context_read_name(&callee_name) {
            if self.context_read_candidates >= MAX_CONTEXT_READ_CANDIDATES {
                return None;
            }
            self.context_read_candidates += 1;
        }
        Some((callee_name, awaited))
    }

    /// Whether a factory callee is a possible context read (`Ctx.get`) and not
    /// a function of a namespace import.
    fn is_context_read_name(&self, callee_name: &str) -> bool {
        callee_name.split_once('.').is_some_and(|(object, method)| {
            super::visit_di::is_context_read(method)
                && !self.namespace_import_locals.contains(object)
        })
    }

    /// The most factory candidates of this module. The reads of a possible
    /// context add to the limit, because most of them are not a factory call
    /// and must not take the place of one.
    fn factory_candidate_limit(&self) -> usize {
        MAX_FACTORY_RETURN_CANDIDATES + self.context_read_candidates
    }

    /// Record `const TOKEN = new InjectionToken<Interface>(...)` declarations
    /// so the analyze layer can follow the token's interface type argument to
    /// the classes that `implement` it. Gated on `InjectionToken` being a named
    /// import from `@angular/core` (a same-named local class is ignored). A
    /// token with no type argument carries no interface for the template-chain
    /// bridge, but a tree-shakable token (a `{ factory }` / `{ providedIn }`
    /// second argument) still records a self-provide DI site so the
    /// `unprovided-inject` detector treats it as provided. See issues #920 and
    /// the Angular `unprovided-inject` arm.
    fn record_injection_token(&mut self, name: &str, init: &Expression<'_>) {
        if !self.is_module_scope() {
            return;
        }
        let Expression::NewExpression(new_expr) = init else {
            return;
        };
        let Expression::Identifier(callee) = &new_expr.callee else {
            return;
        };
        if !self.is_named_import_from(callee.name.as_str(), "@angular/core", "InjectionToken") {
            return;
        }

        // A tree-shakable token (`new InjectionToken('x', { factory: () => ... })`
        // or `{ providedIn: 'root' }`) provides itself, so record it as a Provide
        // of its own const name. This makes a self-providing token count as
        // provided even without a `{ provide: TOKEN }` object anywhere.
        if let Some(Argument::ObjectExpression(options)) = new_expr.arguments.get(1)
            && object_has_any_key(options, &["factory", "providedIn"])
        {
            self.di_key_sites.push(DiKeySite {
                key_local: name.to_string(),
                role: DiRole::Provide,
                framework: DiFramework::Angular,
                span_start: new_expr.span.start,
            });
        }

        // Record EVERY `new InjectionToken(...)` declaration so the
        // `unprovided-inject` FP gate recognizes it as a token regardless of its
        // type argument. The interface name (consumed by the #920 template-member
        // bridge in `unused_members.rs`) comes from a type-REFERENCE type argument
        // (`new InjectionToken<Greeter>(...)`); a primitive type argument
        // (`<string>`) or no type argument yields an empty interface, which the
        // bridge harmlessly skips (it credits implementers of a named interface,
        // and no interface is named "").
        let interface_name = new_expr
            .type_arguments
            .as_deref()
            .and_then(|type_arguments| type_arguments.params.first())
            .and_then(|param| match param {
                TSType::TSTypeReference(type_ref) => {
                    type_name_root(&type_ref.type_name).map(|(interface_name, _)| interface_name)
                }
                _ => None,
            })
            .unwrap_or_default();
        self.injection_tokens
            .push((name.to_string(), interface_name));
    }

    pub(super) fn clear_literal_allowlist_on_mutating_member_call(
        &mut self,
        call: &CallExpression<'_>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        if let Expression::StaticMemberExpression(member) = &call.callee
            && let Expression::Identifier(object) = &member.object
            && !matches!(member.property.name.as_str(), "has" | "includes")
            && self.literal_allowlist_binding(&object.name)
        {
            self.record_literal_allowlist_binding(object.name.as_str(), false);
        }
    }

    pub(super) fn svelte_derived_new_class(init: &Expression<'_>) -> Option<String> {
        let Expression::CallExpression(call) = init else {
            return None;
        };
        if !Self::is_svelte_derived_call(call) {
            return None;
        }

        if let Some(expr) = call.arguments.first().and_then(Argument::as_expression)
            && let Expression::NewExpression(new_expr) = expr
            && let Expression::Identifier(callee) = &new_expr.callee
            && !crate::visitor::helpers::is_builtin_constructor(callee.name.as_str())
        {
            return Some(callee.name.to_string());
        }

        crate::visitor::helpers::try_extract_factory_new_class(&call.arguments)
    }

    fn is_svelte_derived_call(call: &CallExpression<'_>) -> bool {
        match &call.callee {
            Expression::Identifier(id) => id.name == "$derived",
            Expression::StaticMemberExpression(member) => {
                member.property.name == "by"
                    && matches!(&member.object, Expression::Identifier(id) if id.name == "$derived")
            }
            _ => false,
        }
    }

    /// Substitute a class type-parameter with its constraint when available.
    pub(super) fn resolve_class_type_param(&self, type_name: &str) -> Option<String> {
        let Some(frame) = self.class_type_param_constraints.last() else {
            return Some(type_name.to_string());
        };
        match frame.get(type_name) {
            Some(Some(constraint)) => Some(constraint.name.clone()),
            Some(None) => None,
            None => Some(type_name.to_string()),
        }
    }

    pub(super) fn resolve_class_type_param_origin(
        &self,
        type_name: &str,
        origin: Option<Span>,
    ) -> Option<Span> {
        match self
            .class_type_param_constraints
            .last()
            .and_then(|frame| frame.get(type_name))
        {
            Some(Some(constraint)) => constraint.reference_span,
            Some(None) => None,
            None => origin,
        }
    }

    /// Recognize `.forEach(...)` on iterables and bind the callback element.
    pub(super) fn bind_iterable_callback_parameter(&mut self, expr: &CallExpression<'_>) {
        let (receiver_expr, method_name) = match &expr.callee {
            Expression::StaticMemberExpression(member) => (&member.object, &member.property.name),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    (&member.object, &member.property.name)
                }
                _ => return,
            },
            _ => return,
        };
        // Array iteration methods whose callback's FIRST parameter is an element.
        // `reduce` / `reduceRight` are excluded because their first callback
        // parameter is the accumulator, not an element. See issue #1707 follow-up.
        if !ITERABLE_ELEMENT_CALLBACK_METHODS.contains(&method_name.as_str()) {
            return;
        }
        let Some(receiver_name) = static_member_object_name(receiver_expr) else {
            return;
        };
        // A `this.<field>()` / `this.<field>` iteration receiver is class-scoped
        // so it matches the same class's qualified query-list key (issue #1821).
        let receiver_name = self.qualify_this_scope(&receiver_name);
        let map_value_type = (method_name == "forEach")
            .then(|| self.map_value_type_for(&receiver_name))
            .flatten();
        let Some(element_type) = map_value_type
            .or_else(|| self.iterable_element_type_for(&receiver_name))
            // `all().forEach((t) => ...)` with `function all(): Table[]` (issue #4313).
            .or_else(|| self.local_call_array_element_type(receiver_expr))
        else {
            return;
        };
        let Some(first_arg) = expr.arguments.first() else {
            return;
        };
        let param_name = match first_arg {
            Argument::ArrowFunctionExpression(arrow) => {
                arrow.params.items.first().and_then(|p| match &p.pattern {
                    BindingPattern::BindingIdentifier(id) => Some((id.name.to_string(), id.span)),
                    _ => None,
                })
            }
            Argument::FunctionExpression(func) => {
                func.params.items.first().and_then(|p| match &p.pattern {
                    BindingPattern::BindingIdentifier(id) => Some((id.name.to_string(), id.span)),
                    _ => None,
                })
            }
            _ => None,
        };
        if let Some((name, declaration_span)) = param_name {
            {
                let proof = self.iteration_binding_class_proof(
                    &receiver_name,
                    iteration_source_reference(receiver_expr),
                );
                self.map_callback_value_bindings.insert(
                    first_arg.span().start,
                    (name, declaration_span, element_type, proof),
                );
            }
        }
    }

    pub(super) fn bind_map_callback_value(&mut self, start: u32) {
        if let Some((binding, declaration_span, class_name, proof)) =
            self.map_callback_value_bindings.remove(&start)
        {
            self.record_binding_declaration(&binding, declaration_span);
            if let Some(proof) = proof {
                self.record_captured_binding_class_proof(&binding, proof);
            }
            self.record_scoped_class_binding(&binding, class_name);
        }
    }

    /// The element class of an iterable receiver, consulting the Angular
    /// query-list map first (`this.items()`) then the general array / reactive
    /// array binding map (`const utils: Util[]`). Reused by the `for...of` and
    /// array-callback iteration-binding paths (issue #1707 follow-up).
    pub(super) fn iterable_element_type_for(&self, receiver_name: &str) -> Option<String> {
        self.iterable_element_types
            .get(receiver_name)
            .or_else(|| self.array_binding_element_types.get(receiver_name))
            .or_else(|| {
                self.scoped_array_binding_element_types
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(receiver_name))
            })
            .cloned()
            .or_else(|| self.binding_iteration_target(receiver_name, false))
            .or_else(|| {
                let map_name = receiver_name.strip_suffix(".values()")?;
                self.map_value_type_for(map_name)
            })
    }

    fn array_type_origin(ty: &TSType<'_>) -> Option<Span> {
        match ty {
            TSType::TSArrayType(array) => {
                crate::visitor::helpers::extract_type_reference_origin(&array.element_type)
            }
            TSType::TSTypeReference(reference) => reference
                .type_arguments
                .as_deref()?
                .params
                .first()
                .and_then(crate::visitor::helpers::extract_type_reference_origin),
            TSType::TSParenthesizedType(paren) => Self::array_type_origin(&paren.type_annotation),
            TSType::TSTypeOperatorType(operator) => {
                Self::array_type_origin(&operator.type_annotation)
            }
            TSType::TSUnionType(union) => union.types.iter().find_map(Self::array_type_origin),
            _ => None,
        }
    }

    pub(super) fn record_array_binding_element_type(&mut self, binding: String, element: String) {
        if self.is_module_scope() {
            self.array_binding_element_types.insert(binding, element);
        } else if let Some(scope) = self.scoped_array_binding_element_types.last_mut() {
            scope.insert(binding, element);
        }
    }

    fn record_map_binding_value_type(&mut self, binding: String, value: String) {
        let root = binding
            .split_once('.')
            .map_or(binding.as_str(), |(root, _)| root);
        if let Some(index) = self
            .scoped_direct_object_binding_roots
            .iter()
            .rposition(|roots| roots.contains(root))
        {
            self.scoped_map_binding_value_types[index].insert(binding, value);
        } else {
            self.map_binding_value_types.insert(binding, value);
        }
    }

    /// The value class of a map-typed receiver name (already `this`-qualified).
    pub(super) fn map_value_type_for(&self, receiver_name: &str) -> Option<String> {
        let root = receiver_name
            .split_once('.')
            .map_or(receiver_name, |(root, _)| root);
        for (scope, roots) in self
            .scoped_map_binding_value_types
            .iter()
            .zip(&self.scoped_direct_object_binding_roots)
            .rev()
        {
            if let Some(value) = scope.get(receiver_name) {
                return Some(value.clone());
            }
            if roots.contains(root) {
                return None;
            }
        }
        self.map_binding_value_types
            .get(receiver_name)
            .cloned()
            .or_else(|| self.binding_iteration_target(receiver_name, true))
    }

    /// The value class `V` of a `map.get(key)` expression when `map` is a
    /// binding typed `Map<K, V>`. Looks through `( )`, `!` and `?.` so
    /// `map.get(key)?.m()` and `map.get(key)!.m()` both resolve.
    pub(super) fn map_get_value_type(&self, expr: &Expression<'_>) -> Option<String> {
        let call = match expr {
            Expression::ParenthesizedExpression(paren) => {
                return self.map_get_value_type(&paren.expression);
            }
            Expression::TSNonNullExpression(non_null) => {
                return self.map_get_value_type(&non_null.expression);
            }
            Expression::CallExpression(call) => call.as_ref(),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => call.as_ref(),
                _ => return None,
            },
            _ => return None,
        };
        let Expression::StaticMemberExpression(callee) = &call.callee else {
            return None;
        };
        if callee.property.name != "get" || call.arguments.len() != 1 {
            return None;
        }
        let receiver_name = static_member_object_name(&callee.object)?;
        self.map_value_type_for(&self.qualify_this_scope(&receiver_name))
    }

    /// Record the value class of a binding typed `Map<K, V>` or initialized
    /// with `new Map<K, V>()`. The annotation wins over the initializer.
    pub(super) fn record_map_binding_from_declaration(
        &mut self,
        binding: &str,
        type_annotation: Option<&TSTypeAnnotation<'_>>,
        init: Option<&Expression<'_>>,
    ) {
        let value = match type_annotation {
            Some(annotation) => map_value_type_from_type(&annotation.type_annotation),
            None => init.and_then(map_value_type_from_new),
        };
        if let Some(value) = value.and_then(|value| self.resolve_class_type_param(&value)) {
            if self
                .flags
                .contains(VisitorFlags::CAPTURE_SUBCLASS_PROVENANCE)
            {
                let origin = type_annotation
                    .and_then(|annotation| Self::map_type_origin(&annotation.type_annotation))
                    .or_else(|| match init.map(unwrap_static_expr) {
                        Some(Expression::NewExpression(expression)) => expression
                            .type_arguments
                            .as_deref()
                            .and_then(|arguments| arguments.params.get(1))
                            .and_then(crate::visitor::helpers::extract_type_reference_origin),
                        _ => None,
                    });
                let raw = type_annotation
                    .and_then(|annotation| map_value_type_from_type(&annotation.type_annotation))
                    .or_else(|| init.and_then(map_value_type_from_new));
                let origin = raw
                    .as_deref()
                    .and_then(|raw| self.resolve_class_type_param_origin(raw, origin));
                self.record_binding_iteration_proof(binding, &value, origin, true);
            }
            self.record_map_binding_value_type(binding.to_string(), value);
        }
    }

    fn map_type_origin(ty: &TSType<'_>) -> Option<Span> {
        match ty {
            TSType::TSTypeReference(reference) => reference
                .type_arguments
                .as_deref()?
                .params
                .get(1)
                .and_then(crate::visitor::helpers::extract_type_reference_origin),
            TSType::TSParenthesizedType(parenthesized) => {
                Self::map_type_origin(&parenthesized.type_annotation)
            }
            TSType::TSUnionType(union) => union.types.iter().find_map(Self::map_type_origin),
            _ => None,
        }
    }

    pub(super) fn is_vue_array_wrapper_call(call: &CallExpression<'_>) -> bool {
        matches!(&call.callee, Expression::Identifier(callee) if matches!(callee.name.as_str(), "ref" | "shallowRef" | "computed"))
    }

    pub(super) fn record_vue_ref_value_array_binding_type(
        &mut self,
        binding: &str,
        init: &Expression<'_>,
        element: &str,
    ) {
        let Expression::CallExpression(call) = init else {
            return;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return;
        };
        if matches!(callee.name.as_str(), "ref" | "shallowRef" | "computed") {
            self.record_array_binding_element_type(format!("{binding}.value"), element.to_string());
        }
    }

    pub(super) fn record_object_array_member_binding_types(
        &mut self,
        binding: &str,
        type_annotation: Option<&TSTypeAnnotation<'_>>,
    ) {
        let Some(type_annotation) = type_annotation else {
            return;
        };
        let TSType::TSTypeLiteral(literal) = &type_annotation.type_annotation else {
            return;
        };
        for member in &literal.members {
            let TSSignature::TSPropertySignature(prop) = member else {
                continue;
            };
            let Some(property_name) = prop.key.static_name().map(static_name_text) else {
                continue;
            };
            let Some(property_type) = prop.type_annotation.as_deref() else {
                continue;
            };
            let Some(element) = array_element_type_from_type(&property_type.type_annotation) else {
                continue;
            };
            let key = crate::visitor::join_dot(binding, &property_name);
            self.record_binding_iteration_proof(
                &key,
                &element,
                Self::array_type_origin(&property_type.type_annotation),
                false,
            );
            self.record_array_binding_element_type(key, element);
        }
    }

    pub(in crate::visitor) fn is_named_import_from(
        &self,
        local_name: &str,
        source: &str,
        imported_name: &str,
    ) -> bool {
        self.imports_for_local(local_name).any(|import| {
            import.source == source
                && matches!(import.imported_name(), ImportedName::Named(name) if name == imported_name)
        })
    }

    pub(super) fn record_source_returning_helper_from_variable_declarator(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) || !self.is_module_scope() {
            return;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        if decl.kind != VariableDeclarationKind::Const {
            self.source_returning_helpers.remove(id.name.as_str());
            return;
        }
        let helper = match init {
            Expression::ArrowFunctionExpression(arrow) => extract_arrow_return_expr(arrow)
                .and_then(|expr| source_returning_helper(&arrow.params, expr)),
            Expression::FunctionExpression(function) => function
                .body
                .as_deref()
                .and_then(extract_function_body_final_return_expr)
                .and_then(|expr| source_returning_helper(&function.params, expr)),
            _ => None,
        };
        if let Some(helper) = helper {
            self.source_returning_helpers
                .insert(id.name.to_string(), helper);
        } else {
            self.source_returning_helpers.remove(id.name.as_str());
        }
    }

    pub(super) fn record_initialized_declarator_bindings(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if let BindingPattern::BindingIdentifier(id) = &declarator.id {
            if decl.kind == VariableDeclarationKind::Const && self.is_module_scope() {
                self.record_module_const_values(id.name.as_str(), init);
            }

            self.record_static_sink_literal_binding(decl, declarator, init);
            let sources = self.node_module_register_sources_from_expression(init);
            if !sources.is_empty() {
                self.record_node_module_register_url_binding(id.name.to_string(), sources);
            }
            self.record_current_module_file_path_binding(id.name.as_str(), init);
            self.record_injection_token(id.name.as_str(), init);
            self.record_di_string_key_const(id.name.as_str(), decl, init);
            self.record_event_dispatch_binding(id.name.as_str(), init);
            self.record_child_process_fork_target_binding(id.name.as_str(), init);
            if !self.flags.contains(VisitorFlags::SKIP_SECURITY) {
                self.record_sink_alias_bindings(id.name.as_str(), init);
                self.record_tainted_source_binding(id.name.as_str(), init);
                self.record_tainted_helper_call_binding(id.name.as_str(), init);
                // #1146 chain step AFTER the direct captures: a same-declarator
                // direct source read seeds hop 1 first, so the dedup min-merge in
                // `push_tainted_binding` keeps the direct depth.
                self.record_chained_tainted_binding(id.name.as_str(), init);
                // Only a `const` keeps its literal path prefix: a reassignment of a
                // `let` can replace the whole target.
                let sanitizer_scope = self.sanitizer_scope_for_expr(init).or_else(|| {
                    (decl.kind == VariableDeclarationKind::Const
                        && has_literal_same_origin_path_prefix(init, self))
                    .then_some(SanitizerScope::SameOriginPath)
                });
                self.record_sanitizer_binding(id.name.as_str(), sanitizer_scope);
                let allowlist = decl.kind == VariableDeclarationKind::Const
                    && is_literal_string_allowlist_expr(init);
                self.record_literal_allowlist_binding(id.name.as_str(), allowlist);
                self.record_path_sink_binding(
                    id.name.as_str(),
                    self.path_sink_binding_for_expr(init),
                );
                self.record_path_relative_binding(
                    id.name.as_str(),
                    self.path_relative_target_for_expr(init),
                );
            }
        } else if !self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            for id in declarator.id.get_binding_identifiers() {
                self.record_sanitizer_binding(id.name.as_str(), None);
                self.record_literal_allowlist_binding(id.name.as_str(), false);
                self.record_path_sink_binding(id.name.as_str(), None);
                self.record_path_relative_binding(id.name.as_str(), None);
            }
        }
    }
}

/// The module property that an initializer reads: `x` for
/// `(await import("./m")).x`, `require("./m").x` and `load().then((m) => m.x)`,
/// and `default` for `require("./m")`.
fn loaded_property<'e>(init: &'e Expression<'_>) -> Option<&'e str> {
    match init.get_inner_expression() {
        Expression::AwaitExpression(awaited) => loaded_property(&awaited.argument),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        Expression::CallExpression(call) if call.common_js_require().is_some() => Some("default"),
        Expression::CallExpression(call) => match (&call.callee, call.arguments.first()) {
            (
                Expression::StaticMemberExpression(callee),
                Some(Argument::ArrowFunctionExpression(callback)),
            ) if callee.property.name == "then" => loaded_property(callback.get_expression()?),
            _ => None,
        },
        _ => None,
    }
}

/// Collect the `(property, local)` pairs that a pattern reads, at each depth.
fn property_reads(pattern: &BindingPattern<'_>, reads: &mut Vec<(String, String)>) {
    match pattern {
        BindingPattern::ObjectPattern(object) => {
            for prop in &object.properties {
                if let Some(key) = prop.key.static_name()
                    && let Some(local) = prop.value.get_identifier_name()
                {
                    reads.push((key.text().into_owned(), local.to_string()));
                } else {
                    property_reads(&prop.value, reads);
                }
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array
                .elements
                .iter()
                .filter_map(ArrayPatternElement::as_binding_pattern)
            {
                property_reads(element, reads);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            property_reads(&assign.left, reads);
        }
        BindingPattern::BindingIdentifier(_) => {}
    }
}
