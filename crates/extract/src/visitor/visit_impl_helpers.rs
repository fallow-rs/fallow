use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Component, PathBuf};

use crate::MemberAccess;
use crate::function_body::BodyRef;
use crate::js_text::JsText;

use super::super::helpers::{extract_type_annotation_name, is_meta_url_arg};
use super::visit_computed_keys::{ComputedKeyPart, computed_key_parts};
use super::visit_source_paths::MAX_RECORDED_CHAIN_LINKS;
use super::{
    ITERABLE_ELEMENT_CALLBACK_METHODS, assignment_target_identifier_name,
    static_member_object_name, unwrap_parens, unwrap_static_expr, walk_receiver_new_arguments,
};
use crate::visitor::worker_env::THIS_ENV_RECEIVER;

pub(super) const PINO_PACKAGE: &str = "pino";
pub(super) const PINO_FACTORY_EXPORT: &str = "pino";
const PINO_TRANSPORT_KEY: &str = "transport";
const PINO_TARGET_KEY: &str = "target";
const PINO_TARGETS_KEY: &str = "targets";
pub(super) const FRAMEWORK_REQUEST_SOURCE: &str = "framework.request";
pub(super) const NEXT_REQUEST_SOURCE: &str = "next.request";
pub(super) const NEXT_FORM_DATA_SOURCE: &str = "next.form-data";
pub(super) const QUEUE_JOB_SOURCE: &str = "queue.job";
pub(super) const MCP_TOOL_INPUT_SOURCE: &str = "mcp.tool-input";
pub(super) const GRAPHQL_ARGS_SOURCE: &str = "graphql.args";
pub(super) const TRPC_INPUT_SOURCE: &str = "trpc.input";

/// Hop depth of a directly captured tainted binding: a source read
/// (`const id = req.query.id`), a framework handler param, a one-hop helper
/// return, or a destructure-from-source. Chained bindings (issue #1146) start
/// counting from here.
pub(super) const DIRECT_TAINT_HOP: u8 = 1;

/// Maximum chained-binding depth for same-module taint propagation (issue
/// #1146): a direct capture is hop 1 and each chain step through another local
/// binding (`const b = \`wrap-${a}\``) adds 1, so the issue's headline 2-hop
/// case (`a` -> `b`) fits with one level of slack. A binding that would exceed
/// the cap is simply not recorded, so over-cap chains degrade to module-level
/// reachability instead of claiming a false arg-level tier. Deliberately a
/// constant, not a config knob: a `RUST_LOG=debug` line fires when a chain is
/// dropped at the cap, and the #1142 function-local relation layer is the
/// intended long-term substrate for deeper flows.
pub(super) const MAX_TAINT_BINDING_HOPS: u8 = 3;

/// Per-module breadth cap on recorded tainted bindings (issue #1843): the
/// companion to the `MAX_TAINT_BINDING_HOPS` depth cap. The tainted-binding set
/// is module-wide and name-keyed (a `const e = ...` in one function shares the
/// `e` bucket with every other), so dense MINIFIED bundles that reuse short
/// identifiers across thousands of scopes drove it super-linearly: the O(n)
/// dedup scan in `push_tainted_binding` and the per-ident full-vector scan in
/// `chained_bindings_for_idents` compounded into runaway memory (tens of GiB,
/// no output) on a plain `fallow dead-code` run over ~1 MB single-line editor
/// bundles that the 5 MB `--max-file-size` gate does not catch. Past the cap,
/// no NEW binding is recorded and the scan-heavy recorders short-circuit, so an
/// over-cap flow degrades to module-level reachability instead of an arg-level
/// claim, matching the false-negative-preferring security-candidate doctrine.
/// Deliberately a constant, not a config knob: real hand-written modules stay
/// far below it (a source-backed binding is one member-access-initialized local
/// declaration), so the cap only ever engages on machine-generated density.
pub(super) const MAX_TAINTED_BINDINGS_PER_MODULE: usize = 4096;

pub(super) type StaticPackageStringBindings = FxHashMap<String, Vec<String>>;
pub(super) type StaticPackageObjectBindings = FxHashMap<String, FxHashMap<String, Vec<String>>>;
pub(super) type StaticPackageLoopBindings =
    (StaticPackageStringBindings, StaticPackageObjectBindings);

#[derive(Default)]
pub(super) struct SignatureTypeCollector {
    pub(super) refs: Vec<(String, Span)>,
}

impl<'a> Visit<'a> for SignatureTypeCollector {
    fn visit_ts_type_reference(&mut self, type_ref: &TSTypeReference<'a>) {
        if let Some((name, span)) = type_name_root(&type_ref.type_name) {
            self.refs.push((name, span));
        }
        walk::walk_ts_type_reference(self, type_ref);
    }
}

#[path = "visit_impl_call_result_aliases.rs"]
mod call_result_aliases;
#[path = "visit_impl_durable_objects.rs"]
mod durable_objects;
#[path = "visit_impl_receiver_paths.rs"]
mod receiver_paths;

use durable_objects::{DurableObjectCalls, ReceiverAlias, ResolvedReceiver};

pub(super) struct StructuralParamMemberCollector {
    target_params: FxHashSet<String>,
    shadowed_stack: Vec<FxHashSet<String>>,
    alias_stack: Vec<FxHashMap<String, ReceiverAlias>>,
    /// The element alias of an iteration callback, keyed by the callback
    /// start. The callback scope takes it when the walk enters the callback.
    pending_element_aliases: FxHashMap<u32, (String, (String, String))>,
    durable_objects: DurableObjectCalls,
    pub(super) members: FxHashMap<String, FxHashSet<String>>,
    pub(super) property_members: FxHashMap<String, FxHashSet<(String, String)>>,
    /// Receivers that a computed key can read any member of:
    /// `param[key as keyof T]()`.
    pub(super) whole_object: FxHashSet<String>,
    /// Computed keys whose values depend on the binding of an identifier:
    /// `param[action]()`.
    computed_keys: Vec<(ResolvedReceiver, Vec<ComputedKeyPart>)>,
}

impl StructuralParamMemberCollector {
    pub(super) fn new(target_params: FxHashSet<String>) -> Self {
        Self {
            target_params,
            shadowed_stack: Vec::new(),
            alias_stack: Vec::new(),
            pending_element_aliases: FxHashMap::default(),
            durable_objects: DurableObjectCalls::default(),
            members: FxHashMap::default(),
            property_members: FxHashMap::default(),
            whole_object: FxHashSet::default(),
            computed_keys: Vec::new(),
        }
    }

    /// Collect the member reads of the tracked parameters in `body`.
    /// `key_members` gives the members that the parts of a computed key can
    /// name, or `None` when the key can name any member.
    pub(super) fn collect_function_body(
        &mut self,
        body: BodyRef<'_, '_>,
        key_members: &dyn Fn(&[ComputedKeyPart]) -> Option<Vec<String>>,
    ) {
        self.shadowed_stack.push(FxHashSet::default());
        self.alias_stack.push(FxHashMap::default());
        body.visit(self);
        self.alias_stack.pop();
        self.shadowed_stack.pop();
        for (receiver, parts) in std::mem::take(&mut self.computed_keys) {
            match key_members(&parts) {
                Some(members) => {
                    for member in members {
                        self.record_member_access(receiver.clone(), member);
                    }
                }
                None => self.record_whole_object_read(receiver),
            }
        }
        self.commit_namespace_method_accesses();
    }

    /// A key that can name any member reads the whole receiver.
    fn record_whole_object_read(&mut self, receiver: ResolvedReceiver) {
        if receiver.path.is_empty() && !receiver.via_stub {
            self.whole_object.insert(receiver.param);
        }
    }

    fn tracks_receiver_name(&self, name: &str) -> bool {
        self.target_params.contains(name)
            || self
                .alias_stack
                .iter()
                .any(|aliases| aliases.contains_key(name))
    }

    fn collect_shadowed_params(&self, params: &FormalParameters<'_>) -> FxHashSet<String> {
        params
            .items
            .iter()
            .flat_map(|param| param.pattern.get_binding_identifiers())
            .filter(|id| self.tracks_receiver_name(id.name.as_str()))
            .map(|id| id.name.to_string())
            .collect()
    }

