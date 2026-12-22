//! React props that a same-file props type declares and no component reads.
//!
//! A component that destructures `{ label }: Props` cannot read
//! `Props.isLast`, and `(props: Props)` can only read it as `props.isLast`.
//! The walk captures each component with a typed props parameter. After the
//! walk, [`ModuleInfoExtractor::finish_react_declared_props`] checks that each
//! use of the component and of its props type is known, and records the members
//! that no component of the type reads.
//!
//! The check is syntactic and matches names as text. A name with a second
//! binding in the file, or with a use that the check does not know, makes the
//! whole props type abstain.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::Span;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::ReactDeclaredProp;

use super::ModuleInfoExtractor;
use super::react::{MEMO_WRAPPER, is_memo_call_with_comparator, wrapper_callee_name};
use crate::js_text::JsText;

/// A component with a typed props parameter, captured when the walk enters it.
#[derive(Debug, Clone)]
pub(super) struct PendingTypedReactProps {
    /// The component name (`ComponentProp.component`).
    pub(super) component: String,
    /// The span of the component function.
    pub(super) component_span: Span,
    pub(super) binding: PropsBinding,
    pub(super) type_source: PropsTypeSource,
    /// The start offsets of the references that name the props type of this
    /// component: the parameter annotation and the `forwardRef` type argument.
    pub(super) type_references: Vec<u32>,
}

/// How a component binds its props parameter.
#[derive(Debug, Clone)]
pub(super) enum PropsBinding {
    /// `(props: Props) => ...`.
    Whole {
        local: String,
        /// The names read through `props.<name>` or a destructure of `props`.
        member_uses: FxHashSet<String>,
        /// The component uses the object itself: a spread, an argument, an
        /// alias or a computed key. Any prop can then be read.
        has_whole_object_use: bool,
    },
    /// `({ label }: Props) => ...` with the property names that it takes.
    Destructured { taken: Vec<String> },
}

impl PropsBinding {
    fn hides_reads(&self) -> bool {
        matches!(
            self,
            Self::Whole {
                has_whole_object_use: true,
                ..
            }
        )
    }

    /// `_props` without a reference: the parameter exists for a signature that
    /// the component must match.
    fn is_intentionally_unread(&self) -> bool {
        matches!(
            self,
            Self::Whole { local, member_uses, has_whole_object_use: false }
                if member_uses.is_empty() && local.starts_with('_')
        )
    }

    fn reads(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        match self {
            Self::Whole { member_uses, .. } => Box::new(member_uses.iter().map(String::as_str)),
            Self::Destructured { taken } => Box::new(taken.iter().map(String::as_str)),
        }
    }
}

/// Where the props of a component are declared.
#[derive(Debug, Clone)]
pub(super) enum PropsTypeSource {
    /// A bare type name, looked up in `react_object_type_props`.
    Named(String),
    /// The members of an inline object type.
    Inline(Vec<ReactTypeMember>),
}

impl PropsTypeSource {
    /// The props type that `ty` names or holds, with the offset of the name.
    /// A type with arguments, a qualified name, a union, an intersection and a
    /// mapped type give `None`.
    pub(super) fn from_type(ty: &TSType<'_>) -> Option<WrapperPropsType> {
        match ty {
            TSType::TSTypeLiteral(literal) => {
                Some((Self::Inline(react_type_members(&literal.members)), None))
            }
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none() => {
                let TSTypeName::IdentifierReference(name) = &reference.type_name else {
                    return None;
                };
                Some((Self::Named(name.name.to_string()), Some(name.span.start)))
            }
            TSType::TSParenthesizedType(paren) => Self::from_type(&paren.type_annotation),
            _ => None,
        }
    }
}

/// A props type that a wrapper call supplies, with the offset of its name.
pub(super) type WrapperPropsType = (PropsTypeSource, Option<u32>);

