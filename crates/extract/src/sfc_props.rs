//! Vue `<script setup>` `defineProps`, Svelte 5 `$props()`, and Astro
//! `interface Props` harvesting for the `unused-component-prop` detector. All
//! three populate the same [`ComponentProp`] IR + [`DefinePropsHarvest`] abstain
//! flags so the shared detector treats them uniformly.
//!
//! Harvests declared prop names from a parsed `<script setup>` program, in both
//! the runtime object form (`defineProps({ foo: {...} })`) and the inline TS
//! literal form (`defineProps<{ foo: T }>()`), unwrapping `withDefaults(...)`.
//! Also computes each prop's `used_in_script` flag (a destructured local binding
//! with a resolved reference, or a `props.<name>` member access where `props` is
//! the `defineProps` return binding) and the whole-file abstain flags. Template
//! usage (`used_in_template`) is applied separately in `sfc.rs::apply_template_usage`.
//!
//! Zero-FP doctrine: every shape that cannot be statically harvested (a
//! type-reference type argument such as `defineProps<Props>()`, a rest-destructure
//! of the props return, `defineExpose` / `defineModel`) sets an abstain flag so
//! the detector skips the whole file rather than risk a false positive.

use crate::js_text::JsText;
use fallow_types::extract::{ComponentEmit, ComponentProp};
use oxc_ast::ast::*;
use oxc_semantic::SemanticBuilder;
use rustc_hash::{FxHashMap, FxHashSet};

#[path = "sfc_prop_harvest.rs"]
mod harvest;
pub use harvest::{DefinePropsHarvest, PropFlags};

/// Harvest `defineProps` declared props and abstain flags from a `<script setup>`
/// program. The byte spans returned are RELATIVE to the script body; the caller
/// remaps them onto the SFC source.
/// Accumulators gathered while scanning top-level `<script setup>` statements
/// for the `defineProps` declaration.
#[derive(Default)]
struct DefinePropsScan {
    props_return_binding: Option<String>,
    destructured_locals: FxHashSet<String>,
    /// prop name -> local binding name (for `const { name: alias } = defineProps()`).
    prop_aliases: FxHashMap<String, String>,
    prop_names: Vec<(String, u32)>,
    /// prop field name -> array element class name, for inline TS literal fields
    /// whose type is an array of a non-builtin class (`items: Util[]`). Feeds
    /// `DefinePropsHarvest.props_array_element_types` (issue #1711).
    prop_array_element_types: FxHashMap<String, String>,
}

pub fn harvest_define_props(program: &Program<'_>) -> DefinePropsHarvest {
    let mut harvest = DefinePropsHarvest::default();

    // A pass over top-level statements: find the defineProps call, its return
    // binding (for member-access credit), the destructured prop locals (for
    // resolved-reference credit), and defineExpose / defineModel presence.
    let mut scan = DefinePropsScan::default();
    for stmt in &program.body {
        scan_define_props_statement(stmt, &mut scan, &mut harvest);
    }

    if scan.prop_names.is_empty() {
        return harvest;
    }

    finalize_define_props(program, scan, &mut harvest);
    harvest
}

/// Process one top-level statement of a `<script setup>` program, folding any
/// `defineProps` / `defineExpose` / `defineModel` findings into `scan`/`harvest`.
fn scan_define_props_statement(
    stmt: &Statement<'_>,
    scan: &mut DefinePropsScan,
    harvest: &mut DefinePropsHarvest,
) {
    match stmt {
        Statement::VariableDeclaration(decl) => {
            for declarator in &decl.declarations {
                let Some(init) = &declarator.init else {
                    continue;
                };
                // `const m = defineModel(...)` / `const e = defineExpose(...)`:
                // detect the macro on the assigned-call form too.
                if let Expression::CallExpression(call) = init {
                    inspect_macro_call(call, harvest);
                }
                let Some(call) = unwrap_define_props_call(init) else {
                    continue;
                };
                if scan.prop_names.is_empty()
                    && !harvest.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS)
                {
                    collect_define_props_names(
                        call,
                        &mut scan.prop_names,
                        &mut scan.prop_array_element_types,
                        harvest,
                    );
                }
                bind_define_props_target(
                    &declarator.id,
                    &mut scan.props_return_binding,
                    &mut scan.destructured_locals,
                    &mut scan.prop_aliases,
                    harvest,
                );
            }
        }
        Statement::ExpressionStatement(expr_stmt) => {
            // Bare `defineProps(...)` / `defineExpose(...)` / `defineModel(...)`.
            if let Expression::CallExpression(call) = &expr_stmt.expression {
                inspect_macro_call(call, harvest);
                if scan.prop_names.is_empty()
                    && !harvest.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS)
                    && let Some(inner) = unwrap_define_props_call(&expr_stmt.expression)
                {
                    collect_define_props_names(
                        inner,
                        &mut scan.prop_names,
                        &mut scan.prop_array_element_types,
                        harvest,
                    );
                }
            }
        }
        _ => {}
    }
}

/// Compute per-prop script usage and push each harvested prop onto `harvest`.
fn finalize_define_props(
    program: &Program<'_>,
    scan: DefinePropsScan,
    harvest: &mut DefinePropsHarvest,
) {
    // Script usage: resolved references for destructured locals, plus member
    // accesses `props.<name>` against the return binding.
    let used_locals = resolve_used_locals(program, &scan.destructured_locals);
    let (member_used, props_used_whole) = scan.props_return_binding.as_deref().map_or_else(
        || (FxHashSet::default(), false),
        |binding| collect_prop_binding_usage(program, binding),
    );

    // Whole-object use of the props binding (`toRefs(props)`, `{ ...props }`,
    // `someFn(props)`, `return props`) consumes every prop opaquely, the
    // script-side analog of `v-bind="props"`. Abstain on the whole file.
    if props_used_whole {
        harvest.flags.insert(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
    }

    for (name, span_start) in scan.prop_names {
        // A renamed prop (`const { name: alias } = defineProps()`) is read through
        // its local alias; default the local to the prop name (shorthand
        // destructure, or the non-destructure `props.name` / template `name` form).
        let local = scan
            .prop_aliases
            .get(&name)
            .cloned()
            .unwrap_or_else(|| name.clone());
        let used_in_script = used_locals.contains(&local) || member_used.contains(&name);
        harvest.props.push(ComponentProp {
            name,
            local,
            span_start,
            used_in_script,
            used_in_template: false,
            // Vue: one component per `.vue` file; the detector derives the
            // component name from the file stem, so this stays empty.
            component: String::new(),
            // React-only forward-vs-consume signal; Vue does not compute it.
            used_outside_forward: false,
        });
    }

    harvest.props_return_binding = scan.props_return_binding;
    // Record array-element types for props fields typed as `Util[]` so the SFC
    // merge can key `props.<field>` -> element class for the Vue v-for fix
    // (issue #1711). Only harvestable inline-TS-literal array fields are present.
    harvest.props_array_element_types = scan.prop_array_element_types;
}

/// Harvest Svelte 5 `$props()` declared props and abstain flags from a parsed
/// instance `<script>` program. The Svelte 5 analogue of [`harvest_define_props`]:
/// it reuses the same [`ComponentProp`] IR and the same abstain-flag fields on
/// [`DefinePropsHarvest`] (`has_unharvestable_props`, `has_props_attrs_fallthrough`)
/// so NO new `ModuleInfo` field is needed.
///
/// There is exactly one declaration form to harvest: a variable declarator whose
/// `init` is a `CallExpression` with callee identifier `$props`. The destructure
/// target is handled like `bind_define_props_target`:
/// - object pattern: each property is a declared prop; renames map name -> local;
///   defaults (`{ a = 1 }`, `{ a = $bindable() }`) peel via [`binding_local_name`].
/// - a rest element (`{ a, ...rest }`) sets `has_props_attrs_fallthrough` (abstain).
/// - a bare identifier binding (`let p = $props()`) sets `has_unharvestable_props`
///   (every prop is reached opaquely through `p.x`).
/// - a nested object/array destructure (`{ a: { x } }`) returns `None` from
///   `binding_local_name`, so it sets `has_unharvestable_props` (abstain).
///
/// `used_in_script` is computed via [`resolve_used_locals`], reused verbatim.
/// `used_in_template` is left `false` and set in `sfc.rs::apply_template_usage`.
/// Byte spans are RELATIVE to the script body; the caller remaps them onto the
/// SFC source.
pub fn harvest_svelte_props(program: &Program<'_>) -> DefinePropsHarvest {
    let mut harvest = DefinePropsHarvest::default();

    let mut destructured_locals: FxHashSet<String> = FxHashSet::default();
    // declared prop name -> local binding name (for `{ a: alias }`).
    let mut prop_aliases: FxHashMap<String, String> = FxHashMap::default();
    let mut prop_names: Vec<(String, u32)> = Vec::new();

    for stmt in &program.body {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            if !is_props_rune_call(init) {
                continue;
            }
            bind_svelte_props_target(
                &declarator.id,
                &mut destructured_locals,
                &mut prop_aliases,
                &mut prop_names,
                &mut harvest,
            );
        }
    }

    if prop_names.is_empty() {
        return harvest;
    }

    let used_locals = resolve_used_locals(program, &destructured_locals);

    for (name, span_start) in prop_names {
        let local = prop_aliases
            .get(&name)
            .cloned()
            .unwrap_or_else(|| name.clone());
        let used_in_script = used_locals.contains(&local);
        harvest.props.push(ComponentProp {
            name,
            local,
            span_start,
            used_in_script,
            used_in_template: false,
            // Svelte: one component per `.svelte` file; the detector (a future
            // consumer) derives the component name from the file stem, so this
            // stays empty, matching the Vue harvest.
            component: String::new(),
            // React-only forward-vs-consume signal; Svelte does not compute it.
            used_outside_forward: false,
        });
    }

    harvest
}

