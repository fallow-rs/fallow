//! Component bindings that a `require` call or `import X = require()` loads.
//!
//! The visitor keeps these loads in `require_calls`, not in `imports`. The
//! resolver turns each one into an import row that has the span of the call.
//! A reference to a loaded binding therefore uses the start of the call as its
//! anchor, where an ES import uses the start of the binding.

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{NodeId, SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::{ComponentReference, RequireCallInfo};

use super::ContractCollector;
use crate::js_text::JsText;
use crate::visitor::is_this_file_create_require_call;

/// The `require` loads of one program.
#[derive(Default)]
pub(super) struct RequireBindings {
    /// The loaded target of each binding, by the start of the binding.
    targets: FxHashMap<u32, ComponentReference>,
    /// The start of each call that loads a whole module object.
    module_objects: FxHashSet<u32>,
    /// The start of each call that names its exports in a pattern.
    named: FxHashSet<u32>,
}

impl RequireBindings {
    pub(super) fn target(&self, binding: u32) -> Option<&ComponentReference> {
        self.targets.get(&binding)
    }

    /// Whether `anchor` is the start of a recorded `require` call.
    pub(super) fn is_load(&self, anchor: u32) -> bool {
        self.module_objects.contains(&anchor) || self.named.contains(&anchor)
    }

    /// Whether `anchor` is the start of a call that loads a module object.
    pub(super) fn is_module_object(&self, anchor: u32) -> bool {
        self.module_objects.contains(&anchor)
    }
}

/// The reference to one export of the module that `call` loads.
///
/// `local` is the name that the resolver gives to the import row of a pattern
/// with static keys. Each other form has one row for the module object.
fn export_reference(call: &RequireCallInfo, key: &str, local: &str) -> ComponentReference {
    if call.destructured_names.is_empty() {
        ComponentReference::NamespaceMember {
            local: call.local_name.clone().unwrap_or_default(),
            span_start: call.span.start,
            member: key.to_string(),
        }
    } else {
        ComponentReference::Import {
            local: local.to_string(),
            span_start: call.span.start,
        }
    }
}

/// The reference to the module object that `call` loads.
fn module_reference(call: &RequireCallInfo) -> ComponentReference {
    ComponentReference::Import {
        local: call.local_name.clone().unwrap_or_default(),
        span_start: call.span.start,
    }
}

impl ContractCollector<'_, '_> {
    /// Link each binding of a load to its target. A load whose value goes to
    /// other code becomes an escape, because that code can render the exports.
    pub(super) fn collect_requires(&mut self, require_calls: &[RequireCallInfo]) {
        let calls: FxHashMap<u32, &RequireCallInfo> = require_calls
            .iter()
            .filter(|call| !call.is_type_only)
            .map(|call| (call.span.start, call))
            .collect();
        if calls.is_empty() {
            return;
        }
        for call in calls.values() {
            if call.destructured_names.is_empty() {
                self.requires.module_objects.insert(call.span.start);
            } else {
                self.requires.named.insert(call.span.start);
            }
        }
        for node in self.semantic.nodes().iter() {
            match node.kind() {
                AstKind::CallExpression(expression) => {
                    if let Some(call) = calls
                        .get(&expression.span.start)
                        .filter(|call| call.span == expression.span)
                        .filter(|_| self.is_module_loader(&expression.callee))
                    {
                        self.require_value(node.id(), call);
                    }
                }
                AstKind::TSImportEqualsDeclaration(decl) => {
                    if let TSModuleReference::ExternalModuleReference(reference) =
                        &decl.module_reference
                        && let Some(call) = calls.get(&reference.span.start)
                    {
                        // `export import X = require()` has no export record,
                        // so an importer of `X` has no path to the target.
                        if matches!(
                            self.semantic.nodes().parent_kind(node.id()),
                            AstKind::ExportDeclaration(_)
                        ) {
                            self.facts.escapes.push(module_reference(call));
                        }
                        self.bind_require(node.id(), &decl.id, module_reference(call));
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether a recorded callee is the module loader. The visitor records each
    /// call of the name `require`. A binding with that name hides the loader,
    /// except an ambient declaration or `createRequire(<this file>)`. The
    /// visitor already proves the binding of a callee with another name.
    fn is_module_loader(&self, callee: &Expression<'_>) -> bool {
        let Expression::Identifier(id) = callee else {
            return true;
        };
        if id.name != "require" {
            return true;
        }
        let scoping = self.semantic.scoping();
        let Some(symbol) = id
            .reference_id
            .get()
            .and_then(|reference| scoping.get_reference(reference).symbol_id())
        else {
            return true;
        };
        let nodes = self.semantic.nodes();
        let declaration = scoping.symbol_declaration(symbol);
        match nodes.kind(declaration) {
            AstKind::Function(function) => function.declare,
            AstKind::VariableDeclarator(decl) => {
                matches!(
                    nodes.parent_kind(declaration),
                    AstKind::VariableDeclaration(variable) if variable.declare
                ) || decl
                    .init
                    .as_ref()
                    .is_some_and(|init| is_this_file_create_require_call(init, |_| true))
            }
            _ => false,
        }
    }

    fn require_value(&mut self, node: NodeId, call: &RequireCallInfo) {
        let nodes = self.semantic.nodes();
        let mut value = self.unwrapped_value(node);
        let mut member = None;
        match nodes.parent_kind(value) {
            AstKind::StaticMemberExpression(access) => {
                member = Some(access.property.name.to_string());
            }
            AstKind::ComputedMemberExpression(access) => {
                if let Expression::StringLiteral(key) = &access.expression {
                    member = Some(key.value.text().into_owned());
                }
            }
            _ => {}
        }
        if member.is_some() {
            value = self.unwrapped_value(nodes.parent_id(value));
        }
        let loaded = match &member {
            Some(name) => export_reference(call, name, name),
            None => module_reference(call),
        };
        match nodes.parent_kind(value) {
            AstKind::ExpressionStatement(_) => {}
            AstKind::VariableDeclarator(decl) => match &decl.id {
                BindingPattern::BindingIdentifier(id) => self.bind_require(value, id, loaded),
                BindingPattern::ObjectPattern(pattern) if member.is_none() => {
                    self.bind_require_pattern(value, pattern, call);
                }
                _ => self.facts.escapes.push(loaded),
            },
            _ => self.facts.escapes.push(loaded),
        }
    }

    /// The outermost node that has the same runtime value as `node`.
    fn unwrapped_value(&self, mut node: NodeId) -> NodeId {
        let nodes = self.semantic.nodes();
        while matches!(
            nodes.parent_kind(node),
            AstKind::ParenthesizedExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSTypeAssertion(_)
        ) {
            node = nodes.parent_id(node);
        }
        node
    }

    fn bind_require_pattern(
        &mut self,
        node: NodeId,
        pattern: &ObjectPattern<'_>,
        call: &RequireCallInfo,
    ) {
        for property in &pattern.properties {
            let Some(key) = property.key.static_name() else {
                self.facts.escapes.push(module_reference(call));
                continue;
            };
            let key = key.text();
            match super::binding_with_default(&property.value).0 {
                Some(id) => {
                    let target = export_reference(call, &key, id.name.as_str());
                    self.bind_require(node, id, target);
                }
                None => self.facts.escapes.push(export_reference(call, &key, &key)),
            }
        }
        if let Some(rest) = &pattern.rest {
            match &rest.argument {
                BindingPattern::BindingIdentifier(id) => {
                    self.bind_require(node, id, module_reference(call));
                }
                _ => self.facts.escapes.push(module_reference(call)),
            }
        }
    }

    /// Link `id` to `target`. A binding that can hold another value, or that
    /// a TypeScript namespace exposes as a member, makes the target escape.
    fn bind_require(
        &mut self,
        node: NodeId,
        id: &BindingIdentifier<'_>,
        target: ComponentReference,
    ) {
        match id.symbol_id.get() {
            Some(symbol) if self.has_one_value(symbol) && !self.in_ts_namespace(node) => {
                self.requires.targets.insert(id.span.start, target);
            }
            _ => self.facts.escapes.push(target),
        }
    }

    /// The target of a rendered binding. React can render a module object only
    /// when the loader gives the default export in its place.
    pub(super) fn rendered_target(&self, target: ComponentReference) -> ComponentReference {
        match target {
            ComponentReference::Import { local, span_start }
                if self.requires.is_module_object(span_start) =>
            {
                ComponentReference::NamespaceMember {
                    local,
                    span_start,
                    member: "default".to_string(),
                }
            }
            target => target,
        }
    }

    fn has_one_value(&self, symbol: SymbolId) -> bool {
        let scoping = self.semantic.scoping();
        scoping.symbol_redeclarations(symbol).is_empty()
            && !scoping
                .get_resolved_references(symbol)
                .any(|reference| reference.is_write())
    }
}