/// A member of an object type with a static key.
#[derive(Debug, Clone)]
pub(super) struct ReactTypeMember {
    pub(super) name: String,
    pub(super) span_start: u32,
    /// `onSelect(): void` and not `onSelect: () => void`.
    pub(super) is_method: bool,
    /// The type accepts no value, or the member only names an arm of a union:
    /// `onExport?: never`, `paged?: false`. It guides the caller and needs no
    /// reader.
    pub(super) is_marker: bool,
}

/// The property and method signatures of an object type. An index signature, a
/// call signature and a computed key declare no prop name.
pub(super) fn react_type_members(members: &[TSSignature<'_>]) -> Vec<ReactTypeMember> {
    members
        .iter()
        .filter_map(|member| {
            let (key, span, is_method, is_marker) = match member {
                TSSignature::TSPropertySignature(property) => (
                    &property.key,
                    property.span,
                    false,
                    property.type_annotation.as_ref().is_some_and(|annotation| {
                        is_marker_type(&annotation.type_annotation, property.optional)
                    }),
                ),
                TSSignature::TSMethodSignature(method) => (&method.key, method.span, true, false),
                _ => return None,
            };
            Some(ReactTypeMember {
                name: key.static_name()?.text().into_owned(),
                span_start: span.start,
                is_method,
                is_marker,
            })
        })
        .collect()
}

fn is_marker_type(ty: &TSType<'_>, optional: bool) -> bool {
    match ty {
        TSType::TSNeverKeyword(_)
        | TSType::TSUndefinedKeyword(_)
        | TSType::TSNullKeyword(_)
        | TSType::TSVoidKeyword(_) => true,
        TSType::TSLiteralType(literal) => {
            optional && matches!(literal.literal, TSLiteral::BooleanLiteral(_))
        }
        TSType::TSParenthesizedType(paren) => is_marker_type(&paren.type_annotation, optional),
        _ => false,
    }
}

/// The components of one props type, with the members that none of them reads.
struct DeclaredPropGroup {
    /// The name of the props type. `None` for an inline type.
    type_name: Option<String>,
    /// Indices into the captured components, in source order.
    components: Vec<usize>,
    /// Index of the component that the findings name.
    anchor: usize,
    unread: Vec<(String, u32)>,
}

impl ModuleInfoExtractor {
    /// Record the props that a same-file type declares and no component of that
    /// type reads. Runs after the walk, because a type can follow its
    /// component. The program is walked again only when a member has no reader.
    pub(super) fn finish_react_declared_props(&mut self, program: &Program<'_>) {
        self.react_unread_declared_props.clear();
        let groups = self.unread_declared_prop_groups();
        if groups.is_empty() {
            return;
        }
        let pending = &self.pending_typed_react_props;
        let mut references = ReferenceScan::new(pending, &groups);
        references.visit_program(program);
        references.arguments_uses.sort_unstable();

        let mut unread = Vec::new();
        for group in &groups {
            if !references.allows(group, pending) {
                continue;
            }
            let anchor = &pending[group.anchor];
            for (name, span_start) in &group.unread {
                unread.push(ReactDeclaredProp {
                    component: anchor.component.clone(),
                    local: match &anchor.binding {
                        PropsBinding::Whole { local, .. } => local.clone(),
                        PropsBinding::Destructured { .. } => name.clone(),
                    },
                    name: name.clone(),
                    span_start: *span_start,
                    props_type: group.type_name.clone(),
                });
            }
        }
        unread.sort_by_key(|prop| prop.span_start);
        self.react_unread_declared_props = unread;
    }

    fn unread_declared_prop_groups(&self) -> Vec<DeclaredPropGroup> {
        let mut named: FxHashMap<&str, usize> = FxHashMap::default();
        let mut grouped: Vec<(&[ReactTypeMember], Option<&str>, Vec<usize>)> = Vec::new();
        for (index, entry) in self.pending_typed_react_props.iter().enumerate() {
            match &entry.type_source {
                PropsTypeSource::Inline(members) => grouped.push((members, None, vec![index])),
                PropsTypeSource::Named(name) => {
                    if let Some(&group) = named.get(name.as_str()) {
                        grouped[group].2.push(index);
                    } else if let Some(members) = self.react_object_type_props.get(name) {
                        named.insert(name, grouped.len());
                        grouped.push((members, Some(name), vec![index]));
                    }
                }
            }
        }
        grouped
            .into_iter()
            .filter_map(|(members, type_name, components)| {
                self.unread_group(members, type_name, components)
            })
            .collect()
    }

    fn unread_group(
        &self,
        members: &[ReactTypeMember],
        type_name: Option<&str>,
        components: Vec<usize>,
    ) -> Option<DeclaredPropGroup> {
        let bindings = || {
            components
                .iter()
                .map(|&index| &self.pending_typed_react_props[index].binding)
        };
        if bindings().any(PropsBinding::hides_reads) {
            return None;
        }
        let anchor = components.iter().copied().find(|&index| {
            !self.pending_typed_react_props[index]
                .binding
                .is_intentionally_unread()
        })?;
        // React reads `key` and `ref` itself. An overloaded method repeats its
        // name, so each reported name also counts as seen.
        let mut seen: FxHashSet<&str> = bindings().flat_map(PropsBinding::reads).collect();
        seen.extend(["key", "ref"]);
        let unread: Vec<(String, u32)> = members
            .iter()
            .filter(|member| !member.is_marker && seen.insert(&member.name))
            .map(|member| (member.name.clone(), member.span_start))
            .collect();
        (!unread.is_empty()).then(|| DeclaredPropGroup {
            type_name: type_name.map(str::to_string),
            components,
            anchor,
            unread,
        })
    }
}

/// The uses of one name in the file.
#[derive(Default)]
struct NameUses {
    bindings: u32,
    /// A use that can read a prop or fix the shape of the props type.
    has_unknown_use: bool,
}

/// Classifies each use of the captured components and of their props types.
struct ReferenceScan<'p> {
    components: FxHashMap<&'p str, NameUses>,
    types: FxHashMap<&'p str, NameUses>,
    /// Component functions by start offset.
    component_names: FxHashMap<u32, &'p str>,
    /// Offsets of the own names of component function expressions.
    inner_names: FxHashSet<u32>,
    /// The references that give a captured component its props type.
    props_positions: FxHashSet<u32>,
    /// Inline components that `memo` compares with a function of the author.
    compared_components: FxHashSet<u32>,
    /// Offsets of `arguments`, which can read any prop.
    arguments_uses: Vec<u32>,
}