/// Whether an expression is a bare `$props()` rune call (callee is the identifier
/// `$props`). The Svelte compiler treats `$props` as a reserved rune, so a
/// same-named local function is not a real concern, but matching the bare
/// identifier callee keeps the check tight regardless.
fn is_props_rune_call(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr else {
        return false;
    };
    simple_callee_name(&call.callee) == Some("$props")
}

/// Bind the `$props()` destructure target. Mirrors [`bind_define_props_target`]
/// for the destructure form, but a bare identifier binding (`let p = $props()`)
/// is the WHOLE-OBJECT abstain shape for Svelte (every prop reached via `p.x`),
/// so it sets `has_unharvestable_props` rather than tracking member access.
fn bind_svelte_props_target(
    id: &BindingPattern<'_>,
    destructured_locals: &mut FxHashSet<String>,
    prop_aliases: &mut FxHashMap<String, String>,
    prop_names: &mut Vec<(String, u32)>,
    harvest: &mut DefinePropsHarvest,
) {
    if let BindingPattern::ObjectPattern(pattern) = id {
        for prop in &pattern.properties {
            if let Some(local) = binding_local_name(&prop.value) {
                destructured_locals.insert(local.to_string());
                if let Some(prop_name) = property_key_name(&prop.key) {
                    prop_names.push((prop_name.clone(), prop.span.start));
                    prop_aliases.insert(prop_name, local.to_string());
                } else {
                    // A computed key (`{ [k]: v }`) hides the declared name.
                    harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                }
            } else {
                // A nested object/array destructure (`{ a: { x } }`):
                // `binding_local_name` is `None` for non-flat patterns. The
                // declared prop name is unenumerable in flat form. Abstain.
                harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
            }
        }
        // A rest element (`{ a, ...rest }`) carries arbitrary props opaquely.
        if pattern.rest.is_some() {
            harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
        }
    } else {
        harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
    }
}

/// Unwrap an expression to the inner `defineProps(...)` call, peeling
/// `withDefaults(defineProps(...), {...})`. Returns `None` for anything else.
fn unwrap_define_props_call<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    let callee_name = simple_callee_name(&call.callee)?;
    if callee_name == "defineProps" {
        return Some(call);
    }
    if callee_name == "withDefaults" {
        let first = call.arguments.first()?.as_expression()?;
        return unwrap_define_props_call(first);
    }
    None
}

/// The bare identifier name of a call's callee, or `None` for member / computed callees.
fn simple_callee_name<'a>(callee: &Expression<'a>) -> Option<&'a str> {
    match callee {
        Expression::Identifier(ident) => Some(ident.name.as_str()),
        _ => None,
    }
}

/// Record `defineExpose` / `defineModel` presence from any call expression.
fn inspect_macro_call(call: &CallExpression<'_>, harvest: &mut DefinePropsHarvest) {
    if let Some(name) = simple_callee_name(&call.callee) {
        match name {
            "defineExpose" => {
                harvest.flags = harvest.flags.with(PropFlags::HAS_DEFINE_EXPOSE);
            }
            "defineModel" => {
                harvest.flags = harvest.flags.with(PropFlags::HAS_DEFINE_MODEL);
            }
            _ => {}
        }
    }
}

/// Collect prop names from a `defineProps(...)` call: the runtime object-literal
/// keys, or the inline TS type-literal member names. A type-reference type
/// argument sets `has_unharvestable_props` and harvests nothing.
fn collect_define_props_names(
    call: &CallExpression<'_>,
    prop_names: &mut Vec<(String, u32)>,
    prop_array_element_types: &mut FxHashMap<String, String>,
    harvest: &mut DefinePropsHarvest,
) {
    // Inline TS form: `defineProps<{ foo: T }>()`.
    if let Some(type_args) = &call.type_arguments {
        if let Some(first) = type_args.params.first() {
            match first {
                TSType::TSTypeLiteral(lit) => {
                    for member in &lit.members {
                        if let TSSignature::TSPropertySignature(sig) = member
                            && let Some(name) = property_key_name(&sig.key)
                        {
                            // A field typed as an array of a non-builtin class
                            // (`items: Util[]`) records its element class so a
                            // `v-for="(util) of props.items"` can type the loop
                            // item (issue #1711); a builtin / non-array type
                            // yields None and simply records nothing.
                            if let Some(element_type) =
                                sig.type_annotation.as_deref().and_then(|annotation| {
                                    crate::visitor::array_element_type_from_type(
                                        &annotation.type_annotation,
                                    )
                                })
                            {
                                prop_array_element_types.insert(name.clone(), element_type);
                            }
                            prop_names.push((name, sig.span.start));
                        }
                    }
                }
                // A type reference (`defineProps<Props>()`) or any non-literal
                // type argument: names require cross-file resolution. Abstain.
                _ => {
                    harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                }
            }
        }
        return;
    }

    // Runtime object form: `defineProps({ foo: {...}, bar: {...} })`.
    if let Some(first) = call.arguments.first().and_then(|arg| arg.as_expression()) {
        match first {
            Expression::ObjectExpression(obj) => {
                for prop in &obj.properties {
                    match prop {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(name) = property_key_name(&p.key) {
                                prop_names.push((name, p.span.start));
                            }
                        }
                        // Spread inside the props object (`{ ...base }`) hides
                        // names: abstain on the whole file.
                        ObjectPropertyKind::SpreadProperty(_) => {
                            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                        }
                    }
                }
            }
            // Array form `defineProps(['foo', 'bar'])`.
            Expression::ArrayExpression(arr) => {
                for element in &arr.elements {
                    if let ArrayExpressionElement::StringLiteral(lit) = element {
                        prop_names.push((lit.value.text().into_owned(), lit.span.start));
                    } else if !matches!(element, ArrayExpressionElement::Elision(_)) {
                        // A non-literal array element (spread / computed): abstain.
                        harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                    }
                }
            }
            // A non-object, non-array argument (an identifier / call): abstain.
            _ => {
                harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
            }
        }
    }
}

/// The static name of an object-property or type-property key.
fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    key.static_name().map(|name| name.text().into_owned())
}

/// The local binding name of a destructured prop value, peeling an
/// `AssignmentPattern` (a default value, `{ foo = 2 }`). Returns `None` for a
/// nested object/array destructure (out of scope: a prop is a flat value).
fn binding_local_name<'a>(pattern: &'a BindingPattern<'a>) -> Option<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(ident) => Some(ident.name.as_str()),
        BindingPattern::AssignmentPattern(assign) => binding_local_name(&assign.left),
        _ => None,
    }
}

/// Bind the `defineProps` return target: a simple identifier
/// (`const props = ...`) sets the member-access binding; an object pattern
/// (`const { foo } = ...`) collects destructured locals; a rest element
/// (`const { ...rest } = ...`) sets the fallthrough abstain.
fn bind_define_props_target(
    id: &BindingPattern<'_>,
    props_return_binding: &mut Option<String>,
    destructured_locals: &mut FxHashSet<String>,
    prop_aliases: &mut FxHashMap<String, String>,
    harvest: &mut DefinePropsHarvest,
) {
    match id {
        BindingPattern::BindingIdentifier(ident) => {
            *props_return_binding = Some(ident.name.to_string());
        }
        BindingPattern::ObjectPattern(pattern) => {
            for prop in &pattern.properties {
                // A destructured prop may carry a default (`{ foo = 2 }`), which
                // oxc represents as an `AssignmentPattern`; resolve to the local
                // identifier either way.
                if let Some(local) = binding_local_name(&prop.value) {
                    destructured_locals.insert(local.to_string());
                    // Map the declared prop name to its local for `{ name: alias }`;
                    // shorthand `{ name }` maps name -> name.
                    if let Some(prop_name) = property_key_name(&prop.key) {
                        prop_aliases.insert(prop_name, local.to_string());
                    }
                }
            }
            // A rest element (`const { ...rest } = defineProps()`) can carry any
            // prop indirectly: set the fallthrough abstain.
            if pattern.rest.is_some() {
                harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
            }
        }
        _ => {}
    }
}