    fn record_shadowed_bindings<'a>(
        &mut self,
        bindings: impl Iterator<Item = &'a BindingIdentifier<'a>>,
    ) {
        for binding in bindings {
            if self.tracks_receiver_name(binding.name.as_str())
                && let Some(scope) = self.shadowed_stack.last_mut()
            {
                scope.insert(binding.name.to_string());
            }
        }
    }

    /// The parameter and the element path of an array that a property path of
    /// a tracked parameter holds: `(m, days[])` for `m.days`. The parameter
    /// itself (an empty path) is not an array, so it gives no element.
    fn element_receiver_path(&self, receiver: &Expression<'_>) -> Option<(String, String)> {
        let (param, path) = self.resolve_receiver_path(receiver, false)?;
        (!path.is_empty()).then(|| (param, format!("{path}[]")))
    }

    fn take_pending_element_alias(&mut self, start: u32) {
        if let Some((local, target)) = self.pending_element_aliases.remove(&start)
            && let Some(scope) = self.alias_stack.last_mut()
        {
            scope.insert(local, ReceiverAlias::plain(target));
        }
    }

    fn destructured_receiver_aliases(
        &self,
        declarator: &VariableDeclarator<'_>,
    ) -> Vec<(String, (String, String))> {
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
            return Vec::new();
        };
        let Some(init) = declarator.init.as_ref() else {
            return Vec::new();
        };
        let Some((param, base_path)) = self.resolve_receiver_path(init, false) else {
            return Vec::new();
        };
        extract_object_pattern_bindings(pattern)
            .into_iter()
            .map(|(local, property_path)| {
                let path = if base_path.is_empty() {
                    property_path
                } else {
                    format!("{base_path}.{property_path}")
                };
                (local, (param.clone(), path))
            })
            .collect()
    }
}

impl<'a> Visit<'a> for StructuralParamMemberCollector {
    fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'a>) {
        // `local.rotate(1).translate(1, 1)` reads `translate` on the
        // `rotate()` path of `local`, as the call without arguments does
        // (issue #4311).
        for receiver in self.resolve_member_receivers(&expr.object) {
            self.record_member_access(receiver, expr.property.name.to_string());
        }
        walk::walk_static_member_expression(self, expr);
    }

    fn visit_computed_member_expression(&mut self, expr: &ComputedMemberExpression<'a>) {
        // An index such as `items[0]` names no class member.
        if !matches!(expr.expression, Expression::NumericLiteral(_)) {
            let parts = computed_key_parts(&expr.expression);
            for receiver in self.resolve_member_receivers(&expr.object) {
                match &parts {
                    Some(parts) => self.computed_keys.push((receiver, parts.clone())),
                    None => self.record_whole_object_read(receiver),
                }
            }
        }
        walk::walk_computed_member_expression(self, expr);
    }

    /// `m.days.some((day) => day.flag)` reads `flag` on an element of
    /// `m.days`, so the callback parameter is an alias of the element path.
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.record_durable_object_namespace(call);
        if let Expression::StaticMemberExpression(callee) = &call.callee
            && ITERABLE_ELEMENT_CALLBACK_METHODS.contains(&callee.property.name.as_str())
            && let Some(target) = self.element_receiver_path(&callee.object)
            && let Some(callback) = call.arguments.first()
        {
            let params = match callback {
                Argument::ArrowFunctionExpression(arrow) => Some(&arrow.params),
                Argument::FunctionExpression(function) => Some(&function.params),
                _ => None,
            };
            if let Some(params) = params
                && let Some(param) = params.items.first()
                && let BindingPattern::BindingIdentifier(id) = &param.pattern
            {
                self.pending_element_aliases
                    .insert(callback.span().start, (id.name.to_string(), target));
            }
        }
        walk::walk_call_expression(self, call);
    }

    /// `for (const day of m.days)` makes `day` an alias of the element path.
    fn visit_for_of_statement(&mut self, stmt: &ForOfStatement<'a>) {
        let alias = match &stmt.left {
            ForStatementLeft::VariableDeclaration(decl) => decl
                .declarations
                .first()
                .and_then(|declarator| match &declarator.id {
                    BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
                    _ => None,
                })
                .and_then(|local| Some((local, self.element_receiver_path(&stmt.right)?))),
            _ => None,
        };
        self.shadowed_stack.push(FxHashSet::default());
        self.alias_stack.push(FxHashMap::default());
        self.visit_expression(&stmt.right);
        self.visit_for_statement_left(&stmt.left);
        if let Some((local, target)) = alias
            && let Some(scope) = self.alias_stack.last_mut()
        {
            scope.insert(local, ReceiverAlias::plain(target));
        }
        self.visit_statement(&stmt.body);
        self.alias_stack.pop();
        self.shadowed_stack.pop();
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        let mut shadowed = self.collect_shadowed_params(&func.params);
        // A function has its own `this`.
        if self.target_params.contains(THIS_ENV_RECEIVER) {
            shadowed.insert(THIS_ENV_RECEIVER.to_string());
        }
        self.shadowed_stack.push(shadowed);
        self.alias_stack.push(FxHashMap::default());
        self.take_pending_element_alias(func.span.start);
        walk::walk_function(self, func, flags);
        self.alias_stack.pop();
        self.shadowed_stack.pop();
    }

    fn visit_arrow_function_expression(&mut self, expr: &ArrowFunctionExpression<'a>) {
        let shadowed = self.collect_shadowed_params(&expr.params);
        self.shadowed_stack.push(shadowed);
        self.alias_stack.push(FxHashMap::default());
        self.take_pending_element_alias(expr.span.start);
        walk::walk_arrow_function_expression(self, expr);
        self.alias_stack.pop();
        self.shadowed_stack.pop();
    }

    fn visit_block_statement(&mut self, stmt: &BlockStatement<'a>) {
        self.shadowed_stack.push(FxHashSet::default());
        self.alias_stack.push(FxHashMap::default());
        walk::walk_block_statement(self, stmt);
        self.alias_stack.pop();
        self.shadowed_stack.pop();
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        let mut aliases = decl
            .declarations
            .iter()
            .flat_map(|declarator| self.destructured_receiver_aliases(declarator))
            .map(|(local, target)| (local, ReceiverAlias::plain(target)))
            .collect::<Vec<_>>();
        for declarator in &decl.declarations {
            aliases.extend(self.declarator_receiver_alias(declarator));
        }
        if matches!(
            decl.kind,
            VariableDeclarationKind::Const | VariableDeclarationKind::Let
        ) {
            self.record_shadowed_bindings(
                decl.declarations
                    .iter()
                    .flat_map(|declarator| declarator.id.get_binding_identifiers()),
            );
        }
        walk::walk_variable_declaration(self, decl);
        if let Some(scope) = self.alias_stack.last_mut() {
            scope.extend(aliases);
        }
    }
}

pub(super) fn type_name_root(name: &TSTypeName<'_>) -> Option<(String, Span)> {
    match name {
        TSTypeName::IdentifierReference(ident) => Some((ident.name.to_string(), ident.span)),
        TSTypeName::QualifiedName(qualified) => type_name_root(&qualified.left),
        TSTypeName::ThisExpression(_) => None,
    }
}

pub(super) fn expression_root_name(expr: &Expression<'_>) -> Option<(String, Span)> {
    match expr {
        Expression::Identifier(ident) => Some((ident.name.to_string(), ident.span)),
        Expression::StaticMemberExpression(member) => expression_root_name(&member.object),
        _ => None,
    }
}

pub(super) fn is_private_member_key(key: &PropertyKey<'_>) -> bool {
    matches!(key, PropertyKey::PrivateIdentifier(_))
}

use super::super::MockObjectProvenance;

pub(super) fn mock_static_target_source(call: &CallExpression<'_>) -> Option<String> {
    call.arguments.first().and_then(|argument| match argument {
        Argument::StringLiteral(value) => Some(value.value.text().into_owned()),
        Argument::TemplateLiteral(value) if value.expressions.is_empty() => value
            .quasis
            .first()
            .map(|quasi| quasi.value.raw.to_string()),
        Argument::ImportExpression(value) => match &value.source {
            Expression::StringLiteral(source) => Some(source.value.text().into_owned()),
            _ => None,
        },
        _ => None,
    })
}

/// Shape-match `X.<method>(...)` or `ns.vi.<method>(...)` and return the span
/// whose provenance the semantic pass must later confirm. No name gating here:
/// the span-provenance filter in `resolve_vitest_mock_operations` is the
/// authority, so an unproven identifier simply drops out there.
pub(super) fn mock_method_object_span(
    call: &CallExpression<'_>,
    expected_method: &str,
) -> Option<(Span, MockObjectProvenance)> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    if member.property.name != expected_method {
        return None;
    }
    match &member.object {
        Expression::Identifier(object) => Some((object.span, MockObjectProvenance::Binding)),
        Expression::StaticMemberExpression(inner) if inner.property.name == "vi" => {
            let Expression::Identifier(namespace) = &inner.object else {
                return None;
            };
            Some((namespace.span, MockObjectProvenance::VitestNamespace))
        }
        _ => None,
    }
}