impl<'p> ReferenceScan<'p> {
    fn new(pending: &'p [PendingTypedReactProps], groups: &'p [DeclaredPropGroup]) -> Self {
        let mut scan = Self {
            components: FxHashMap::default(),
            types: FxHashMap::default(),
            component_names: FxHashMap::default(),
            inner_names: FxHashSet::default(),
            props_positions: FxHashSet::default(),
            compared_components: FxHashSet::default(),
            arguments_uses: Vec::new(),
        };
        for group in groups {
            if let Some(name) = &group.type_name {
                scan.types.entry(name).or_default();
            }
            for &index in &group.components {
                let entry = &pending[index];
                scan.components.entry(&entry.component).or_default();
                scan.component_names
                    .insert(entry.component_span.start, &entry.component);
                scan.props_positions.extend(&entry.type_references);
            }
        }
        scan
    }

    fn allows(&self, group: &DeclaredPropGroup, pending: &[PendingTypedReactProps]) -> bool {
        let is_known = |uses: Option<&NameUses>| {
            uses.is_some_and(|uses| uses.bindings == 1 && !uses.has_unknown_use)
        };
        group
            .type_name
            .as_deref()
            .is_none_or(|name| is_known(self.types.get(name)))
            && group.components.iter().all(|&index| {
                let entry = &pending[index];
                is_known(self.components.get(entry.component.as_str()))
                    && !self
                        .compared_components
                        .contains(&entry.component_span.start)
                    && !self.uses_arguments(entry.component_span)
            })
    }