/// Resolve which of the destructured prop locals have at least one resolved
/// reference in the program (via `oxc_semantic`), mirroring the import-binding
/// usage check in `parse.rs::compute_semantic_usage_with_candidates`.
fn resolve_used_locals(
    program: &Program<'_>,
    destructured_locals: &FxHashSet<String>,
) -> FxHashSet<String> {
    let mut used: FxHashSet<String> = FxHashSet::default();
    if destructured_locals.is_empty() {
        return used;
    }
    let semantic_ret = SemanticBuilder::new().build(program);
    let scoping = semantic_ret.semantic.scoping();
    let root_scope = scoping.root_scope_id();
    for local in destructured_locals {
        let name = oxc_str::Ident::from(local.as_str());
        if let Some(symbol_id) = scoping.get_binding(root_scope, name)
            && scoping.get_resolved_references(symbol_id).next().is_some()
        {
            used.insert(local.clone());
        }
    }
    used
}

/// Inspect every use of the `defineProps` return binding: collect prop names
/// accessed as `<binding>.<name>` (member access), and report whether the binding
/// is ever used as a WHOLE object (`toRefs(props)`, `{ ...props }`,
/// `someFn(props)`, `return props`). A whole-object use consumes every prop
/// opaquely, so the detector must abstain on the whole file.
fn collect_prop_binding_usage(program: &Program<'_>, binding: &str) -> (FxHashSet<String>, bool) {
    let mut visitor = PropBindingVisitor {
        binding,
        accessed: FxHashSet::default(),
        used_whole: false,
    };
    oxc_ast_visit::Visit::visit_program(&mut visitor, program);
    (visitor.accessed, visitor.used_whole)
}

struct PropBindingVisitor<'a> {
    binding: &'a str,
    accessed: FxHashSet<String>,
    used_whole: bool,
}

impl<'a> oxc_ast_visit::Visit<'a> for PropBindingVisitor<'a> {
    fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'a>) {
        // `props.foo`: record the member and do NOT descend into the object, so a
        // member access is not also counted as a bare whole-object reference.
        if let Expression::Identifier(ident) = &expr.object
            && ident.name.as_str() == self.binding
        {
            self.accessed.insert(expr.property.name.to_string());
            return;
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, expr);
    }

    fn visit_identifier_reference(&mut self, ident: &IdentifierReference<'a>) {
        // Any bare reference to the props binding that is NOT a `props.<member>`
        // object (those are short-circuited above) is a whole-object use.
        if ident.name.as_str() == self.binding {
            self.used_whole = true;
        }
    }
}

/// Harvest an Astro component's `interface Props { ... }` (or
/// `type Props = { ... }`) declaration plus its `Astro.props` consumption from
/// the frontmatter program. Mirrors the Vue [`harvest_define_props`] contract
/// (same [`ComponentProp`] IR, same [`DefinePropsHarvest`] abstain flags) so the
/// shared `unused-component-prop` detector treats Astro like Vue/Svelte. The byte
/// spans are RELATIVE to the frontmatter body; the caller remaps them onto the
/// `.astro` source.
///
/// A prop's `used_in_script` is set when its destructured local is referenced
/// (via [`resolve_used_locals`]), when it is read as `Astro.props.<name>`, or
/// when it is read through a whole-object binding's `<binding>.<name>` member
/// access. `used_in_template` is left `false` here; the caller sets it from the
/// template-usage scan.
///
/// Abstains on the whole file (sets an abstain flag, no prop emitted) for: a
/// `Props` interface with an `extends` clause or a `type Props = <reference>`
/// alias (names unresolvable, `has_unharvestable_props`); a rest element in the
/// `Astro.props` destructure, a whole-object use of `Astro.props` (`const p =
/// Astro.props` then `p` passed/spread/returned, a bare `Astro.props` spread /
/// call argument, or a computed `Astro.props[expr]` access), all
/// `has_props_attrs_fallthrough`.
/// Accumulators gathered while scanning the frontmatter top-level statements for
/// the `Props` declaration and the `Astro.props` consumption.
#[derive(Default)]
struct AstroPropsScan {
    prop_names: Vec<(String, u32)>,
    destructured_locals: FxHashSet<String>,
    /// Prop names consumed via a NESTED destructure (`const { post: { id } } =
    /// Astro.props`): the outer key has no flat local binding, but decomposing it
    /// IS a use, so it is credited directly without abstaining sibling props.
    nested_consumed_props: FxHashSet<String>,
    /// prop name -> local binding name (for `const { name: alias } = Astro.props`).
    prop_aliases: FxHashMap<String, String>,
    /// `const props = Astro.props`: the whole-object binding name, used for
    /// `<binding>.<name>` member-access crediting.
    props_binding: Option<String>,
    /// Byte spans of the `Astro.props` occurrences that are destructure/binding
    /// inits, so the whole-object-use visitor does not treat them as opaque uses.
    handled_astro_props_spans: FxHashSet<u32>,
}

pub fn harvest_astro_props(program: &Program<'_>) -> DefinePropsHarvest {
    let mut harvest = DefinePropsHarvest::default();
    let mut scan = AstroPropsScan::default();

    for stmt in &program.body {
        scan_astro_props_statement(stmt, &mut scan, &mut harvest);
    }

    if scan.prop_names.is_empty() {
        return harvest;
    }

    // Direct `Astro.props.<name>` reads + whole-object uses of `Astro.props`.
    // Scoped so the visitor's borrow of `scan.handled_astro_props_spans` ends
    // before `scan.prop_names` is consumed below.
    let (member_used, whole_object_use) = {
        let mut visitor = AstroPropsVisitor {
            member_used: FxHashSet::default(),
            whole_object_use: false,
            handled_spans: &scan.handled_astro_props_spans,
        };
        oxc_ast_visit::Visit::visit_program(&mut visitor, program);
        (visitor.member_used, visitor.whole_object_use)
    };
    if whole_object_use {
        harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
    }

    // Script usage: resolved references for destructured locals, member access on
    // a whole-object `const props = Astro.props` binding, plus direct
    // `Astro.props.<name>` reads collected by the visitor.
    let used_locals = resolve_used_locals(program, &scan.destructured_locals);
    let (binding_member_used, binding_whole) = scan.props_binding.as_deref().map_or_else(
        || (FxHashSet::default(), false),
        |binding| collect_prop_binding_usage(program, binding),
    );
    if binding_whole {
        harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
    }

    for (name, span_start) in scan.prop_names {
        let local = scan
            .prop_aliases
            .get(&name)
            .cloned()
            .unwrap_or_else(|| name.clone());
        let used_in_script = used_locals.contains(&local)
            || member_used.contains(&name)
            || binding_member_used.contains(&name)
            || scan.nested_consumed_props.contains(&name);
        harvest.props.push(ComponentProp {
            name,
            local,
            span_start,
            used_in_script,
            used_in_template: false,
            // One component per `.astro` file; the detector derives the name from
            // the file stem, so this stays empty (as for Vue/Svelte).
            component: String::new(),
            used_outside_forward: false,
        });
    }
    harvest
}

/// Process one top-level frontmatter statement, folding any `Props`
/// interface/type declaration or `Astro.props` consumption into the accumulators.
fn scan_astro_props_statement(
    stmt: &Statement<'_>,
    scan: &mut AstroPropsScan,
    harvest: &mut DefinePropsHarvest,
) {
    // The `Props` interface / type alias may be bare or `export`-wrapped.
    if let Some(decl) = props_interface_declaration(stmt) {
        if decl.extends.is_empty() {
            collect_ts_signature_props(&decl.body.body, &mut scan.prop_names);
        } else {
            // `interface Props extends ImportedBase`: the inherited names require
            // cross-file resolution. Abstain.
            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
        }
        return;
    }
    if let Some(alias) = props_type_alias_declaration(stmt) {
        match &alias.type_annotation {
            TSType::TSTypeLiteral(lit) => {
                collect_ts_signature_props(&lit.members, &mut scan.prop_names);
            }
            // `type Props = ImportedType` / union / intersection: unresolvable.
            _ => {
                harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
            }
        }
        return;
    }

    if let Statement::VariableDeclaration(decl) = stmt {
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            let Some(astro_props) = unwrap_astro_props_expr(init) else {
                continue;
            };
            // Mark this `Astro.props` occurrence as a destructure/binding init so
            // the whole-object-use visitor does not treat it as an opaque use.
            scan.handled_astro_props_spans
                .insert(astro_props.span.start);
            bind_astro_props_target(&declarator.id, scan, harvest);
        }
    }
}

/// The `Props` interface declaration of a top-level statement (bare or
/// `export`-wrapped), or `None`.
fn props_interface_declaration<'a, 'b>(
    stmt: &'b Statement<'a>,
) -> Option<&'b TSInterfaceDeclaration<'a>> {
    let decl = match stmt {
        Statement::TSInterfaceDeclaration(decl) => decl.as_ref(),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::TSInterfaceDeclaration(decl) => decl.as_ref(),
            _ => return None,
        },
        _ => return None,
    };
    (decl.id.name.as_str() == "Props").then_some(decl)
}

/// The `Props` type-alias declaration of a top-level statement (bare or
/// `export`-wrapped), or `None`.
fn props_type_alias_declaration<'a, 'b>(
    stmt: &'b Statement<'a>,
) -> Option<&'b TSTypeAliasDeclaration<'a>> {
    let alias = match stmt {
        Statement::TSTypeAliasDeclaration(alias) => alias.as_ref(),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::TSTypeAliasDeclaration(alias) => alias.as_ref(),
            _ => return None,
        },
        _ => return None,
    };
    (alias.id.name.as_str() == "Props").then_some(alias)
}