/// Whether the mock call object is the literal `vi` or `jest` identifier.
///
/// These two names may be injected globals (Vitest `globals: true`, the Jest
/// test environment), so their dynamic-import credit edges are pushed eagerly
/// at record time even when no import exists to prove provenance. Aliased and
/// namespace forms always have an import, so their edges wait for the
/// provenance check.
pub(super) fn mock_object_is_literal_global(call: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return false;
    };
    matches!(&member.object, Expression::Identifier(object) if object.name == "vi" || object.name == "jest")
}

pub(super) fn vitest_auto_mock_source(source: &str) -> Option<String> {
    if source.is_empty()
        || source.contains("://")
        || source.starts_with("data:")
        || source.split('/').any(|segment| segment == "__mocks__")
    {
        return None;
    }

    let (dir, file_name) = source.rsplit_once('/')?;
    if file_name.is_empty() {
        return None;
    }

    Some(format!("{dir}/__mocks__/{file_name}"))
}

/// Root-level manual-mock candidate for a factory-less mock of a bare
/// package specifier (`vi.mock('lodash')`, `jest.mock('@scope/pkg')`).
///
/// Both runners resolve such mocks to `__mocks__/<specifier>` at the project
/// root: Jest applies node-module manual mocks automatically, Vitest only for
/// registered `vi.mock` calls (issue #2225). The candidate stays root-relative
/// because the extractor does not know the project root; the resolver probes
/// it against ancestor `__mocks__` directories and drops it when no such file
/// exists. Relative, absolute, `#`-alias, and URL-shaped sources are not bare
/// package specifiers and get no root candidate.
pub(super) fn root_manual_mock_source(source: &str) -> Option<String> {
    let bare_package_shaped = !source.is_empty()
        && !source.starts_with('.')
        && !source.starts_with('/')
        && !source.starts_with('#')
        && !source.contains("://")
        && !source.starts_with("data:")
        && !source.ends_with('/')
        && !source.split('/').any(|segment| segment == "__mocks__");
    bare_package_shaped.then(|| format!("__mocks__/{source}"))
}

pub(super) fn pino_factory_callee_name(callee: &Expression<'_>) -> Option<String> {
    match unwrap_static_expr(callee) {
        Expression::Identifier(ident) => Some(ident.name.to_string()),
        _ => None,
    }
}

pub(super) fn collect_pino_config_targets(expr: &Expression<'_>, out: &mut Vec<String>) {
    match unwrap_static_expr(expr) {
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                    continue;
                };
                if prop
                    .key
                    .static_name()
                    .is_some_and(|name| name == PINO_TRANSPORT_KEY)
                {
                    collect_pino_transport_targets(&prop.value, out);
                }
            }
        }
        Expression::ConditionalExpression(cond) => {
            collect_pino_config_targets(&cond.consequent, out);
            collect_pino_config_targets(&cond.alternate, out);
        }
        _ => {}
    }
}

fn collect_pino_transport_targets(expr: &Expression<'_>, out: &mut Vec<String>) {
    match unwrap_static_expr(expr) {
        Expression::ObjectExpression(obj) => collect_pino_transport_object_targets(obj, out),
        Expression::ConditionalExpression(cond) => {
            collect_pino_transport_targets(&cond.consequent, out);
            collect_pino_transport_targets(&cond.alternate, out);
        }
        _ => {}
    }
}

fn collect_pino_transport_object_targets(obj: &ObjectExpression<'_>, out: &mut Vec<String>) {
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else {
            continue;
        };
        match prop.key.static_name().as_ref().map(JsText::text).as_deref() {
            Some(PINO_TARGET_KEY) => record_pino_target_value(&prop.value, out),
            Some(PINO_TARGETS_KEY) => record_pino_targets_array(&prop.value, out),
            _ => {}
        }
    }
}

fn record_pino_target_value(expr: &Expression<'_>, out: &mut Vec<String>) {
    if let Expression::StringLiteral(lit) = unwrap_static_expr(expr) {
        record_pino_target(&lit.value.text(), out);
    }
}

fn record_pino_targets_array(expr: &Expression<'_>, out: &mut Vec<String>) {
    let Expression::ArrayExpression(array) = unwrap_static_expr(expr) else {
        return;
    };
    for element in &array.elements {
        match element {
            ArrayExpressionElement::ObjectExpression(obj) => {
                collect_pino_transport_object_targets(obj, out);
            }
            ArrayExpressionElement::ParenthesizedExpression(paren) => {
                if let Expression::ObjectExpression(obj) = unwrap_static_expr(&paren.expression) {
                    collect_pino_transport_object_targets(obj, out);
                }
            }
            _ => {}
        }
    }
}

fn record_pino_target(source: &str, out: &mut Vec<String>) {
    if source.is_empty() || out.iter().any(|existing| existing == source) {
        return;
    }
    out.push(source.to_string());
}

pub(super) fn is_dompurify_source(source: &str) -> bool {
    matches!(source, "dompurify" | "isomorphic-dompurify")
}

/// Detect whether `vi.mock(specifier, factory, ...)` passes a factory.
pub(super) fn vi_mock_has_factory(call: &CallExpression<'_>) -> bool {
    fn is_factory_expression(expr: &Expression<'_>) -> bool {
        match expr {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
            Expression::ParenthesizedExpression(paren) => is_factory_expression(&paren.expression),
            _ => false,
        }
    }

    fn is_factory_arg(arg: &Argument<'_>) -> bool {
        match arg {
            Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_) => true,
            Argument::ParenthesizedExpression(paren) => is_factory_expression(&paren.expression),
            _ => false,
        }
    }

    call.arguments.get(1).is_some_and(is_factory_arg)
}

#[derive(Debug)]
pub(super) struct MockReplacementCandidate {
    /// Identifier-reference spans that must later prove to be mock-API binding
    /// references (`vi` / `jest` imports or the `jest` global).
    pub(super) binding_requirement_spans: Vec<Span>,
    /// Identifier-reference spans that must later prove to be `vitest`
    /// namespace-import references (the `ns` in `ns.vi.fn()`).
    pub(super) namespace_requirement_spans: Vec<Span>,
}

fn vitest_factory_has_no_parameters(argument: &Argument<'_>) -> Option<bool> {
    fn expression_has_no_parameters(expression: &Expression<'_>) -> Option<bool> {
        match expression {
            Expression::ArrowFunctionExpression(factory) => Some(factory.params.items.is_empty()),
            Expression::FunctionExpression(factory) => Some(factory.params.items.is_empty()),
            Expression::ParenthesizedExpression(parenthesized) => {
                expression_has_no_parameters(&parenthesized.expression)
            }
            _ => None,
        }
    }

    match argument {
        Argument::ArrowFunctionExpression(factory) => Some(factory.params.items.is_empty()),
        Argument::FunctionExpression(factory) => Some(factory.params.items.is_empty()),
        Argument::ParenthesizedExpression(parenthesized) => {
            expression_has_no_parameters(&parenthesized.expression)
        }
        _ => None,
    }
}

/// Property names that load the original module and therefore poison a
/// factory proof regardless of the receiver (`vi.importActual`,
/// `jest.requireActual`, or any alias of either).
const MOCK_ORIGINAL_LOADER_PROPERTIES: &[&str] = &["importActual", "requireActual"];

fn is_original_loader_property(name: &str) -> bool {
    MOCK_ORIGINAL_LOADER_PROPERTIES.contains(&name)
}

#[derive(Default)]
struct MockFactoryProofVisitor {
    unsafe_escape: bool,
    binding_requirement_spans: Vec<Span>,
    namespace_requirement_spans: Vec<Span>,
}

