//! Harvest of the Vue `<script setup>` `defineEmits` declaration for the
//! `unused-component-emit` rule.

use fallow_types::extract::ComponentEmit;
use oxc_ast::ast::*;
use rustc_hash::FxHashSet;

use super::{
    collect_options_emit_names, options_has_mixin_or_extends, property_key_name, simple_callee_name,
};
use crate::js_text::JsText;

/// Result of harvesting `defineEmits` from a `<script setup>` program for the
/// `unused-component-emit` detector. Mirrors [`DefinePropsHarvest`](super::DefinePropsHarvest).
#[derive(Debug, Default)]
pub struct DefineEmitsHarvest {
    /// Declared emit events with their span and `used` flag. An event is `used`
    /// when the bound emit name is called as `emit('<name>')` somewhere in the
    /// program.
    pub emits: Vec<ComponentEmit>,
    /// `defineEmits` had a type that this script block does not declare or
    /// another form that the scan cannot read, so not all event names are known.
    pub has_unharvestable_emits: bool,
    /// An `emit(<nonLiteral>)` call or a second way to emit was seen: the emitted
    /// event cannot be known, so the detector abstains on the whole file.
    pub has_dynamic_emit: bool,
    /// The emit binding was used as a WHOLE value (passed to a function,
    /// returned, or spread), which can emit any event opaquely. Abstain.
    pub has_emit_whole_object_use: bool,
    /// The `defineEmits` return binding name (`const emit = defineEmits(...)`),
    /// used by the template scanner to credit `<emit>('<name>')` calls in the
    /// template. `None` when the return value has no binding.
    pub emit_binding: Option<String>,
    /// VueUse model refs with the `update:` events of their setters.
    pub model_refs: Vec<(String, Vec<String>)>,
}

/// Harvest `defineEmits` declared event names, abstain flags, and per-event
/// `used` status from a `<script setup>` program. The byte spans returned are
/// RELATIVE to the script body; the caller remaps them onto the SFC source.
///
/// These declaration forms are harvested:
/// 1. Call signatures: `defineEmits<{ (e: 'foo'): void; (e: 'bar', n: number): void }>()`,
///    or one function type: `defineEmits<(e: 'foo') => void>()`.
/// 2. Type object (Vue 3.3+): `defineEmits<{ foo: [x: string]; bar: [] }>()`.
/// 3. A type alias or an interface of the same script block with form 1 or 2.
/// 4. Runtime array or object: `defineEmits(['foo'])`, `defineEmits({ foo: null })`.
///
/// An imported, generic, merged or composed type and any other form set
/// `has_unharvestable_emits` (abstain).
///
/// The return value can have no binding. The script then has no emit function,
/// and only the template can emit, through `$emit`.
pub fn harvest_define_emits(program: &Program<'_>) -> DefineEmitsHarvest {
    let mut harvest = DefineEmitsHarvest::default();

    let mut emit_return_binding: Option<String> = None;
    let mut emit_names: Vec<(String, u32)> = Vec::new();

    for stmt in &program.body {
        scan_define_emits_statement(
            program,
            stmt,
            &mut emit_names,
            &mut emit_return_binding,
            &mut harvest,
        );
    }

    if !emit_names.is_empty() {
        finalize_define_emits(program, emit_names, emit_return_binding, &mut harvest);
    }
    harvest
}

/// Process one top-level statement for the `defineEmits` declaration, folding
/// declared event names and the return binding into the accumulators.
fn scan_define_emits_statement(
    program: &Program<'_>,
    stmt: &Statement<'_>,
    emit_names: &mut Vec<(String, u32)>,
    emit_return_binding: &mut Option<String>,
    harvest: &mut DefineEmitsHarvest,
) {
    match stmt {
        Statement::VariableDeclaration(decl) => {
            for declarator in &decl.declarations {
                let Some(init) = &declarator.init else {
                    continue;
                };
                let Some(call) = unwrap_define_emits_call(init) else {
                    continue;
                };
                if emit_names.is_empty() && !harvest.has_unharvestable_emits {
                    collect_define_emits_names(program, call, emit_names, harvest);
                }
                // The return must bind to a plain identifier to be trackable.
                if let BindingPattern::BindingIdentifier(ident) = &declarator.id {
                    *emit_return_binding = Some(ident.name.to_string());
                } else {
                    // A destructured / non-identifier binding hides the emit
                    // function name: usage untrackable, abstain.
                    harvest.has_unharvestable_emits = true;
                }
            }
        }
        Statement::ExpressionStatement(expr_stmt) => {
            if let Some(call) = unwrap_define_emits_call(&expr_stmt.expression)
                && emit_names.is_empty()
                && !harvest.has_unharvestable_emits
            {
                collect_define_emits_names(program, call, emit_names, harvest);
            }
        }
        _ => {}
    }
}