/// Push each property-signature name of an interface / type-literal member list
/// onto `prop_names`. Method / index / call signatures are not props and are
/// skipped.
fn collect_ts_signature_props(members: &[TSSignature<'_>], prop_names: &mut Vec<(String, u32)>) {
    for member in members {
        if let TSSignature::TSPropertySignature(sig) = member
            && let Some(name) = property_key_name(&sig.key)
        {
            prop_names.push((name, sig.span.start));
        }
    }
}

/// Whether a static-member expression is `Astro.props`.
fn is_astro_props(member: &StaticMemberExpression<'_>) -> bool {
    member.property.name.as_str() == "props"
        && matches!(&member.object, Expression::Identifier(id) if id.name.as_str() == "Astro")
}

/// Unwrap an expression to the inner `Astro.props` member access, peeling `as` /
/// `satisfies` / parentheses. Returns `None` for anything else.
fn unwrap_astro_props_expr<'a, 'b>(
    expr: &'b Expression<'a>,
) -> Option<&'b StaticMemberExpression<'a>> {
    match expr {
        Expression::StaticMemberExpression(member) if is_astro_props(member) => Some(member),
        Expression::TSAsExpression(as_expr) => unwrap_astro_props_expr(&as_expr.expression),
        Expression::TSSatisfiesExpression(sat) => unwrap_astro_props_expr(&sat.expression),
        Expression::ParenthesizedExpression(paren) => unwrap_astro_props_expr(&paren.expression),
        _ => None,
    }
}

/// Bind the `const PATTERN = Astro.props` target: an object pattern collects
/// destructured locals (a rest element abstains); a simple identifier
/// (`const props = Astro.props`) records the whole-object binding for later
/// `<binding>.<name>` member-access crediting.
fn bind_astro_props_target(
    id: &BindingPattern<'_>,
    scan: &mut AstroPropsScan,
    harvest: &mut DefinePropsHarvest,
) {
    match id {
        BindingPattern::BindingIdentifier(ident) => {
            scan.props_binding = Some(ident.name.to_string());
        }
        BindingPattern::ObjectPattern(pattern) => {
            for prop in &pattern.properties {
                if let Some(local) = binding_local_name(&prop.value) {
                    scan.destructured_locals.insert(local.to_string());
                    if let Some(prop_name) = property_key_name(&prop.key) {
                        scan.prop_aliases.insert(prop_name, local.to_string());
                    }
                } else if let Some(prop_name) = property_key_name(&prop.key) {
                    // A nested object/array destructure (`{ post: { id, data } }`):
                    // `binding_local_name` is `None` for non-flat patterns, but
                    // decomposing the prop into sub-bindings consumes it. Credit
                    // the outer key so sibling props stay checkable.
                    scan.nested_consumed_props.insert(prop_name);
                } else {
                    // A computed key over a nested pattern (`{ [k]: { x } }`):
                    // the declared prop name is unknowable. Abstain.
                    harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                }
            }
            if pattern.rest.is_some() {
                harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
            }
        }
        // An array destructure of `Astro.props` (`const [a, b] = Astro.props`):
        // the init span is already marked handled, so the whole-object-use
        // visitor skips it; without an abstain here the declared interface props
        // would look unused. The shape is runtime-broken for an object, but
        // abstaining keeps the zero-FP guarantee airtight.
        // An array destructure (`const [a, b] = Astro.props`, runtime-broken for
        // an object) or a top-level assignment pattern binds no enumerable props;
        // abstain rather than risk a false flag, mirroring the Svelte harvest's
        // conservative catch-all.
        BindingPattern::ArrayPattern(_) | BindingPattern::AssignmentPattern(_) => {
            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
        }
    }
}

/// Walks the frontmatter program for `Astro.props.<name>` member reads and bare
/// (whole-object) `Astro.props` uses.
struct AstroPropsVisitor<'h> {
    member_used: FxHashSet<String>,
    whole_object_use: bool,
    handled_spans: &'h FxHashSet<u32>,
}

impl<'a> oxc_ast_visit::Visit<'a> for AstroPropsVisitor<'_> {
    fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'a>) {
        // `Astro.props.<name>`: the object is itself `Astro.props`. Record the
        // member and do NOT descend, so the inner `Astro.props` is consumed as a
        // member object rather than counted as a bare whole-object use.
        if let Expression::StaticMemberExpression(inner) = &expr.object
            && is_astro_props(inner)
        {
            self.member_used.insert(expr.property.name.to_string());
            return;
        }
        // A bare `Astro.props` (a destructure/binding init, a spread, or a call
        // argument). Destructure/binding inits are recorded in `handled_spans`;
        // anything else is a whole-object use that consumes every prop opaquely.
        if is_astro_props(expr) {
            if !self.handled_spans.contains(&expr.span.start) {
                self.whole_object_use = true;
            }
            return;
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, expr);
    }
}

/// Result of harvesting `defineEmits` from a `<script setup>` program for the
/// `unused-component-emit` detector. Mirrors [`DefinePropsHarvest`].
#[derive(Debug, Default)]
pub struct DefineEmitsHarvest {
    /// Declared emit events with their span and `used` flag. An event is `used`
    /// when the bound emit name is called as `emit('<name>')` somewhere in the
    /// program.
    pub emits: Vec<ComponentEmit>,
    /// `defineEmits` had a type-reference type argument (`defineEmits<MyEmits>()`)
    /// or another non-literal form, so the event names are unharvestable.
    pub has_unharvestable_emits: bool,
    /// An `emit(<nonLiteral>)` call was seen: the emitted event cannot be known,
    /// so the detector abstains on the whole file.
    pub has_dynamic_emit: bool,
    /// The emit binding was used as a WHOLE value (passed to a function,
    /// returned, or spread), which can emit any event opaquely. Abstain.
    pub has_emit_whole_object_use: bool,
    /// The `defineEmits` return binding name (`const emit = defineEmits(...)`),
    /// used by the template scanner to credit `<emit>('<name>')` calls in the
    /// template. `None` when no harvestable bound emit exists.
    pub emit_binding: Option<String>,
    /// VueUse model refs with the `update:` events of their setters.
    pub model_refs: Vec<(String, Vec<String>)>,
}

/// Harvest `defineEmits` declared event names, abstain flags, and per-event
/// `used` status from a `<script setup>` program. The byte spans returned are
/// RELATIVE to the script body; the caller remaps them onto the SFC source.
///
/// Three declaration forms are harvested:
/// 1. Type tuple-call: `defineEmits<{ (e: 'foo'): void; (e: 'bar', n: number): void }>()`.
/// 2. Type object (Vue 3.3+): `defineEmits<{ foo: [x: string]; bar: [] }>()`.
/// 3. Runtime array: `defineEmits(['foo', 'bar'])`.
///
/// A type-reference type argument or any non-literal form sets
/// `has_unharvestable_emits` (abstain). The `defineEmits` return MUST be bound to
/// a name (`const emit = defineEmits(...)`) for usage to be trackable; a bare
/// unbound `defineEmits([...])` sets `has_unharvestable_emits` (the component
/// cannot emit, usage is untrackable, so abstain).
pub fn harvest_define_emits(program: &Program<'_>) -> DefineEmitsHarvest {
    let mut harvest = DefineEmitsHarvest::default();

    let mut emit_return_binding: Option<String> = None;
    let mut emit_names: Vec<(String, u32)> = Vec::new();

    for stmt in &program.body {
        scan_define_emits_statement(
            stmt,
            &mut emit_names,
            &mut emit_return_binding,
            &mut harvest,
        );
    }

    if emit_names.is_empty() {
        return harvest;
    }

    // Without a bound emit name, every declared event is untrackable. Abstain.
    let Some(binding) = emit_return_binding else {
        harvest.has_unharvestable_emits = true;
        return harvest;
    };

    finalize_define_emits(program, emit_names, binding, &mut harvest);
    harvest
}