impl<'a> Visit<'a> for MockFactoryProofVisitor {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // The only calls a closed factory may make are stub constructors:
        // `X.fn()` (where `X` must later prove to be a `vi`/`jest` binding) or
        // `ns.vi.fn()` (where `ns` must prove to be the `vitest` namespace).
        // The callee is consumed here rather than walked, so its identifier
        // lands in exactly one requirement bucket; arguments are still walked.
        let Expression::StaticMemberExpression(member) = &call.callee else {
            self.unsafe_escape = true;
            return;
        };
        if member.property.name != "fn" {
            self.unsafe_escape = true;
            return;
        }
        match &member.object {
            Expression::Identifier(object) => {
                self.binding_requirement_spans.push(object.span);
            }
            Expression::StaticMemberExpression(inner) if inner.property.name == "vi" => {
                let Expression::Identifier(namespace) = &inner.object else {
                    self.unsafe_escape = true;
                    return;
                };
                self.namespace_requirement_spans.push(namespace.span);
            }
            _ => {
                self.unsafe_escape = true;
                return;
            }
        }
        for argument in &call.arguments {
            self.visit_argument(argument);
        }
    }

    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        // Every free identifier must later prove to be a mock-API binding
        // reference; anything else (locals, other imports, globals) fails the
        // resolve-time check and the factory abstains.
        self.binding_requirement_spans.push(identifier.span);
    }

    fn visit_import_expression(&mut self, _expression: &ImportExpression<'a>) {
        self.unsafe_escape = true;
    }

    fn visit_new_expression(&mut self, _expression: &NewExpression<'a>) {
        self.unsafe_escape = true;
    }

    fn visit_tagged_template_expression(&mut self, _expression: &TaggedTemplateExpression<'a>) {
        self.unsafe_escape = true;
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if is_original_loader_property(member.property.name.as_str()) {
            self.unsafe_escape = true;
            return;
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if member
            .static_property_name()
            .is_some_and(|name| is_original_loader_property(&name.text()))
        {
            self.unsafe_escape = true;
            return;
        }
        walk::walk_computed_member_expression(self, member);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::ObjectPattern(pattern) = &declarator.id
            && pattern.properties.iter().any(|property| {
                property
                    .key
                    .static_name()
                    .is_some_and(|name| is_original_loader_property(&name.text()))
            })
        {
            self.unsafe_escape = true;
            return;
        }
        walk::walk_variable_declarator(self, declarator);
    }
}

/// Return a module mock whose factory provably replaces the original module
/// without loading it.
///
/// Import provenance is checked by the caller through span requirements. This
/// helper stays conservative: factories with parameters can receive
/// `importOriginal`; zero-argument factories abstain when they depend on any
/// value other than a proven mock-API binding, construct values, dynamically
/// import code, invoke an unproven helper, or call an original-module loader.
pub(super) fn mock_replacement_candidate(
    call: &CallExpression<'_>,
) -> Option<MockReplacementCandidate> {
    let factory = call.arguments.get(1)?;
    if vitest_factory_has_no_parameters(factory) != Some(true) {
        return None;
    }

    let mut proof = MockFactoryProofVisitor::default();
    match factory {
        Argument::ArrowFunctionExpression(factory) => {
            proof.visit_arrow_function_expression(factory);
        }
        Argument::FunctionExpression(factory) => {
            proof.visit_function(factory, ScopeFlags::Function);
        }
        Argument::ParenthesizedExpression(parenthesized) => {
            proof.visit_expression(&parenthesized.expression);
        }
        _ => return None,
    }
    (!proof.unsafe_escape).then_some(MockReplacementCandidate {
        binding_requirement_spans: proof.binding_requirement_spans,
        namespace_requirement_spans: proof.namespace_requirement_spans,
    })
}

/// Whether `callee` is a `useMemo` / `React.useMemo` reference.
///
/// `useMemo(factory)` returns the factory's product directly, so
/// `const svc = useMemo(() => new Svc())` binds `svc` to a `Svc` instance.
/// This is unlike `useState`, which returns a `[value, setter]` tuple (handled
/// only through the array-destructure factory path), so an unqualified
/// `const x = useState(() => new Foo())` must NOT bind. Scoped to `useMemo`
/// because an arbitrary wrapper does not necessarily return the instance;
/// binding generically would over-credit and hide genuinely-unused members.
/// See issue #844.
pub(super) fn is_value_returning_memo_callee(callee: &Expression<'_>) -> bool {
    match callee {
        Expression::Identifier(id) => id.name == "useMemo",
        Expression::StaticMemberExpression(member) => member.property.name == "useMemo",
        _ => false,
    }
}

/// Specifier source string from the first argument of `register(...)`.
pub(super) fn node_module_register_specifier(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first()? {
        Argument::StringLiteral(value) => Some(value.value.text().into_owned()),
        Argument::TemplateLiteral(value) if value.expressions.is_empty() => value
            .quasis
            .first()
            .map(|quasi| quasi.value.raw.to_string()),
        _ => None,
    }
}

/// Allowlisted loader-hook exports for `module.register()`.
const NODE_MODULE_REGISTER_HOOK_EXPORTS: &[&str] = &[
    "initialize",
    "resolve",
    "load",
    "globalPreload",
    "getFormat",
    "getSource",
    "transformSource",
];

pub(super) fn loader_hook_exports_for_source(source: &str) -> Vec<String> {
    if source.starts_with("./")
        || source.starts_with("../")
        || source.starts_with('/')
        || source.starts_with("file:")
    {
        NODE_MODULE_REGISTER_HOOK_EXPORTS
            .iter()
            .map(|name| (*name).to_string())
            .collect()
    } else {
        Vec::new()
    }
}

/// The export that a path loader calls on a module that code names with
/// `new URL(path, import.meta.url)`.
pub(super) const NEW_URL_LOADER_EXPORT: &str = "default";

pub(super) fn new_url_import_source(expr: &NewExpression<'_>) -> Option<String> {
    if let Expression::Identifier(callee) = &expr.callee
        && callee.name == "URL"
        && expr.arguments.len() == 2
        && let Some(Argument::StringLiteral(path_lit)) = expr.arguments.first()
        && is_meta_url_arg(&expr.arguments[1])
        && (path_lit.value.starts_with("./") || path_lit.value.starts_with("../"))
        && !path_lit.value.ends_with('/')
    {
        Some(path_lit.value.text().into_owned())
    } else {
        None
    }
}

/// Callee names that take a filesystem path or a file URL and do not load a
/// module: the `node:fs` sync, callback and promise APIs, plus
/// `fileURLToPath` from `node:url`.
const FILESYSTEM_PATH_CALLEES: &[&str] = &[
    "accessSync",
    "appendFileSync",
    "copyFileSync",
    "createReadStream",
    "createWriteStream",
    "existsSync",
    "lstatSync",
    "mkdirSync",
    "readFileSync",
    "readdirSync",
    "realpathSync",
    "rmSync",
    "rmdirSync",
    "statSync",
    "unlinkSync",
    "writeFileSync",
    "access",
    "appendFile",
    "copyFile",
    "lstat",
    "mkdir",
    "readFile",
    "readdir",
    "realpath",
    "rm",
    "rmdir",
    "stat",
    "unlink",
    "writeFile",
    "fileURLToPath",
];

/// Whether a call callee (`readFileSync(...)`, `fs.readFileSync(...)`,
/// `fs.promises.readFile(...)`) names a filesystem path consumer.
pub(super) fn is_filesystem_path_callee(callee: &Expression<'_>) -> bool {
    let name = match callee {
        Expression::Identifier(ident) => ident.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return false,
    };
    FILESYSTEM_PATH_CALLEES.contains(&name)
}

pub(super) fn is_child_process_source(source: &str) -> bool {
    matches!(source, "node:child_process" | "child_process")
}

pub(super) fn is_node_path_source(source: &str) -> bool {
    matches!(source, "node:path" | "path")
}

pub(super) fn is_node_url_source(source: &str) -> bool {
    matches!(source, "node:url" | "url")
}

pub(super) fn local_fork_source(source: &str) -> Option<String> {
    if (source.starts_with("./") || source.starts_with("../")) && !source.ends_with('/') {
        Some(source.to_string())
    } else {
        None
    }
}

pub(super) fn normalize_module_file_relative_path(relative: &str) -> Option<String> {
    if relative.is_empty() || relative.starts_with('/') || relative.ends_with('/') {
        return None;
    }

    let normalized = PathBuf::from("__f_current_file").join(relative);

    let mut parts = Vec::new();
    for component in normalized.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    if parts.first().is_some_and(|part| part == "__f_current_file") || parts.is_empty() {
        return None;
    }

    let joined = parts.join("/");
    if joined.starts_with("../") {
        Some(joined)
    } else {
        Some(format!("./{joined}"))
    }
}

#[derive(Default)]
struct PlaywrightFixtureMemberCollector {
    fixture_by_local: FxHashMap<String, String>,
    alias_by_local: FxHashMap<String, Vec<String>>,
    shadowed_stack: Vec<FxHashSet<String>>,
    block_declared_stack: Vec<FxHashSet<String>>,
    nested_function_depth: usize,
    accesses: Vec<MemberAccess>,
}