/// Walk the program for emit-binding usage and push each declared event onto
/// `harvest` with its used flag and the abstain signals from the walk.
fn finalize_define_emits(
    program: &Program<'_>,
    emit_names: Vec<(String, u32)>,
    binding: Option<String>,
    harvest: &mut DefineEmitsHarvest,
) {
    let mut visitor = EmitBindingVisitor {
        binding: binding.as_deref(),
        emitted: FxHashSet::default(),
        has_dynamic_emit: false,
        used_whole: false,
    };
    oxc_ast_visit::Visit::visit_program(&mut visitor, program);
    harvest.has_dynamic_emit |= visitor.has_dynamic_emit || reaches_component_events(program);
    harvest.has_emit_whole_object_use |= visitor.used_whole;
    let model_refs = crate::sfc_use_vmodel::harvest_model_refs(
        program,
        emit_names.iter().map(|(name, _)| name.as_str()),
    );
    harvest.has_dynamic_emit |= model_refs.dynamic;
    harvest.model_refs = model_refs.refs;

    for (name, span_start) in emit_names {
        let used = visitor.emitted.contains(&name) || model_refs.written.contains(&name);
        harvest.emits.push(ComponentEmit {
            name,
            span_start,
            used,
        });
    }

    harvest.emit_binding = binding;
}

/// Unwrap an expression to the inner `defineEmits(...)` call. Returns `None` for
/// anything else.
fn unwrap_define_emits_call<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    let callee_name = simple_callee_name(&call.callee)?;
    if callee_name == "defineEmits" {
        return Some(call);
    }
    None
}

/// Collect the event names of a `defineEmits(...)` call from its type argument
/// or its runtime argument. A form that the scan cannot read sets
/// `has_unharvestable_emits`.
fn collect_define_emits_names(
    program: &Program<'_>,
    call: &CallExpression<'_>,
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    if let Some(type_args) = &call.type_arguments {
        if let Some(first) = type_args.params.first() {
            collect_emit_type_names(program, first, emit_names, harvest);
        }
        return;
    }
    if let Some(first) = call.arguments.first() {
        match first.as_expression() {
            Some(value) => collect_options_emit_names(value, emit_names, harvest),
            None => harvest.has_unharvestable_emits = true,
        }
    }
}

/// The longest chain of aliases (`type A = B`) that the scan follows. The limit
/// also ends a cycle.
const MAX_ALIAS_STEPS: usize = 8;

/// Collect the event names of the `defineEmits` type argument `ty`.
fn collect_emit_type_names(
    program: &Program<'_>,
    ty: &TSType<'_>,
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    let mut ty = ty;
    for _ in 0..MAX_ALIAS_STEPS {
        match ty {
            TSType::TSParenthesizedType(inner) => ty = &inner.type_annotation,
            TSType::TSTypeLiteral(lit) => {
                collect_emit_signature_names(&lit.members, emit_names, harvest);
                return;
            }
            TSType::TSFunctionType(function) => {
                match event_parameter_name(&function.params) {
                    Some(name) => emit_names.push((name, function.span.start)),
                    None => harvest.has_unharvestable_emits = true,
                }
                return;
            }
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none() => {
                let TSTypeName::IdentifierReference(name) = &reference.type_name else {
                    break;
                };
                match local_emit_type(program, name.name.as_str()) {
                    Some(LocalEmitType::Alias(target)) => ty = target,
                    Some(LocalEmitType::Interface(members)) => {
                        collect_emit_signature_names(members, emit_names, harvest);
                        return;
                    }
                    None => break,
                }
            }
            _ => break,
        }
    }
    harvest.has_unharvestable_emits = true;
}

/// A type declaration of the script block that `defineEmits` can name.
enum LocalEmitType<'b, 'a> {
    Alias(&'b TSType<'a>),
    Interface(&'b [TSSignature<'a>]),
}

/// The one top-level type alias or interface with the name `name`. Returns
/// `None` when the block does not declare the name, when more than one
/// declaration merges into it, or when it is generic or extends another type.
fn local_emit_type<'b, 'a>(program: &'b Program<'a>, name: &str) -> Option<LocalEmitType<'b, 'a>> {
    let mut declarations = program.body.iter().filter_map(|stmt| {
        let declaration = match stmt {
            Statement::ExportDeclaration(export) => &export.declaration,
            stmt => stmt.as_declaration()?,
        };
        match declaration {
            Declaration::TSTypeAliasDeclaration(alias) if alias.id.name == name => Some(
                alias
                    .type_parameters
                    .is_none()
                    .then_some(LocalEmitType::Alias(&alias.type_annotation)),
            ),
            Declaration::TSInterfaceDeclaration(interface) if interface.id.name == name => Some(
                (interface.type_parameters.is_none() && interface.extends.is_empty())
                    .then_some(LocalEmitType::Interface(&interface.body.body)),
            ),
            _ => None,
        }
    });
    let only = declarations.next()?;
    if declarations.next().is_some() {
        return None;
    }
    only
}

