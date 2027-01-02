//! Harvest of the Vue `<script setup>` `defineEmits` declaration for the
//! `unused-component-emit` rule.

use fallow_types::extract::ComponentEmit;
use oxc_ast::ast::*;
use rustc_hash::{FxHashMap, FxHashSet};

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
///    or one function type: `defineEmits<(e: 'foo') => void>()`. The event can be
///    a union of string literals, or a type alias of the same script block for
///    a string literal or such a union.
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

    // Overloads and unions can name one event more than once. Vue declares it once.
    let mut declared = FxHashSet::default();
    for (name, span_start) in emit_names {
        if !declared.insert(name.clone()) {
            continue;
        }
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
                collect_emit_signature_names(program, &lit.members, emit_names, harvest);
                return;
            }
            TSType::TSFunctionType(function) => {
                EventParameterScan::new(program, emit_names, harvest).collect(
                    &function.params,
                    function.type_parameters.as_deref(),
                    function.span.start,
                );
                return;
            }
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none() => {
                let TSTypeName::IdentifierReference(name) = &reference.type_name else {
                    break;
                };
                match local_emit_type(program, name.name.as_str()) {
                    Some(LocalEmitType::Alias(target)) => ty = target,
                    Some(LocalEmitType::Interface(members)) => {
                        collect_emit_signature_names(program, members, emit_names, harvest);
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
    let mut declarations = local_emit_types(program).filter(|(declared, _)| *declared == name);
    let (_, only) = declarations.next()?;
    if declarations.next().is_some() {
        return None;
    }
    only
}

/// The top-level type aliases by name, with `None` for a name that
/// [`local_emit_type`] does not resolve to an alias.
fn local_type_aliases<'b, 'a>(
    program: &'b Program<'a>,
) -> FxHashMap<&'b str, Option<&'b TSType<'a>>> {
    let mut aliases = FxHashMap::default();
    for (name, declaration) in local_emit_types(program) {
        let target = match declaration {
            Some(LocalEmitType::Alias(target)) => Some(target),
            _ => None,
        };
        aliases
            .entry(name)
            .and_modify(|known| *known = None)
            .or_insert(target);
    }
    aliases
}

/// Each top-level type alias and interface with its name. The type is `None`
/// when the declaration is generic or extends another type.
fn local_emit_types<'b, 'a>(
    program: &'b Program<'a>,
) -> impl Iterator<Item = (&'b str, Option<LocalEmitType<'b, 'a>>)> {
    program.body.iter().filter_map(|stmt| {
        let declaration = match stmt {
            Statement::ExportDeclaration(export) => &export.declaration,
            stmt => stmt.as_declaration()?,
        };
        match declaration {
            Declaration::TSTypeAliasDeclaration(alias) => Some((
                alias.id.name.as_str(),
                alias
                    .type_parameters
                    .is_none()
                    .then_some(LocalEmitType::Alias(&alias.type_annotation)),
            )),
            Declaration::TSInterfaceDeclaration(interface) => Some((
                interface.id.name.as_str(),
                (interface.type_parameters.is_none() && interface.extends.is_empty())
                    .then_some(LocalEmitType::Interface(&interface.body.body)),
            )),
            _ => None,
        }
    })
}

/// Collect the event names of the members of an emit type: call signatures
/// (`(e: 'foo'): void`) and properties (`foo: [x: string]`).
fn collect_emit_signature_names(
    program: &Program<'_>,
    members: &[TSSignature<'_>],
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    let mut scan = EventParameterScan::new(program, emit_names, harvest);
    for member in members {
        match member {
            TSSignature::TSCallSignatureDeclaration(sig) => {
                scan.collect(&sig.params, sig.type_parameters.as_deref(), sig.span.start);
            }
            TSSignature::TSPropertySignature(sig) => match property_key_name(&sig.key) {
                Some(name) => scan.emit_names.push((name, sig.span.start)),
                None => scan.harvest.has_unharvestable_emits = true,
            },
            _ => scan.harvest.has_unharvestable_emits = true,
        }
    }
}

/// Collects the event names of the first parameters (`e: 'foo' | 'bar'`) of the
/// signatures of one emit type.
struct EventParameterScan<'s, 'b, 'a> {
    program: &'b Program<'a>,
    emit_names: &'s mut Vec<(String, u32)>,
    harvest: &'s mut DefineEmitsHarvest,
    /// The type aliases of the script block. Built for the first type name.
    aliases: Option<FxHashMap<&'b str, Option<&'b TSType<'a>>>>,
    /// The type names that the scan resolved. A second read of an alias adds no
    /// event, so the scan stays linear and ends on a cycle.
    resolved: FxHashSet<&'b str>,
}

impl<'s, 'b, 'a> EventParameterScan<'s, 'b, 'a> {
    fn new(
        program: &'b Program<'a>,
        emit_names: &'s mut Vec<(String, u32)>,
        harvest: &'s mut DefineEmitsHarvest,
    ) -> Self {
        Self {
            program,
            emit_names,
            harvest,
            aliases: None,
            resolved: FxHashSet::default(),
        }
    }

    /// Add the events of the first parameter. A single literal has the position
    /// of its signature. A union member has its own position, because one
    /// signature then declares more than one event.
    ///
    /// The scan reads only the forms that the Vue compiler reads. Vue declares no
    /// event for a template literal, a type in parentheses or an alias that only
    /// names another alias. A type parameter of the signature hides an alias with
    /// the same name.
    fn collect(
        &mut self,
        params: &'b FormalParameters<'a>,
        type_parameters: Option<&TSTypeParameterDeclaration<'a>>,
        signature_start: u32,
    ) {
        let Some(annotation) = params
            .items
            .first()
            .and_then(|param| param.type_annotation.as_deref())
        else {
            self.harvest.has_unharvestable_emits = true;
            return;
        };
        if let Some(name) = string_literal_type(&annotation.type_annotation) {
            self.emit_names
                .push((name.value.text().into_owned(), signature_start));
            return;
        }
        let mut pending = vec![&annotation.type_annotation];
        while let Some(ty) = pending.pop() {
            if let Some(name) = string_literal_type(ty) {
                self.emit_names
                    .push((name.value.text().into_owned(), name.span.start));
                continue;
            }
            match ty {
                TSType::TSUnionType(union) => pending.extend(union.types.iter().rev()),
                TSType::TSTypeReference(reference)
                    if names_type_parameter(reference, type_parameters) =>
                {
                    self.harvest.has_unharvestable_emits = true;
                }
                TSType::TSTypeReference(reference) => match self.alias_target(reference) {
                    AliasTarget::Type(target) => pending.push(target),
                    AliasTarget::AlreadyRead => {}
                    AliasTarget::Unknown => self.harvest.has_unharvestable_emits = true,
                },
                _ => self.harvest.has_unharvestable_emits = true,
            }
        }
    }

    fn alias_target(&mut self, reference: &'b TSTypeReference<'a>) -> AliasTarget<'b, 'a> {
        let TSTypeName::IdentifierReference(name) = &reference.type_name else {
            return AliasTarget::Unknown;
        };
        if reference.type_arguments.is_some() {
            return AliasTarget::Unknown;
        }
        let name = name.name.as_str();
        let program = self.program;
        let target = self
            .aliases
            .get_or_insert_with(|| local_type_aliases(program))
            .get(name)
            .copied()
            .flatten();
        match target {
            None | Some(TSType::TSTypeReference(_)) => AliasTarget::Unknown,
            Some(target) if self.resolved.insert(name) => AliasTarget::Type(target),
            Some(_) => AliasTarget::AlreadyRead,
        }
    }
}

fn names_type_parameter(
    reference: &TSTypeReference<'_>,
    type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> bool {
    let TSTypeName::IdentifierReference(name) = &reference.type_name else {
        return false;
    };
    type_parameters.is_some_and(|declared| {
        declared
            .params
            .iter()
            .any(|parameter| parameter.name.name == name.name)
    })
}

/// The result of a lookup of a type name in an event parameter.
enum AliasTarget<'b, 'a> {
    Type(&'b TSType<'a>),
    AlreadyRead,
    Unknown,
}

fn string_literal_type<'b, 'a>(ty: &'b TSType<'a>) -> Option<&'b StringLiteral<'a>> {
    match ty {
        TSType::TSLiteralType(lit) => match &lit.literal {
            TSLiteral::StringLiteral(name) => Some(name),
            _ => None,
        },
        _ => None,
    }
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