impl PlaywrightFixtureMemberCollector {
    fn new(fixture_by_local: FxHashMap<String, String>) -> Self {
        Self {
            fixture_by_local,
            alias_by_local: FxHashMap::default(),
            shadowed_stack: Vec::new(),
            block_declared_stack: Vec::new(),
            nested_function_depth: 0,
            accesses: Vec::new(),
        }
    }

    fn branch_collector(&self) -> Self {
        Self {
            fixture_by_local: self.fixture_by_local.clone(),
            alias_by_local: self.alias_by_local.clone(),
            shadowed_stack: self.shadowed_stack.clone(),
            block_declared_stack: self.block_declared_stack.clone(),
            nested_function_depth: self.nested_function_depth,
            accesses: Vec::new(),
        }
    }

    fn is_shadowed(&self, name: &str) -> bool {
        self.shadowed_stack.iter().any(|scope| scope.contains(name))
    }

    fn resolve_object_to_fixture_paths(
        &self,
        object_dotted: &str,
        include_aliases: bool,
    ) -> Option<Vec<String>> {
        let (root, rest) = object_dotted
            .split_once('.')
            .map_or((object_dotted, ""), |(r, x)| (r, x));
        if self.is_shadowed(root) {
            return None;
        }

        if let Some(base) = self.fixture_by_local.get(root) {
            return Some(vec![append_fixture_path(base, rest)]);
        }

        if include_aliases
            && self.nested_function_depth == 0
            && let Some(paths) = self.alias_by_local.get(root)
        {
            let resolved = paths
                .iter()
                .map(|path| append_fixture_path(path, rest))
                .collect();
            return Some(resolved);
        }

        None
    }

    fn resolve_alias_source_paths(&self, expr: &Expression<'_>) -> Option<Vec<String>> {
        match unwrap_static_expr(expr) {
            Expression::Identifier(ident) => {
                self.resolve_object_to_fixture_paths(ident.name.as_str(), false)
            }
            Expression::StaticMemberExpression(_) => static_member_object_name(expr)
                .and_then(|name| self.resolve_object_to_fixture_paths(&name, false)),
            Expression::ConditionalExpression(cond) => {
                let mut paths = self.resolve_alias_source_paths(&cond.consequent)?;
                let alternate = self.resolve_alias_source_paths(&cond.alternate)?;
                append_unique_paths(&mut paths, alternate);
                Some(paths)
            }
            _ => None,
        }
    }

    fn record_binding_alias(&mut self, name: &str, init: Option<&Expression<'_>>) {
        let Some(init) = init else {
            return;
        };
        if let Some(paths) = self.resolve_alias_source_paths(init) {
            self.alias_by_local.insert(name.to_string(), paths);
        } else {
            self.alias_by_local.remove(name);
        }
    }

    fn record_assignment_alias(&mut self, name: &str, expr: &Expression<'_>) {
        if self.is_shadowed(name) {
            return;
        }
        if let Some(paths) = self.resolve_alias_source_paths(expr) {
            self.alias_by_local.insert(name.to_string(), paths);
        } else {
            self.alias_by_local.remove(name);
            if self.fixture_by_local.contains_key(name)
                && let Some(scope) = self.shadowed_stack.last_mut()
            {
                scope.insert(name.to_string());
            }
        }
    }

    fn record_declared_name(&mut self, name: &str) {
        if let Some(scope) = self.block_declared_stack.last_mut() {
            scope.insert(name.to_string());
        }
        if (self.fixture_by_local.contains_key(name) || self.alias_by_local.contains_key(name))
            && let Some(scope) = self.shadowed_stack.last_mut()
        {
            scope.insert(name.to_string());
        }
    }

    fn collect_shadowed_params(&self, params: &FormalParameters<'_>) -> FxHashSet<String> {
        let mut shadowed = FxHashSet::default();
        for param in &params.items {
            for binding in param.pattern.get_binding_identifiers() {
                let name = binding.name.as_str();
                if self.fixture_by_local.contains_key(name)
                    || self.alias_by_local.contains_key(name)
                {
                    shadowed.insert(name.to_string());
                }
            }
        }
        shadowed
    }

    fn merge_branch_aliases(
        &mut self,
        before: &FxHashMap<String, Vec<String>>,
        branches: &[FxHashMap<String, Vec<String>>],
    ) {
        if branches.is_empty() {
            return;
        }

        let mut names = FxHashSet::default();
        names.extend(before.keys().cloned());
        for branch in branches {
            names.extend(branch.keys().cloned());
        }

        for name in names {
            let before_value = before.get(&name);
            let changed = branches
                .iter()
                .any(|branch| branch.get(&name) != before_value);
            if !changed {
                continue;
            }

            let mut merged = Vec::new();
            let mut all_fixture_derived = true;
            for branch in branches {
                let Some(paths) = branch.get(&name) else {
                    all_fixture_derived = false;
                    break;
                };
                append_unique_paths(&mut merged, paths.clone());
            }

            if all_fixture_derived {
                self.alias_by_local.insert(name, merged);
            } else {
                self.alias_by_local.remove(&name);
            }
        }
    }
}

impl<'a> Visit<'a> for PlaywrightFixtureMemberCollector {
    fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'a>) {
        if let Some(object_dotted) = static_member_object_name(&expr.object)
            && let Some(fixture_paths) = self.resolve_object_to_fixture_paths(&object_dotted, true)
        {
            for fixture_path in fixture_paths {
                self.accesses.push(MemberAccess {
                    object: fixture_path,
                    member: expr.property.name.to_string(),
                });
            }
            return walk_receiver_new_arguments(self, &expr.object);
        }
        walk::walk_static_member_expression(self, expr);
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                let name = id.name.as_str();
                self.record_declared_name(name);
                if self.nested_function_depth == 0 {
                    self.record_binding_alias(name, declarator.init.as_ref());
                }
            }
        }
        walk::walk_variable_declaration(self, decl);
    }

    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        if self.nested_function_depth == 0
            && let Some(name) = assignment_target_identifier_name(&expr.left)
        {
            self.record_assignment_alias(name, &expr.right);
        }
        walk::walk_assignment_expression(self, expr);
    }

    fn visit_if_statement(&mut self, stmt: &IfStatement<'a>) {
        self.visit_expression(&stmt.test);
        let before = self.alias_by_local.clone();

        let mut consequent = self.branch_collector();
        consequent.visit_statement(&stmt.consequent);
        self.accesses.extend(consequent.accesses);

        let mut branches = vec![consequent.alias_by_local];
        if let Some(alternate) = &stmt.alternate {
            let mut alternate_collector = self.branch_collector();
            alternate_collector.visit_statement(alternate);
            self.accesses.extend(alternate_collector.accesses);
            branches.push(alternate_collector.alias_by_local);
        } else {
            branches.push(before.clone());
        }

        self.merge_branch_aliases(&before, &branches);
    }

    fn visit_switch_statement(&mut self, stmt: &SwitchStatement<'a>) {
        self.visit_expression(&stmt.discriminant);
        let before = self.alias_by_local.clone();
        let has_default = stmt.cases.iter().any(|case| case.test.is_none());
        let mut branches = Vec::new();

        for case in &stmt.cases {
            if let Some(test) = &case.test {
                self.visit_expression(test);
            }
            let mut case_collector = self.branch_collector();
            for statement in &case.consequent {
                case_collector.visit_statement(statement);
            }
            self.accesses.extend(case_collector.accesses);
            branches.push(case_collector.alias_by_local);
        }

        if !has_default {
            branches.push(before.clone());
        }
        self.merge_branch_aliases(&before, &branches);
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        let shadowed = self.collect_shadowed_params(&func.params);
        self.shadowed_stack.push(shadowed);
        self.nested_function_depth += 1;
        walk::walk_function(self, func, flags);
        self.nested_function_depth -= 1;
        self.shadowed_stack.pop();
    }

    fn visit_arrow_function_expression(&mut self, expr: &ArrowFunctionExpression<'a>) {
        let shadowed = self.collect_shadowed_params(&expr.params);
        self.shadowed_stack.push(shadowed);
        self.nested_function_depth += 1;
        walk::walk_arrow_function_expression(self, expr);
        self.nested_function_depth -= 1;
        self.shadowed_stack.pop();
    }

    fn visit_block_statement(&mut self, stmt: &BlockStatement<'a>) {
        let before_aliases = self.alias_by_local.clone();
        self.shadowed_stack.push(FxHashSet::default());
        self.block_declared_stack.push(FxHashSet::default());
        walk::walk_block_statement(self, stmt);
        if let Some(declared) = self.block_declared_stack.pop() {
            for name in declared {
                if let Some(previous) = before_aliases.get(&name) {
                    self.alias_by_local.insert(name, previous.clone());
                } else {
                    self.alias_by_local.remove(&name);
                }
            }
        }
        self.shadowed_stack.pop();
    }
}