/// Process one top-level statement for the `defineEmits` declaration, folding
/// declared event names and the return binding into the accumulators.
fn scan_define_emits_statement(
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
                    collect_define_emits_names(call, emit_names, harvest);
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
            // Bare `defineEmits(...)` with no binding: the component cannot
            // emit through a name we can track. Abstain.
            if let Some(call) = unwrap_define_emits_call(&expr_stmt.expression) {
                if emit_names.is_empty() && !harvest.has_unharvestable_emits {
                    collect_define_emits_names(call, emit_names, harvest);
                }
                harvest.has_unharvestable_emits = true;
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
    binding: String,
    harvest: &mut DefineEmitsHarvest,
) {
    let mut visitor = EmitBindingVisitor {
        binding: &binding,
        emitted: FxHashSet::default(),
        has_dynamic_emit: false,
        used_whole: false,
    };
    oxc_ast_visit::Visit::visit_program(&mut visitor, program);
    harvest.has_dynamic_emit |= visitor.has_dynamic_emit;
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

    harvest.emit_binding = Some(binding);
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

/// Collect emit event names from a `defineEmits(...)` call: the type tuple-call
/// signatures, the type object-literal property names, or the runtime
/// string-literal array elements. A type reference or non-literal form sets
/// `has_unharvestable_emits` and harvests nothing.
fn collect_define_emits_names(
    call: &CallExpression<'_>,
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    // Inline TS form: `defineEmits<{ ... }>()`.
    if let Some(type_args) = &call.type_arguments {
        if let Some(first) = type_args.params.first() {
            match first {
                TSType::TSTypeLiteral(lit) => {
                    for member in &lit.members {
                        match member {
                            // Tuple-call form: `(e: 'foo'): void`. The first
                            // parameter's string-literal type is the event name.
                            TSSignature::TSCallSignatureDeclaration(sig) => {
                                if let Some((name, span_start)) = call_signature_event_name(sig) {
                                    emit_names.push((name, span_start));
                                } else {
                                    harvest.has_unharvestable_emits = true;
                                }
                            }
                            // Object form (Vue 3.3+): `foo: [x: string]`. The
                            // property name is the event name.
                            TSSignature::TSPropertySignature(sig) => {
                                if let Some(name) = property_key_name(&sig.key) {
                                    emit_names.push((name, sig.span.start));
                                }
                            }
                            _ => harvest.has_unharvestable_emits = true,
                        }
                    }
                }
                // A type reference (`defineEmits<MyEmits>()`) or any non-literal
                // type argument: names require cross-file resolution. Abstain.
                _ => harvest.has_unharvestable_emits = true,
            }
        }
        return;
    }

    // Runtime array form: `defineEmits(['foo', 'bar'])`.
    if let Some(first) = call.arguments.first().and_then(|arg| arg.as_expression()) {
        match first {
            Expression::ArrayExpression(arr) => {
                for element in &arr.elements {
                    if let ArrayExpressionElement::StringLiteral(lit) = element {
                        emit_names.push((lit.value.text().into_owned(), lit.span.start));
                    } else if !matches!(element, ArrayExpressionElement::Elision(_)) {
                        harvest.has_unharvestable_emits = true;
                    }
                }
            }
            // A non-array runtime argument (an object validator, an identifier,
            // a call): unharvestable in v1. Abstain.
            _ => harvest.has_unharvestable_emits = true,
        }
    }
}

/// The first parameter's string-literal type from a `TSCallSignatureDeclaration`
/// member (`(e: 'foo'): void`), with the signature's start as the span anchor.
fn call_signature_event_name(sig: &TSCallSignatureDeclaration<'_>) -> Option<(String, u32)> {
    let first = sig.params.items.first()?;
    let type_annotation = first.type_annotation.as_deref()?;
    if let TSType::TSLiteralType(lit) = &type_annotation.type_annotation
        && let TSLiteral::StringLiteral(str_lit) = &lit.literal
    {
        return Some((str_lit.value.text().into_owned(), sig.span.start));
    }
    None
}

/// Inspect every use of the `defineEmits` return binding: collect the event names
/// emitted via `<binding>('<name>')`, report a dynamic `<binding>(<nonLiteral>)`
/// emit (event unknowable), and report whether the binding is ever used as a
/// WHOLE value (passed / returned / spread), all of which force a whole-file
/// abstain.
struct EmitBindingVisitor<'a> {
    binding: &'a str,
    emitted: FxHashSet<String>,
    has_dynamic_emit: bool,
    used_whole: bool,
}

impl<'a> oxc_ast_visit::Visit<'a> for EmitBindingVisitor<'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // `emit('event')` / `emit('event', payload)`: the bound emit name called
        // with a string-literal first argument credits that event as used.
        if let Expression::Identifier(ident) = &call.callee
            && ident.name.as_str() == self.binding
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
        if ident.name.as_str() == self.binding {
            self.used_whole = true;
        }
    }
}

// -- Vue Options API (`export default { props, emits, ... }` and
// `export default defineComponent({ props, emits, ... })`) --------------------
//
// The setup harvest above reads `defineProps` / `defineEmits` macros from a
// `<script setup>` block. The Options API instead declares the same contract as
// keys on the component-options object: `props` / `emits` declare the names,
// `this.<prop>` reads them, and `this.$emit('<name>')` fires events. The harvest
// here finds that options object (a default-export object literal, or the first
// argument of `defineComponent(...)`), reuses the same `ComponentProp` /
// `ComponentEmit` IR and abstain-flag structs the setup versions return, and
// computes per-prop / per-emit usage from a `this.*` walk over the whole script.
//
// Whole-component abstains (set the existing flags so the detector skips the
// file): `mixins: [...]` and an Options-API `extends:` key (a mixin / base may
// read a prop or fire an emit invisibly to the per-component scan), a dynamic
// `this[<computed>]` access, an unharvestable `props` / `emits` value (an
// identifier, a spread, or a `defineComponent<Type>()` type generic with no
// runtime object), and a dynamic `this.$emit(<nonLiteral>)`.

/// Locate the Vue Options API component-options object in a non-setup `<script>`
/// program: the `export default { ... }` object literal, or the first-argument
/// object of `export default defineComponent({ ... })`. A
/// `defineComponent<Type>()` type-generic form (no runtime object argument) is
/// reported via `has_type_generic` so the caller can abstain. Returns `None`
/// when no options object is present (a non-component script).
fn find_options_object<'a, 'b>(
    program: &'b Program<'a>,
    has_type_generic: &mut bool,
) -> Option<&'b ObjectExpression<'a>> {
    for stmt in &program.body {
        let Statement::ExportDefaultDeclaration(export) = stmt else {
            continue;
        };
        let Some(expr) = export.declaration.as_expression() else {
            continue;
        };
        match expr {
            // `export default { ... }`.
            Expression::ObjectExpression(obj) => return Some(obj),
            // `export default defineComponent({ ... })` / `defineComponent<T>()`.
            Expression::CallExpression(call) => {
                if simple_callee_name(&call.callee) != Some("defineComponent") {
                    return None;
                }
                // `defineComponent<Props>()`: the runtime object is absent and the
                // prop names live in a type the per-file scan cannot resolve.
                if call.type_arguments.is_some()
                    && !call
                        .arguments
                        .first()
                        .and_then(|arg| arg.as_expression())
                        .is_some_and(|e| matches!(e, Expression::ObjectExpression(_)))
                {
                    *has_type_generic = true;
                    return None;
                }
                if let Some(Expression::ObjectExpression(obj)) =
                    call.arguments.first().and_then(|arg| arg.as_expression())
                {
                    return Some(obj);
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

/// The value expression of an options-object property whose static key matches
/// `key`. Returns `None` for a spread, a computed key, or an absent key.
fn options_property_value<'a, 'b>(
    obj: &'b ObjectExpression<'a>,
    key: &str,
) -> Option<&'b Expression<'a>> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(p) = prop
            && property_key_name(&p.key).as_deref() == Some(key)
        {
            return Some(&p.value);
        }
    }
    None
}

/// Whether the options object carries a `mixins:` or `extends:` key. Either one
/// can read a prop or fire an emit from another file, invisible to the
/// per-component scan, so the whole component abstains. The `extends:` here is
/// an Options-API component-options KEY, not a JS `class X extends Y` clause.
fn options_has_mixin_or_extends(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|prop| {
        matches!(
            prop,
            ObjectPropertyKind::ObjectProperty(p)
                if matches!(property_key_name(&p.key).as_deref(), Some("mixins" | "extends"))
        )
    })
}

/// Whether the options object declares a `setup(...)` method (or `setup:` value
/// property). A `setup` receives the props object as its first parameter and can
/// read any prop opaquely, so the caller credits a whole-object props use.
fn options_has_setup_method(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(p) => {
            property_key_name(&p.key).as_deref() == Some("setup")
        }
        ObjectPropertyKind::SpreadProperty(_) => false,
    })
}