/// Collect the event names of the members of an emit type: call signatures
/// (`(e: 'foo'): void`) and properties (`foo: [x: string]`).
fn collect_emit_signature_names(
    members: &[TSSignature<'_>],
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    for member in members {
        let event = match member {
            TSSignature::TSCallSignatureDeclaration(sig) => {
                event_parameter_name(&sig.params).map(|name| (name, sig.span.start))
            }
            TSSignature::TSPropertySignature(sig) => {
                property_key_name(&sig.key).map(|name| (name, sig.span.start))
            }
            _ => None,
        };
        match event {
            Some(event) => emit_names.push(event),
            None => harvest.has_unharvestable_emits = true,
        }
    }
}

/// The string-literal type of the first parameter (`e: 'foo'`).
fn event_parameter_name(params: &FormalParameters<'_>) -> Option<String> {
    let annotation = params.items.first()?.type_annotation.as_deref()?;
    if let TSType::TSLiteralType(lit) = &annotation.type_annotation
        && let TSLiteral::StringLiteral(name) = &lit.literal
    {
        return Some(name.value.text().into_owned());
    }
    None
}

/// Whether a script block names a Vue function that gives a second way to emit
/// or to forward the listeners of the component: `getCurrentInstance()?.emit("save")`,
/// and `useListeners()` in Vue 2.7. A text check also finds a renamed import, a
/// namespace member and an auto-import.
pub(super) fn reaches_component_events(program: &Program<'_>) -> bool {
    ["getCurrentInstance", "useListeners"]
        .iter()
        .any(|name| program.source_text.contains(name))
}

/// Whether `defineOptions` adds a mixin or a base component, or has options
/// that the scan cannot read. These can emit an event of the component.
fn adds_opaque_options(call: &CallExpression<'_>) -> bool {
    simple_callee_name(&call.callee) == Some("defineOptions")
        && !matches!(
            call.arguments.first(),
            Some(Argument::ObjectExpression(options)) if !options_has_mixin_or_extends(options)
        )
}

/// Inspect every use of the `defineEmits` return binding: collect the event names
/// emitted via `<binding>('<name>')`, report a dynamic `<binding>(<nonLiteral>)`
/// emit (event unknowable), and report whether the binding is ever used as a
/// WHOLE value (passed / returned / spread), all of which force a whole-file
/// abstain.
struct EmitBindingVisitor<'a> {
    /// `None` when the script does not bind the `defineEmits` return value.
    binding: Option<&'a str>,
    emitted: FxHashSet<String>,
    has_dynamic_emit: bool,
    used_whole: bool,
}

impl<'a> oxc_ast_visit::Visit<'a> for EmitBindingVisitor<'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.has_dynamic_emit |= adds_opaque_options(call);
        // `emit('event')` / `emit('event', payload)`: the bound emit name called
        // with a string-literal first argument credits that event as used.
        if let Expression::Identifier(ident) = &call.callee
            && Some(ident.name.as_str()) == self.binding
        {
            match call.arguments.first().and_then(|arg| arg.as_expression()) {
                Some(Expression::StringLiteral(lit)) => {
                    self.emitted.insert(lit.value.text().into_owned());
                }
                // `emit(someVar)` / `emit(\`x\`)` / `emit()`: the event cannot be
                // known statically. Abstain on the whole file.
                _ => self.has_dynamic_emit = true,
            }
            // Walk the ARGUMENTS (a payload may use the binding elsewhere) but
            // not re-classify the callee identifier as a whole-object use.
            for arg in &call.arguments {
                if let Some(expr) = arg.as_expression() {
                    self.visit_expression(expr);
                }
            }
            return;
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }

    fn visit_identifier_reference(&mut self, ident: &IdentifierReference<'a>) {
        // Any bare reference to the emit binding that is NOT the callee of an
        // `emit(...)` call (short-circuited above) is a whole-value use: the
        // emit function flowed somewhere opaque. Abstain.
        if Some(ident.name.as_str()) == self.binding {
            self.used_whole = true;
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        // `this.$emit("save")` in `defineOptions`: the instance emits.
        self.has_dynamic_emit |= member.property.name == "$emit";
        oxc_ast_visit::walk::walk_static_member_expression(self, member);
    }
}