fn append_fixture_path(base: &str, rest: &str) -> String {
    if rest.is_empty() {
        base.to_string()
    } else {
        format!("{base}.{rest}")
    }
}

fn append_unique_paths(target: &mut Vec<String>, paths: Vec<String>) {
    for path in paths {
        if !target.iter().any(|existing| existing == &path) {
            target.push(path);
        }
    }
}

fn extract_binding_local_name<'a>(pattern: &'a BindingPattern<'a>) -> Option<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        BindingPattern::AssignmentPattern(assign) => extract_binding_local_name(&assign.left),
        _ => None,
    }
}

/// Collect `property -> class type` mappings from an object-type member list.
pub(in crate::visitor) fn collect_object_type_property_types(
    members: &[TSSignature<'_>],
) -> FxHashMap<String, super::super::TypePropertyTarget> {
    let mut properties = FxHashMap::default();
    for member in members {
        let TSSignature::TSPropertySignature(prop) = member else {
            continue;
        };
        let Some(property_name) = prop.key.static_name() else {
            continue;
        };
        let Some(type_annotation) = prop.type_annotation.as_deref() else {
            continue;
        };
        if let Some(type_name) = extract_type_annotation_name(type_annotation) {
            properties.insert(
                property_name.text().into_owned(),
                super::super::TypePropertyTarget {
                    name: type_name,
                    reference_span: super::super::helpers::extract_type_reference_origin(
                        &type_annotation.type_annotation,
                    ),
                    owner_span: None,
                },
            );
        }
    }
    properties
}

pub(super) fn extract_object_pattern_bindings(
    pattern: &ObjectPattern<'_>,
) -> FxHashMap<String, String> {
    let mut bindings = FxHashMap::default();
    collect_object_pattern_bindings(pattern, "", &mut bindings);
    bindings
}

fn collect_object_pattern_bindings(
    pattern: &ObjectPattern<'_>,
    path_prefix: &str,
    bindings: &mut FxHashMap<String, String>,
) {
    for prop in &pattern.properties {
        let Some(fixture_name) = prop.key.static_name() else {
            continue;
        };
        let next_path = if path_prefix.is_empty() {
            fixture_name.text().into_owned()
        } else {
            format!("{path_prefix}.{}", fixture_name.text())
        };
        match &prop.value {
            BindingPattern::ObjectPattern(inner) => {
                collect_object_pattern_bindings(inner, &next_path, bindings);
            }
            other => {
                if let Some(local_name) = extract_binding_local_name(other) {
                    bindings.insert(local_name.to_string(), next_path);
                }
            }
        }
    }
}

/// The root name of a test callee (`test` in `test.describe.only`). The walk
/// gives `None` past `MAX_RECORDED_CHAIN_LINKS` links, so one call stays bounded.
pub(super) fn playwright_test_callee_name<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    let mut current = expr;
    for _ in 0..=MAX_RECORDED_CHAIN_LINKS {
        crate::cost::walk_step();
        match current {
            Expression::Identifier(ident) => return Some(ident.name.as_str()),
            Expression::StaticMemberExpression(member) => current = &member.object,
            Expression::CallExpression(call) => current = &call.callee,
            _ => return None,
        }
    }
    None
}

/// Find the call expression returned by a function body. A direct
/// `return <call>` yields the call; a `return <ident>` is followed one hop to a
/// same-body `const <ident> = <call>` declarator, so a helper whose final
/// statement returns a locally-bound `mergeTests(...)` / `<base>.extend(...)`
/// result is captured the same as the direct-return form (issue #1795).
pub(super) fn extract_function_body_final_return_call<'a, 'b>(
    body: &'b oxc_ast::ast::FunctionBody<'a>,
) -> Option<&'b CallExpression<'a>> {
    let Statement::ReturnStatement(ret) = body.statements.last()? else {
        return None;
    };
    match ret.argument.as_ref()? {
        Expression::CallExpression(call) => Some(call.as_ref()),
        Expression::Identifier(ident) => {
            find_returned_const_declarator_call(body, ident.name.as_str())
        }
        _ => None,
    }
}

/// Follow a `return <ident>` to the same-body `const <ident> = <call>`
/// initializer. Only `const` declarators are considered so a reassigned `let`
/// binding is never followed; the last matching declaration wins (issue #1795).
fn find_returned_const_declarator_call<'a, 'b>(
    body: &'b oxc_ast::ast::FunctionBody<'a>,
    ident_name: &str,
) -> Option<&'b CallExpression<'a>> {
    let mut found = None;
    for stmt in &body.statements {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        if decl.kind != VariableDeclarationKind::Const {
            continue;
        }
        for declarator in &decl.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            if id.name != ident_name {
                continue;
            }
            if let Some(Expression::CallExpression(call)) = declarator.init.as_ref() {
                found = Some(call.as_ref());
            }
        }
    }
    found
}

/// Find the call expression used as an arrow function body.
pub(super) fn extract_arrow_return_call<'a, 'b>(
    arrow: &'b oxc_ast::ast::ArrowFunctionExpression<'a>,
) -> Option<&'b CallExpression<'a>> {
    match &arrow.body {
        ArrowFunctionBody::FunctionBody(body) => extract_function_body_final_return_call(body),
        body => match body.as_expression()? {
            Expression::CallExpression(call) => Some(call.as_ref()),
            _ => None,
        },
    }
}

pub(super) struct PlaywrightFixtureMemberUse {
    pub(super) fixture_name: String,
    pub(super) member: String,
}

pub(super) fn collect_playwright_fixture_member_uses(
    arguments: &[Argument<'_>],
) -> Vec<PlaywrightFixtureMemberUse> {
    let Some(callback) = arguments.iter().find_map(|arg| match arg {
        Argument::ArrowFunctionExpression(arrow) => {
            Some((arrow.params.items.first()?, BodyRef::arrow(&arrow.body)))
        }
        Argument::FunctionExpression(function) => Some((
            function.params.items.first()?,
            BodyRef::Block(function.body.as_deref()?),
        )),
        _ => None,
    }) else {
        return Vec::new();
    };

    let BindingPattern::ObjectPattern(pattern) = &callback.0.pattern else {
        return Vec::new();
    };
    let fixture_by_local = extract_object_pattern_bindings(pattern);
    if fixture_by_local.is_empty() {
        return Vec::new();
    }

    let mut collector = PlaywrightFixtureMemberCollector::new(fixture_by_local);
    callback.1.visit(&mut collector);
    collector
        .accesses
        .into_iter()
        .map(|access| PlaywrightFixtureMemberUse {
            fixture_name: access.object,
            member: access.member,
        })
        .collect()
}

/// The object that an `.extend(...)` call extends, or `None` when `call` is not
/// an `.extend(...)` call.
fn playwright_extend_receiver<'b, 'a>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    if member.property.name != "extend" {
        return None;
    }
    Some(&member.object)
}

/// The `.extend(...)` calls of a chain such as `base.extend<A>({}).extend<B>({})`,
/// outermost first, and the expression that the innermost call extends. The
/// root is an identifier (`base`) or a call (`mergeTests(a, b)`, issue #3462).
/// `None` when `call` is not an `.extend(...)` call.
pub(super) fn playwright_extend_chain<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<(Vec<&'b CallExpression<'a>>, &'b Expression<'a>)> {
    let mut receiver = playwright_extend_receiver(call)?;
    let mut calls = vec![call];
    while let Expression::CallExpression(inner) = receiver
        && let Some(next) = playwright_extend_receiver(inner)
    {
        calls.push(inner);
        receiver = next;
    }
    Some((calls, receiver))
}

/// The most fixture bindings that one fixture type collects. Types that each
/// name the previous type twice double the bindings at each declaration.
const MAX_FIXTURE_TYPE_BINDINGS: usize = 512;
/// The longest fixture path, in bytes, that a fixture binding records.
const MAX_FIXTURE_PATH_BYTES: usize = 128;

/// The `<prefix>.<name>` fixture path, or `None` past [`MAX_FIXTURE_PATH_BYTES`].
fn fixture_path(prefix: &str, name: &str) -> Option<String> {
    let path = match prefix {
        "" => name.to_string(),
        _ => format!("{prefix}.{name}"),
    };
    (path.len() <= MAX_FIXTURE_PATH_BYTES).then_some(path)
}