/// Harvest Options-API declared props and abstain flags from a non-setup
/// `<script>` program. Reuses [`DefinePropsHarvest`]: `props` carries the
/// declared names with `used_in_script` set from a `this.<prop>` read walk;
/// `has_unharvestable_props` abstains the whole file. Byte spans are RELATIVE to
/// the script body; the caller remaps them onto the SFC source.
pub fn harvest_options_api_props(program: &Program<'_>) -> DefinePropsHarvest {
    let mut harvest = DefinePropsHarvest::default();

    let mut has_type_generic = false;
    let Some(obj) = find_options_object(program, &mut has_type_generic) else {
        if has_type_generic {
            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
        }
        return harvest;
    };

    // A mixin / base component is an opaque additional source of prop reads.
    if options_has_mixin_or_extends(obj) {
        harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
    }

    // A `setup(props)` method receives the whole props object as its first
    // parameter and can consume any prop opaquely; credit conservatively as a
    // whole-object props use (the script-side analog of `v-bind="props"`) rather
    // than risk a false positive. Reuses the existing fallthrough abstain.
    if options_has_setup_method(obj) {
        harvest.flags = harvest.flags.with(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
    }

    let mut prop_names: Vec<(String, u32)> = Vec::new();
    if let Some(props_value) = options_property_value(obj, "props") {
        collect_options_prop_names(props_value, &mut prop_names, &mut harvest);
    }

    if prop_names.is_empty() {
        return harvest;
    }

    // `this.foo` reads (and a dynamic `this[<computed>]` whole-component abstain)
    // across the entire script: methods, computed, watch, lifecycle hooks, and a
    // `setup()` body that reads its `props` param is handled separately by the
    // caller (whole-object props use).
    let usage = collect_this_member_usage(program);
    if usage.has_dynamic_this {
        harvest.flags.insert(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
    }

    for (name, span_start) in prop_names {
        let used_in_script = usage.read.contains(&name);
        harvest.props.push(ComponentProp {
            name: name.clone(),
            // Options-API props have no destructure local; the declared name is
            // also the template-credit name, mirroring the setup non-destructure
            // form. Default the local to the prop name.
            local: name,
            span_start,
            used_in_script,
            used_in_template: false,
            // Vue: one component per `.vue` file; the detector derives the name
            // from the file stem, so this stays empty.
            component: String::new(),
            // React-only forward-vs-consume signal; Vue does not compute it.
            used_outside_forward: false,
        });
    }

    harvest
}

/// Collect prop names from the `props:` value of an Options-API component. The
/// array form (`props: ['foo', 'bar']`) credits each string-literal element; the
/// object form (`props: { foo: {...}, bar: Number }`) credits each static object
/// key. An identifier (`props: sharedProps`), a spread, a non-string array
/// element, or any other shape sets `has_unharvestable_props` (abstain).
fn collect_options_prop_names(
    value: &Expression<'_>,
    prop_names: &mut Vec<(String, u32)>,
    harvest: &mut DefinePropsHarvest,
) {
    match value {
        // `props: { foo: { type: String }, bar: Number }`.
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        if let Some(name) = property_key_name(&p.key) {
                            // Anchor on the property span, matching the setup
                            // object form (`p.span.start`).
                            prop_names.push((name, p.span.start));
                        } else {
                            // A computed key (`[dynamic]: {...}`) hides the name.
                            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                        }
                    }
                    // `{ ...sharedProps }` hides names: abstain.
                    ObjectPropertyKind::SpreadProperty(_) => {
                        harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                    }
                }
            }
        }
        // `props: ['foo', 'bar']`.
        Expression::ArrayExpression(arr) => {
            for element in &arr.elements {
                if let ArrayExpressionElement::StringLiteral(lit) = element {
                    prop_names.push((lit.value.text().into_owned(), lit.span.start));
                } else if !matches!(element, ArrayExpressionElement::Elision(_)) {
                    harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
                }
            }
        }
        // `props: sharedProps` (an identifier) or any other shape: unharvestable.
        _ => {
            harvest.flags = harvest.flags.with(PropFlags::HAS_UNHARVESTABLE_PROPS);
        }
    }
}

/// Harvest Options-API declared emit events and abstain flags from a non-setup
/// `<script>` program. Reuses [`DefineEmitsHarvest`]: each event's `used` flag is
/// set from a `this.$emit('<name>')` script call; a `this.$emit(<nonLiteral>)`
/// sets `has_dynamic_emit`. Byte spans are RELATIVE to the script body; the
/// caller remaps them onto the SFC source.
pub fn harvest_options_api_emits(program: &Program<'_>) -> DefineEmitsHarvest {
    let mut harvest = DefineEmitsHarvest::default();

    let mut has_type_generic = false;
    let Some(obj) = find_options_object(program, &mut has_type_generic) else {
        if has_type_generic {
            harvest.has_unharvestable_emits = true;
        }
        return harvest;
    };

    // A mixin / base component may fire an emit invisibly to the scan.
    if options_has_mixin_or_extends(obj) {
        harvest.has_unharvestable_emits = true;
    }

    // A `setup(props, { emit })` method can fire bare `emit('name')` calls
    // through the context binding, which the `this.$emit` walk cannot see.
    // Abstain the whole component's emit findings (mirrors the props side,
    // which sets has_props_attrs_fallthrough for the same reason).
    if options_has_setup_method(obj) {
        harvest.has_dynamic_emit = true;
    }

    let mut emit_names: Vec<(String, u32)> = Vec::new();
    if let Some(emits_value) = options_property_value(obj, "emits") {
        collect_options_emit_names(emits_value, &mut emit_names, &mut harvest);
    }

    if emit_names.is_empty() {
        return harvest;
    }

    let usage = collect_this_member_usage(program);
    harvest.has_dynamic_emit |= usage.has_dynamic_emit;

    for (name, span_start) in emit_names {
        let used = usage.emitted.contains(&name);
        harvest.emits.push(ComponentEmit {
            name,
            span_start,
            used,
        });
    }

    harvest
}

/// Collect emit event names from the `emits:` value of an Options-API component.
/// The array form (`emits: ['save']`) credits each string-literal element; the
/// object form (`emits: { save: payload => true }`) credits each static object
/// key. An identifier, a spread, a non-string array element, or any other shape
/// sets `has_unharvestable_emits` (abstain).
fn collect_options_emit_names(
    value: &Expression<'_>,
    emit_names: &mut Vec<(String, u32)>,
    harvest: &mut DefineEmitsHarvest,
) {
    match value {
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        if let Some(name) = property_key_name(&p.key) {
                            emit_names.push((name, p.span.start));
                        } else {
                            harvest.has_unharvestable_emits = true;
                        }
                    }
                    ObjectPropertyKind::SpreadProperty(_) => {
                        harvest.has_unharvestable_emits = true;
                    }
                }
            }
        }
        Expression::ArrayExpression(arr) => {
            for element in &arr.elements {
                if let ArrayExpressionElement::StringLiteral(lit) = element {
                    emit_names.push((lit.value.text().into_owned(), lit.span.start));
                } else if !matches!(element, ArrayExpressionElement::Elision(_)) {
                    harvest.has_unharvestable_emits = true;
                }
            }
        }
        _ => harvest.has_unharvestable_emits = true,
    }
}

/// Result of walking a non-setup `<script>` program for `this.*` usage shared by
/// the Options-API prop and emit harvests.
#[derive(Debug, Default)]
struct ThisMemberUsage {
    /// Prop names read via `this.<name>` (any static-member read).
    read: FxHashSet<String>,
    /// Emit event names fired via `this.$emit('<name>')` (string-literal arg).
    emitted: FxHashSet<String>,
    /// A `this[<computed>]` dynamic member access was seen: a prop could be read
    /// opaquely, so the whole component abstains its prop findings.
    has_dynamic_this: bool,
    /// A `this.$emit(<nonLiteral>)` was seen: the event is unknowable, so the
    /// whole component abstains its emit findings.
    has_dynamic_emit: bool,
}

/// Walk every `this.*` access in the program. `this.<name>` (static member)
/// credits a prop read; `this[<computed>]` sets the dynamic-this abstain; a
/// `this.$emit('<name>')` call credits an emit, while `this.$emit(<nonLiteral>)`
/// sets the dynamic-emit abstain.
fn collect_this_member_usage(program: &Program<'_>) -> ThisMemberUsage {
    let mut visitor = ThisMemberVisitor {
        usage: ThisMemberUsage::default(),
    };
    oxc_ast_visit::Visit::visit_program(&mut visitor, program);
    visitor.usage
}

struct ThisMemberVisitor {
    usage: ThisMemberUsage,
}

impl<'a> oxc_ast_visit::Visit<'a> for ThisMemberVisitor {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // `this.$emit('event')` / `this.$emit('event', payload)`: a string-literal
        // first arg credits that event; a non-literal first arg is a dynamic emit.
        if let Expression::StaticMemberExpression(member) = &call.callee
            && matches!(member.object, Expression::ThisExpression(_))
            && member.property.name.as_str() == "$emit"
        {
            match call.arguments.first().and_then(|arg| arg.as_expression()) {
                Some(Expression::StringLiteral(lit)) => {
                    self.usage.emitted.insert(lit.value.text().into_owned());
                }
                // `this.$emit(someVar)` / `this.$emit()`: event unknowable.
                _ => self.usage.has_dynamic_emit = true,
            }
            // Walk the arguments (a payload may read a prop via `this.<name>`).
            for arg in &call.arguments {
                if let Some(expr) = arg.as_expression() {
                    self.visit_expression(expr);
                }
            }
            return;
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        // `this.foo`: credit a prop read. `this.$emit` member handled at the call
        // site above; record `$`-prefixed instance API reads too (harmless, no
        // prop is named with a leading `$`).
        if matches!(member.object, Expression::ThisExpression(_)) {
            self.usage.read.insert(member.property.name.to_string());
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        // `this[<computed>]`: a prop could be read by a name we cannot resolve.
        if matches!(member.object, Expression::ThisExpression(_)) {
            self.usage.has_dynamic_this = true;
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, member);
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::*;

    /// Parse `source` as TypeScript module syntax and call `f` with the resulting
    /// `Program`. The allocator must outlive the `Program`, so both are created
    /// inside the closure boundary via a callback pattern.
    fn with_ts_program<F, R>(source: &str, f: F) -> R
    where
        F: for<'a> FnOnce(&oxc_ast::ast::Program<'a>) -> R,
    {
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::ts()).parse();
        f(&parser_return.program)
    }