    fn uses_arguments(&self, component: Span) -> bool {
        let first = self
            .arguments_uses
            .partition_point(|&offset| offset < component.start);
        self.arguments_uses
            .get(first)
            .is_some_and(|&offset| offset < component.end)
    }

    fn is_component(&self, name: &str) -> bool {
        self.components.contains_key(name)
    }

    fn mark_exported_type(&mut self, name: &str) {
        if let Some(uses) = self.types.get_mut(name) {
            uses.has_unknown_use = true;
        }
    }

    /// Whether `expression` names a captured component.
    fn names_component(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id) if self.is_component(&id.name))
    }
}

impl<'a> Visit<'a> for ReferenceScan<'_> {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        if self.inner_names.contains(&id.span.start) {
            return;
        }
        for uses in [&mut self.components, &mut self.types] {
            if let Some(uses) = uses.get_mut(id.name.as_str()) {
                uses.bindings += 1;
            }
        }
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let name = id.name.as_str();
        if name == "arguments" {
            self.arguments_uses.push(id.span.start);
        }
        if let Some(uses) = self.components.get_mut(name) {
            uses.has_unknown_use = true;
        }
        if !self.props_positions.contains(&id.span.start)
            && let Some(uses) = self.types.get_mut(name)
        {
            uses.has_unknown_use = true;
        }
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        // `const Card = forwardRef(function Card() {})` binds the name again,
        // but only inside the function, and to the same component.
        if function.is_expression()
            && let Some(id) = &function.id
            && self.component_names.get(&function.span.start).copied() == Some(id.name.as_str())
        {
            self.inner_names.insert(id.span.start);
        }
        walk::walk_function(self, function, flags);
    }

    fn visit_jsx_element_name(&mut self, name: &JSXElementName<'a>) {
        if let JSXElementName::IdentifierReference(id) = name
            && self.is_component(&id.name)
        {
            return;
        }
        walk::walk_jsx_element_name(self, name);
    }

    fn visit_export_specifier(&mut self, specifier: &ExportSpecifier<'a>) {
        if let ModuleExportName::IdentifierReference(local) = &specifier.local
            && self.is_component(&local.name)
        {
            return;
        }
        walk::walk_export_specifier(self, specifier);
    }

    fn visit_export_declaration(&mut self, export: &ExportDeclaration<'a>) {
        match &export.declaration {
            Declaration::TSTypeAliasDeclaration(alias) => self.mark_exported_type(&alias.id.name),
            Declaration::TSInterfaceDeclaration(iface) => self.mark_exported_type(&iface.id.name),
            _ => {}
        }
        walk::walk_export_declaration(self, export);
    }

    fn visit_export_default_declaration(&mut self, export: &ExportDefaultDeclaration<'a>) {
        match &export.declaration {
            ExportDefaultDeclarationKind::Identifier(id) if self.is_component(&id.name) => return,
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                self.mark_exported_type(&iface.id.name);
            }
            _ => {}
        }
        walk::walk_export_default_declaration(self, export);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if is_memo_call_with_comparator(call) {
            let first = call.arguments.first().and_then(Argument::as_expression);
            match first.map(Expression::without_parentheses) {
                Some(Expression::ArrowFunctionExpression(arrow)) => {
                    self.compared_components.insert(arrow.span.start);
                }
                Some(Expression::FunctionExpression(function)) => {
                    self.compared_components.insert(function.span.start);
                }
                _ => {}
            }
        } else if wrapper_callee_name(&call.callee) == Some(MEMO_WRAPPER)
            && let [argument] = call.arguments.as_slice()
            && argument
                .as_expression()
                .is_some_and(|component| self.names_component(component))
        {
            self.visit_expression(&call.callee);
            if let Some(type_arguments) = &call.type_arguments {
                self.visit_ts_type_parameter_instantiation(type_arguments);
            }
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        if let AssignmentTarget::StaticMemberExpression(target) = &assignment.left
            && target.property.name == "displayName"
            && self.names_component(&target.object)
        {
            self.visit_expression(&assignment.right);
            return;
        }
        walk::walk_assignment_expression(self, assignment);
    }
}