pub(super) fn collect_fixture_type_bindings_from_type(
    ty: &TSType<'_>,
    path_prefix: &str,
    aliases: &FxHashMap<String, Vec<(String, String)>>,
    bindings: &mut Vec<(String, String)>,
) {
    match ty {
        TSType::TSTypeLiteral(type_lit) => {
            collect_fixture_type_bindings_from_members(
                &type_lit.members,
                path_prefix,
                aliases,
                bindings,
            );
        }
        TSType::TSTypeReference(type_ref) => {
            let Some((alias_name, _)) = type_name_root(&type_ref.type_name) else {
                return;
            };
            if let Some(alias_bindings) = aliases.get(alias_name.as_str()) {
                let room = MAX_FIXTURE_TYPE_BINDINGS.saturating_sub(bindings.len());
                for (suffix, type_name) in alias_bindings.iter().take(room) {
                    if let Some(combined) = fixture_path(path_prefix, suffix) {
                        bindings.push((combined, type_name.clone()));
                    }
                }
            }
        }
        TSType::TSIntersectionType(intersection) => {
            for branch in &intersection.types {
                collect_fixture_type_bindings_from_type(branch, path_prefix, aliases, bindings);
            }
        }
        TSType::TSParenthesizedType(paren) => {
            collect_fixture_type_bindings_from_type(
                &paren.type_annotation,
                path_prefix,
                aliases,
                bindings,
            );
        }
        _ => {}
    }
}