    // ------------------------------------------------------------------
    // defineProps: runtime object form (lines 377-392 range, 363-408)
    // ------------------------------------------------------------------

    #[test]
    fn define_props_runtime_object_harvests_names() {
        with_ts_program(
            "const props = defineProps({ foo: String, bar: Number })",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(
                    h.props.iter().any(|p| p.name == "foo"),
                    "expected foo in props"
                );
                assert!(
                    h.props.iter().any(|p| p.name == "bar"),
                    "expected bar in props"
                );
                assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    #[test]
    fn define_props_runtime_array_harvests_names() {
        with_ts_program("const props = defineProps(['title', 'count'])", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.props.iter().any(|p| p.name == "title"));
            assert!(h.props.iter().any(|p| p.name == "count"));
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn define_props_type_literal_harvests_names() {
        with_ts_program(
            "const props = defineProps<{ foo: string; bar?: number }>()",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(h.props.iter().any(|p| p.name == "foo"));
                assert!(h.props.iter().any(|p| p.name == "bar"));
                assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    #[test]
    fn define_props_type_reference_sets_unharvestable() {
        with_ts_program("const props = defineProps<MyProps>()", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.props.is_empty());
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn define_props_runtime_object_spread_sets_unharvestable() {
        with_ts_program("const props = defineProps({ ...baseProps })", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn define_props_runtime_non_object_arg_sets_unharvestable() {
        with_ts_program("const props = defineProps(sharedProps)", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn define_props_array_non_literal_element_sets_unharvestable() {
        with_ts_program("const props = defineProps([computedName])", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    // ------------------------------------------------------------------
    // withDefaults (lines 319-322)
    // ------------------------------------------------------------------

    #[test]
    fn with_defaults_unwraps_define_props() {
        with_ts_program(
            "const props = withDefaults(defineProps<{ size: string }>(), { size: 'md' })",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(h.props.iter().any(|p| p.name == "size"));
                assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    // ------------------------------------------------------------------
    // defineModel / defineExpose detection on bound variable (lines 87-92, 338-342)
    // ------------------------------------------------------------------

    #[test]
    fn define_model_assigned_form_sets_flag() {
        with_ts_program(
            "const props = defineProps(['x']); const m = defineModel()",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_DEFINE_MODEL));
            },
        );
    }

    #[test]
    fn define_expose_assigned_form_sets_flag() {
        with_ts_program(
            "const props = defineProps(['x']); const e = defineExpose({ count: 1 })",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_DEFINE_EXPOSE));
            },
        );
    }

    #[test]
    fn unknown_macro_callee_does_not_set_flags() {
        with_ts_program(
            "const props = defineProps(['x']); const x = someFn()",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(!h.flags.contains(PropFlags::HAS_DEFINE_MODEL));
                assert!(!h.flags.contains(PropFlags::HAS_DEFINE_EXPOSE));
            },
        );
    }

    // ------------------------------------------------------------------
    // Bare ExpressionStatement defineProps (lines 109-121)
    // ------------------------------------------------------------------

    #[test]
    fn bare_define_props_expression_statement_harvests_names() {
        with_ts_program("defineProps(['alpha', 'beta'])", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.props.iter().any(|p| p.name == "alpha"));
            assert!(h.props.iter().any(|p| p.name == "beta"));
        });
    }

    #[test]
    fn non_define_props_expression_statement_ignored() {
        with_ts_program("console.log('hello')", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.props.is_empty());
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    // ------------------------------------------------------------------
    // bind_define_props_target: rest element fallthrough (lines 452-462)
    // ------------------------------------------------------------------

    #[test]
    fn destructure_rest_element_sets_fallthrough() {
        with_ts_program("const { foo, ...rest } = defineProps(['foo'])", |prog| {
            let h = harvest_define_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
        });
    }

    #[test]
    fn destructure_plain_props_no_fallthrough() {
        with_ts_program("const { foo } = defineProps(['foo'])", |prog| {
            let h = harvest_define_props(prog);
            assert!(!h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
        });
    }

    // ------------------------------------------------------------------
    // props return binding: member-access tracking (lines 512-529)
    // ------------------------------------------------------------------

    #[test]
    fn props_binding_member_access_marks_used_in_script() {
        with_ts_program(
            "
                const props = defineProps(['label', 'disabled'])
                console.log(props.label)
            ",
            |prog| {
                let h = harvest_define_props(prog);
                let label = h.props.iter().find(|p| p.name == "label");
                let disabled = h.props.iter().find(|p| p.name == "disabled");
                assert!(
                    label.is_some_and(|p| p.used_in_script),
                    "label should be used"
                );
                assert!(
                    disabled.is_some_and(|p| !p.used_in_script),
                    "disabled should be unused"
                );
            },
        );
    }

    #[test]
    fn props_binding_whole_object_use_sets_fallthrough() {
        with_ts_program(
            "
                const props = defineProps(['x'])
                return props
            ",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
            },
        );
    }

    // ------------------------------------------------------------------
    // Destructure with alias: used_in_script resolved by local name (142-144)
    // ------------------------------------------------------------------

    #[test]
    fn props_whole_object_use_sets_fallthrough_via_to_refs() {
        with_ts_program(
            "
                const props = defineProps(['a'])
                const r = toRefs(props)
            ",
            |prog| {
                let h = harvest_define_props(prog);
                assert!(
                    h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH),
                    "toRefs(props) is a whole-object use"
                );
            },
        );
    }

    #[test]
    fn destructure_alias_prop_used_via_local() {
        with_ts_program(
            "
                const { label: myLabel } = defineProps(['label'])
                console.log(myLabel)
            ",
            |prog| {
                let h = harvest_define_props(prog);
                let prop = h
                    .props
                    .iter()
                    .find(|p| p.name == "label")
                    .expect("label prop");
                assert_eq!(prop.local, "myLabel");
                assert!(prop.used_in_script);
            },
        );
    }

    // ------------------------------------------------------------------
    // defineEmits: runtime array form (lines 734-751, 611-636)
    // ------------------------------------------------------------------

    #[test]
    fn define_emits_runtime_array_harvests_events() {
        with_ts_program("const emit = defineEmits(['save', 'cancel'])", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.emits.iter().any(|e| e.name == "save"));
            assert!(h.emits.iter().any(|e| e.name == "cancel"));
            assert!(!h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_marks_used_event_called_with_string_literal() {
        with_ts_program(
            "
                const emit = defineEmits(['save', 'cancel'])
                emit('save')
            ",
            |prog| {
                let h = harvest_define_emits(prog);
                let save = h.emits.iter().find(|e| e.name == "save");
                let cancel = h.emits.iter().find(|e| e.name == "cancel");
                assert!(save.is_some_and(|e| e.used), "save should be used");
                assert!(cancel.is_some_and(|e| !e.used), "cancel should be unused");
            },
        );
    }

    #[test]
    fn define_emits_type_literal_tuple_form_harvests_events() {
        with_ts_program(
            "const emit = defineEmits<{ (e: 'click'): void; (e: 'change', val: string): void }>()",
            |prog| {
                let h = harvest_define_emits(prog);
                assert!(h.emits.iter().any(|e| e.name == "click"));
                assert!(h.emits.iter().any(|e| e.name == "change"));
                assert!(!h.has_unharvestable_emits);
            },
        );
    }

    #[test]
    fn define_emits_type_object_form_harvests_events() {
        with_ts_program(
            "const emit = defineEmits<{ update: [val: string]; reset: [] }>()",
            |prog| {
                let h = harvest_define_emits(prog);
                assert!(h.emits.iter().any(|e| e.name == "update"));
                assert!(h.emits.iter().any(|e| e.name == "reset"));
                assert!(!h.has_unharvestable_emits);
            },
        );
    }

    #[test]
    fn define_emits_type_reference_sets_unharvestable() {
        with_ts_program("const emit = defineEmits<MyEmits>()", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_runtime_non_array_arg_sets_unharvestable() {
        with_ts_program("const emit = defineEmits(sharedEmits)", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_non_string_array_element_sets_unharvestable() {
        with_ts_program("const emit = defineEmits([computedEvent])", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_no_binding_sets_unharvestable() {
        // Bare defineEmits without a bound variable: usage untrackable.
        with_ts_program("defineEmits(['save'])", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_destructured_binding_sets_unharvestable() {
        // Destructured defineEmits binding: can't track the emit fn name.
        with_ts_program("const { save } = defineEmits(['save'])", |prog| {
            let h = harvest_define_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn define_emits_dynamic_call_sets_has_dynamic_emit() {
        with_ts_program(
            "
                const emit = defineEmits(['save'])
                emit(eventName)
            ",
            |prog| {
                let h = harvest_define_emits(prog);
                assert!(h.has_dynamic_emit);
            },
        );
    }

    #[test]
    fn define_emits_whole_object_use_sets_flag() {
        // Passing `emit` to a function is a whole-value use.
        with_ts_program(
            "
                const emit = defineEmits(['save'])
                someWrapper(emit)
            ",
            |prog| {
                let h = harvest_define_emits(prog);
                assert!(h.has_emit_whole_object_use);
            },
        );
    }

    // ------------------------------------------------------------------
    // Options API props (lines 849-881, 936-938, 969-971, 1015-1054)
    // ------------------------------------------------------------------

    #[test]
    fn options_api_props_object_form_harvests_names() {
        with_ts_program(
            "export default { props: { title: String, count: Number } }",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.props.iter().any(|p| p.name == "title"));
                assert!(h.props.iter().any(|p| p.name == "count"));
                assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    #[test]
    fn options_api_props_array_form_harvests_names() {
        with_ts_program("export default { props: ['label', 'disabled'] }", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(h.props.iter().any(|p| p.name == "label"));
            assert!(h.props.iter().any(|p| p.name == "disabled"));
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn options_api_props_identifier_sets_unharvestable() {
        with_ts_program("export default { props: sharedProps }", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn options_api_props_spread_in_object_sets_unharvestable() {
        with_ts_program("export default { props: { ...base } }", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn options_api_props_marks_used_via_this() {
        with_ts_program(
            "
                export default {
                    props: { title: String, count: Number },
                    mounted() { console.log(this.title) }
                }
            ",
            |prog| {
                let h = harvest_options_api_props(prog);
                let title = h.props.iter().find(|p| p.name == "title");
                let count = h.props.iter().find(|p| p.name == "count");
                assert!(
                    title.is_some_and(|p| p.used_in_script),
                    "title should be used"
                );
                assert!(
                    count.is_some_and(|p| !p.used_in_script),
                    "count should be unused"
                );
            },
        );
    }

    #[test]
    fn options_api_define_component_harvests_props() {
        with_ts_program(
            "export default defineComponent({ props: ['name'] })",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.props.iter().any(|p| p.name == "name"));
            },
        );
    }

    #[test]
    fn options_api_define_component_type_generic_sets_unharvestable() {
        with_ts_program("export default defineComponent<MyProps>()", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn options_api_mixin_sets_unharvestable() {
        with_ts_program(
            "export default { mixins: [BaseMixin], props: ['x'] }",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    #[test]
    fn options_api_extends_sets_unharvestable() {
        with_ts_program(
            "export default { extends: BaseComponent, props: ['x'] }",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
            },
        );
    }

    #[test]
    fn options_api_setup_method_sets_fallthrough() {
        with_ts_program(
            "export default { props: ['x'], setup(props) { return {} } }",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
            },
        );
    }

    #[test]
    fn options_api_dynamic_this_access_sets_fallthrough() {
        with_ts_program(
            "
                export default {
                    props: ['x'],
                    mounted() { const k = 'x'; return this[k] }
                }
            ",
            |prog| {
                let h = harvest_options_api_props(prog);
                assert!(h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
            },
        );
    }

    // ------------------------------------------------------------------
    // Options API emits (lines 1042-1095, 1081-1083, 1114-1135)
    // ------------------------------------------------------------------

    #[test]
    fn options_api_emits_array_form_harvests_events() {
        with_ts_program("export default { emits: ['save', 'cancel'] }", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.emits.iter().any(|e| e.name == "save"));
            assert!(h.emits.iter().any(|e| e.name == "cancel"));
            assert!(!h.has_unharvestable_emits);
        });
    }

    #[test]
    fn options_api_emits_object_form_harvests_events() {
        with_ts_program(
            "export default { emits: { save: null, cancel: null } }",
            |prog| {
                let h = harvest_options_api_emits(prog);
                assert!(h.emits.iter().any(|e| e.name == "save"));
                assert!(h.emits.iter().any(|e| e.name == "cancel"));
            },
        );
    }

    #[test]
    fn options_api_emits_marks_used_via_this_emit() {
        with_ts_program(
            "
                export default {
                    emits: ['save', 'cancel'],
                    methods: { onSave() { this.$emit('save') } }
                }
            ",
            |prog| {
                let h = harvest_options_api_emits(prog);
                let save = h.emits.iter().find(|e| e.name == "save");
                let cancel = h.emits.iter().find(|e| e.name == "cancel");
                assert!(save.is_some_and(|e| e.used), "save should be used");
                assert!(cancel.is_some_and(|e| !e.used), "cancel should be unused");
            },
        );
    }

    #[test]
    fn options_api_emits_dynamic_this_emit_sets_has_dynamic_emit() {
        with_ts_program(
            "
                export default {
                    emits: ['save'],
                    methods: { onSave() { this.$emit(this.eventName) } }
                }
            ",
            |prog| {
                let h = harvest_options_api_emits(prog);
                assert!(h.has_dynamic_emit);
            },
        );
    }

    #[test]
    fn options_api_emits_identifier_value_sets_unharvestable() {
        with_ts_program("export default { emits: sharedEmits }", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn options_api_emits_spread_in_object_sets_unharvestable() {
        with_ts_program("export default { emits: { ...base } }", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn options_api_emits_non_string_array_element_sets_unharvestable() {
        with_ts_program("export default { emits: [dynamicEvent] }", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    #[test]
    fn options_api_emits_mixin_sets_unharvestable() {
        with_ts_program(
            "export default { mixins: [Base], emits: ['save'] }",
            |prog| {
                let h = harvest_options_api_emits(prog);
                assert!(h.has_unharvestable_emits);
            },
        );
    }

    #[test]
    fn options_api_emits_setup_sets_dynamic_emit_flag() {
        // setup() can fire `emit('save')` through context binding: abstain.
        with_ts_program(
            "export default { emits: ['save'], setup(props, ctx) { ctx.emit('save') } }",
            |prog| {
                let h = harvest_options_api_emits(prog);
                assert!(h.has_dynamic_emit);
            },
        );
    }

    #[test]
    fn options_api_define_component_type_generic_sets_unharvestable_emits() {
        with_ts_program("export default defineComponent<MyOpts>()", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.has_unharvestable_emits);
        });
    }

    // ------------------------------------------------------------------
    // Svelte $props() harvest (lines 194-251, 208-210, 233-234, 305-307)
    // ------------------------------------------------------------------

    #[test]
    fn svelte_props_object_destructure_harvests_names() {
        with_ts_program("let { label, count } = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.props.iter().any(|p| p.name == "label"));
            assert!(h.props.iter().any(|p| p.name == "count"));
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn svelte_props_bare_identifier_sets_unharvestable() {
        with_ts_program("let p = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn svelte_props_rest_element_sets_fallthrough() {
        with_ts_program("let { label, ...rest } = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
        });
    }

    #[test]
    fn svelte_props_used_in_script_via_local() {
        with_ts_program(
            "
                let { label, count } = $props()
                console.log(label)
            ",
            |prog| {
                let h = harvest_svelte_props(prog);
                let label_prop = h.props.iter().find(|p| p.name == "label");
                let count_prop = h.props.iter().find(|p| p.name == "count");
                assert!(
                    label_prop.is_some_and(|p| p.used_in_script),
                    "label should be used"
                );
                assert!(
                    count_prop.is_some_and(|p| !p.used_in_script),
                    "count should be unused"
                );
            },
        );
    }

    #[test]
    fn svelte_props_renamed_alias_stored_correctly() {
        with_ts_program("let { title: myTitle } = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            let prop = h
                .props
                .iter()
                .find(|p| p.name == "title")
                .expect("title prop");
            assert_eq!(prop.local, "myTitle");
        });
    }

    #[test]
    fn svelte_props_no_dollar_props_call_returns_empty() {
        with_ts_program("let x = someOtherFn()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.props.is_empty());
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn svelte_props_array_pattern_sets_unharvestable() {
        // An array destructure at the top level is an unrecognized shape.
        with_ts_program("let [a, b] = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn svelte_props_nested_object_destructure_sets_unharvestable() {
        // `{ a: { x } }` is a nested pattern: binding_local_name returns None.
        with_ts_program("let { a: { x } } = $props()", |prog| {
            let h = harvest_svelte_props(prog);
            assert!(h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    // ------------------------------------------------------------------
    // options_has_setup_method: no setup key (line 922-923)
    // ------------------------------------------------------------------

    #[test]
    fn options_without_setup_no_fallthrough() {
        with_ts_program("export default { props: ['x'], mounted() {} }", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(!h.flags.contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH));
        });
    }

    // ------------------------------------------------------------------
    // No export default: returns empty harvest (find_options_object = None)
    // ------------------------------------------------------------------

    #[test]
    fn no_export_default_returns_empty_options_props() {
        with_ts_program("const x = 1", |prog| {
            let h = harvest_options_api_props(prog);
            assert!(h.props.is_empty());
            assert!(!h.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS));
        });
    }

    #[test]
    fn no_export_default_returns_empty_options_emits() {
        with_ts_program("const x = 1", |prog| {
            let h = harvest_options_api_emits(prog);
            assert!(h.emits.is_empty());
            assert!(!h.has_unharvestable_emits);
        });
    }
}