/// Collect fixture bindings from a slice of type members (a `TSTypeLiteral`
/// body or a `TSInterfaceDeclaration` body; both are `TSSignature` lists, so
/// an interface-declared fixture map resolves identically to the alias form).
pub(super) fn collect_fixture_type_bindings_from_members(
    members: &[TSSignature<'_>],
    path_prefix: &str,
    aliases: &FxHashMap<String, Vec<(String, String)>>,
    bindings: &mut Vec<(String, String)>,
) {
    for member in members {
        if bindings.len() >= MAX_FIXTURE_TYPE_BINDINGS {
            return;
        }
        collect_fixture_type_binding_from_member(member, path_prefix, aliases, bindings);
    }
}

/// Process one type-literal member: resolve its `<path_prefix>.<fixture>` key and
/// either record the concrete fixture type or recurse into an alias / nested type.
fn collect_fixture_type_binding_from_member(
    member: &TSSignature<'_>,
    path_prefix: &str,
    aliases: &FxHashMap<String, Vec<(String, String)>>,
    bindings: &mut Vec<(String, String)>,
) {
    let TSSignature::TSPropertySignature(prop) = member else {
        return;
    };
    let Some(fixture_name) = prop.key.static_name() else {
        return;
    };
    let Some(type_annotation) = prop.type_annotation.as_deref() else {
        return;
    };
    let Some(next_path) = fixture_path(path_prefix, &fixture_name.text()) else {
        return;
    };
    if let Some((alias_name, _)) = fixture_type_reference_name(&type_annotation.type_annotation)
        && aliases.contains_key(alias_name.as_str())
    {
        collect_fixture_type_bindings_from_type(
            &type_annotation.type_annotation,
            &next_path,
            aliases,
            bindings,
        );
    } else if let Some(type_name) = extract_type_annotation_name(type_annotation) {
        bindings.push((next_path, type_name));
    } else if let Some(encoded) = fixture_indexed_access_type_name(&type_annotation.type_annotation)
    {
        bindings.push((next_path, encoded));
    } else {
        collect_fixture_type_bindings_from_type(
            &type_annotation.type_annotation,
            &next_path,
            aliases,
            bindings,
        );
    }
}

/// Encode a fixture property typed by a literal-string indexed access over a
/// named type (`assert: TaskAsserterFactory["taskAsserter"]`, issue #2070) as
/// the single string `TaskAsserterFactory["taskAsserter"]`. The encoding rides
/// the existing `(fixture_path, type_name)` binding plumbing unchanged; the
/// analyze layer detects the `["..."]` suffix and resolves the index through
/// the class's instance bindings to the getter's return-type class.
/// Conservative by construction: only a bare, non-generic identifier object
/// type with a plain string-literal index is encoded (no computed keys, no
/// qualified names, no nested indexed accesses), anything else abstains.
fn fixture_indexed_access_type_name(ty: &TSType<'_>) -> Option<String> {
    let TSType::TSIndexedAccessType(indexed) = ty else {
        return None;
    };
    let TSType::TSTypeReference(object_ref) = &indexed.object_type else {
        return None;
    };
    if object_ref.type_arguments.is_some() {
        return None;
    }
    let TSTypeName::IdentifierReference(object) = &object_ref.type_name else {
        return None;
    };
    let TSType::TSLiteralType(literal) = &indexed.index_type else {
        return None;
    };
    let TSLiteral::StringLiteral(index) = &literal.literal else {
        return None;
    };
    if index.value.is_empty() || index.value.contains('"') {
        return None;
    }
    Some(format!("{}[\"{}\"]", object.name, index.value.text()))
}

fn fixture_type_reference_name(ty: &TSType<'_>) -> Option<(String, Span)> {
    match ty {
        TSType::TSTypeReference(type_ref) => type_name_root(&type_ref.type_name),
        TSType::TSParenthesizedType(paren) => fixture_type_reference_name(&paren.type_annotation),
        _ => None,
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    // -------------------------------------------------------------------------
    // record_pino_target
    // -------------------------------------------------------------------------

    #[test]
    fn record_pino_target_pushes_new_source() {
        let mut out = Vec::new();
        record_pino_target("pino-pretty", &mut out);
        assert_eq!(out, vec!["pino-pretty"]);
    }

    #[test]
    fn record_pino_target_ignores_empty_source() {
        let mut out = Vec::new();
        record_pino_target("", &mut out);
        assert!(out.is_empty(), "empty source must be ignored");
    }

    #[test]
    fn record_pino_target_deduplicates_existing_source() {
        let mut out = vec!["pino-pretty".to_string()];
        record_pino_target("pino-pretty", &mut out);
        assert_eq!(out.len(), 1, "duplicate source must not be added twice");
    }

    #[test]
    fn record_pino_target_pushes_distinct_sources() {
        let mut out = vec!["pino-pretty".to_string()];
        record_pino_target("pino-elasticsearch", &mut out);
        assert_eq!(out.len(), 2);
    }

    // -------------------------------------------------------------------------
    // vitest_auto_mock_source
    // -------------------------------------------------------------------------

    #[test]
    fn vitest_auto_mock_source_empty_returns_none() {
        assert!(vitest_auto_mock_source("").is_none());
    }

    #[test]
    fn vitest_auto_mock_source_url_scheme_returns_none() {
        assert!(vitest_auto_mock_source("https://example.com/mod").is_none());
        assert!(vitest_auto_mock_source("file://foo/bar").is_none());
    }

    #[test]
    fn vitest_auto_mock_source_data_prefix_returns_none() {
        assert!(vitest_auto_mock_source("data:text/plain,foo").is_none());
    }

    #[test]
    fn vitest_auto_mock_source_already_under_mocks_returns_none() {
        assert!(
            vitest_auto_mock_source("./services/__mocks__/api").is_none(),
            "source already containing __mocks__ segment must be skipped"
        );
    }

    #[test]
    fn vitest_auto_mock_source_no_slash_returns_none() {
        // rsplit_once('/') on a bare package name fails the `?` and returns None
        assert!(vitest_auto_mock_source("axios").is_none());
    }

    #[test]
    fn vitest_auto_mock_source_trailing_slash_returns_none() {
        // file_name would be empty after rsplit_once
        assert!(vitest_auto_mock_source("./services/").is_none());
    }

    #[test]
    fn vitest_auto_mock_source_normal_path_synthesizes_mocks_sibling() {
        let result = vitest_auto_mock_source("./services/api");
        assert_eq!(
            result.as_deref(),
            Some("./services/__mocks__/api"),
            "expected mocks sibling path"
        );
    }

    #[test]
    fn vitest_auto_mock_source_nested_path_synthesizes_mocks_sibling() {
        let result = vitest_auto_mock_source("../utils/format");
        assert_eq!(result.as_deref(), Some("../utils/__mocks__/format"));
    }

    // -------------------------------------------------------------------------
    // root_manual_mock_source
    // -------------------------------------------------------------------------

    #[test]
    fn root_manual_mock_source_bare_package_synthesizes_root_candidate() {
        assert_eq!(
            root_manual_mock_source("lodash").as_deref(),
            Some("__mocks__/lodash")
        );
    }

    #[test]
    fn root_manual_mock_source_scoped_package_synthesizes_root_candidate() {
        assert_eq!(
            root_manual_mock_source("@bacons/apple-targets").as_deref(),
            Some("__mocks__/@bacons/apple-targets")
        );
    }

    #[test]
    fn root_manual_mock_source_package_subpath_synthesizes_root_candidate() {
        assert_eq!(
            root_manual_mock_source("lodash/merge").as_deref(),
            Some("__mocks__/lodash/merge")
        );
    }

    #[test]
    fn root_manual_mock_source_non_bare_shapes_return_none() {
        assert!(root_manual_mock_source("").is_none());
        assert!(root_manual_mock_source("./services/api").is_none());
        assert!(root_manual_mock_source("../utils/format").is_none());
        assert!(root_manual_mock_source("/abs/path").is_none());
        assert!(root_manual_mock_source("#internal/alias").is_none());
        assert!(root_manual_mock_source("https://example.com/mod").is_none());
        assert!(root_manual_mock_source("data:text/plain,foo").is_none());
        assert!(root_manual_mock_source("pkg/").is_none());
    }

    #[test]
    fn root_manual_mock_source_mocks_segment_returns_none() {
        assert!(root_manual_mock_source("__mocks__/lodash").is_none());
        assert!(root_manual_mock_source("@scope/__mocks__").is_none());
    }

    // -------------------------------------------------------------------------
    // normalize_module_file_relative_path
    // -------------------------------------------------------------------------

    #[test]
    fn normalize_empty_returns_none() {
        assert!(normalize_module_file_relative_path("").is_none());
    }

    #[test]
    fn normalize_absolute_returns_none() {
        assert!(normalize_module_file_relative_path("/abs/path").is_none());
    }

    #[test]
    fn normalize_trailing_slash_returns_none() {
        assert!(normalize_module_file_relative_path("./foo/").is_none());
    }

    #[test]
    fn normalize_current_dir_dot_returns_none() {
        // "." leaves only the synthetic current-file anchor in parts, which is filtered.
        assert!(normalize_module_file_relative_path(".").is_none());
    }

    #[test]
    fn normalize_too_many_parent_dirs_returns_none() {
        // Going above the current-file anchor with excess ".." pops until empty
        // then pop() returns None, so the whole function returns None.
        assert!(normalize_module_file_relative_path("../../..").is_none());
    }

    #[test]
    fn normalize_dot_slash_prefix_with_filename_returns_none() {
        // "./foo" leaves the file anchor in parts, so the path is rejected.
        // (The anchor represents the current FILE, not directory; "./foo" from
        // a file path produces a sub-path of the file itself, which is invalid.)
        assert!(normalize_module_file_relative_path("./foo").is_none());
    }

    #[test]
    fn normalize_parent_relative_produces_sibling_path() {
        // "../sibling" pops the file anchor, leaving only "sibling" with no "../"
        // prefix, so the result is "./sibling" (same-directory as the file's dir).
        let result =
            normalize_module_file_relative_path("../sibling").map(|s| s.replace('\\', "/"));
        assert_eq!(result.as_deref(), Some("./sibling"));
    }

    #[test]
    fn normalize_dot_slash_dotdot_inside_returns_none() {
        // "./a/../b" resolves with the file anchor still present, so it is rejected.
        assert!(normalize_module_file_relative_path("./a/../b").is_none());
    }

    #[test]
    fn normalize_parent_relative_deep_path_produces_dot_slash() {
        // "../a/b" pops the file anchor, leaves "a/b" which gets a "./" prefix.
        let result = normalize_module_file_relative_path("../a/b").map(|s| s.replace('\\', "/"));
        assert_eq!(result.as_deref(), Some("./a/b"));
    }

    // -------------------------------------------------------------------------
    // loader_hook_exports_for_source
    // -------------------------------------------------------------------------

    #[test]
    fn loader_hook_exports_for_relative_source_returns_all_hooks() {
        let hooks = loader_hook_exports_for_source("./loader.mjs");
        assert!(!hooks.is_empty());
        assert!(hooks.contains(&"resolve".to_string()));
        assert!(hooks.contains(&"load".to_string()));
        assert!(hooks.contains(&"initialize".to_string()));
    }

    #[test]
    fn loader_hook_exports_for_parent_relative_source_returns_hooks() {
        let hooks = loader_hook_exports_for_source("../hooks/loader.mjs");
        assert!(!hooks.is_empty());
    }

    #[test]
    fn loader_hook_exports_for_absolute_source_returns_hooks() {
        let hooks = loader_hook_exports_for_source("/absolute/loader.mjs");
        assert!(!hooks.is_empty());
    }

    #[test]
    fn loader_hook_exports_for_file_url_source_returns_hooks() {
        let hooks = loader_hook_exports_for_source("file:///home/user/loader.mjs");
        assert!(!hooks.is_empty());
    }

    #[test]
    fn loader_hook_exports_for_bare_package_returns_empty() {
        let hooks = loader_hook_exports_for_source("some-loader-package");
        assert!(
            hooks.is_empty(),
            "bare package specifiers must return no hooks"
        );
    }

    // -------------------------------------------------------------------------
    // local_fork_source
    // -------------------------------------------------------------------------

    #[test]
    fn local_fork_source_relative_dot_slash_accepted() {
        assert_eq!(
            local_fork_source("./worker.js").as_deref(),
            Some("./worker.js")
        );
    }

    #[test]
    fn local_fork_source_parent_relative_accepted() {
        assert_eq!(
            local_fork_source("../runner.js").as_deref(),
            Some("../runner.js")
        );
    }

    #[test]
    fn local_fork_source_trailing_slash_rejected() {
        assert!(local_fork_source("./workers/").is_none());
    }

    #[test]
    fn local_fork_source_bare_package_rejected() {
        assert!(local_fork_source("worker-threads").is_none());
    }

    // -------------------------------------------------------------------------
    // is_dompurify_source
    // -------------------------------------------------------------------------

    #[test]
    fn is_dompurify_source_exact_dompurify() {
        assert!(is_dompurify_source("dompurify"));
    }

    #[test]
    fn is_dompurify_source_isomorphic_variant() {
        assert!(is_dompurify_source("isomorphic-dompurify"));
    }

    #[test]
    fn is_dompurify_source_other_package_returns_false() {
        assert!(!is_dompurify_source("sanitize-html"));
    }

    // -------------------------------------------------------------------------
    // is_child_process_source / is_node_path_source / is_node_url_source
    // -------------------------------------------------------------------------

    #[test]
    fn is_child_process_source_both_forms() {
        assert!(is_child_process_source("child_process"));
        assert!(is_child_process_source("node:child_process"));
        assert!(!is_child_process_source("node:path"));
    }

    #[test]
    fn is_node_path_source_both_forms() {
        assert!(is_node_path_source("path"));
        assert!(is_node_path_source("node:path"));
        assert!(!is_node_path_source("child_process"));
    }

    #[test]
    fn is_node_url_source_both_forms() {
        assert!(is_node_url_source("url"));
        assert!(is_node_url_source("node:url"));
        assert!(!is_node_url_source("path"));
    }

    // -------------------------------------------------------------------------
    // append_fixture_path (private, tested indirectly through its invariant)
    // -------------------------------------------------------------------------

    #[test]
    fn append_unique_paths_adds_only_new_entries() {
        let mut target = vec!["a".to_string(), "b".to_string()];
        append_unique_paths(&mut target, vec!["b".to_string(), "c".to_string()]);
        assert_eq!(
            target,
            vec!["a", "b", "c"],
            "duplicate 'b' must not be added"
        );
    }

    #[test]
    fn append_unique_paths_adds_all_when_none_duplicate() {
        let mut target = vec!["x".to_string()];
        append_unique_paths(&mut target, vec!["y".to_string(), "z".to_string()]);
        assert_eq!(target, vec!["x", "y", "z"]);
    }
}

fn terminal_static_member_name<'a>(expr: &'a Expression<'_>) -> Option<&'a str> {
    match unwrap_parens(expr) {
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

pub(super) fn callee_method_name<'a>(
    callee: &'a Expression<'_>,
    callee_path: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(callee_path) = callee_path {
        return callee_path.rsplit_once('.').map(|(_, method)| method);
    }
    terminal_static_member_name(callee)
}
