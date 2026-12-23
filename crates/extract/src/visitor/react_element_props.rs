//! Reads of the props of a React element that another component created.
//!
//! A parent can read `child.props.value` although the component behind `child`
//! never reads `value`. The prop then has a reader in another file. The scan
//! records each prop name that the file reads this way, and whether a use of
//! the props object can read any prop.
//!
//! The scan is syntactic: each `<object>.props` counts, except `this.props`
//! and a call such as `wrapper.props()`. A comparator of an imported component,
//! `memo(Card, areEqual)`, can also read any prop. The argument of an inline
//! render prop, `<Button>{({ props }) => ...}</Button>`, is not an element.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;

use fallow_types::extract::ImportInfo;

use super::react::{is_memo_call_with_comparator, unwrap_component};
use super::{ModuleInfoExtractor, VisitorFlags};
use crate::js_text::JsText;

const PROPS: &str = "props";

/// The props that a file reads from React elements.
#[derive(Debug, Default)]
struct ElementPropReads {
    names: FxHashSet<String>,
    /// A spread, an argument, a rest element or a computed key can read any
    /// prop.
    has_opaque_use: bool,
}

impl ElementPropReads {
    fn read(&mut self, name: Option<String>) {
        match name {
            Some(name) => {
                self.names.insert(name);
            }
            None => self.has_opaque_use = true,
        }
    }

    /// Record the props that `pattern` takes. Returns the local that holds the
    /// whole props object.
    fn read_pattern(&mut self, pattern: &BindingPattern<'_>) -> Option<String> {
        match pattern {
            BindingPattern::BindingIdentifier(id) => return Some(id.name.to_string()),
            BindingPattern::AssignmentPattern(assignment) => {
                return self.read_pattern(&assignment.left);
            }
            BindingPattern::ObjectPattern(object) => {
                self.has_opaque_use |= object.rest.is_some();
                for property in &object.properties {
                    self.read(static_key(&property.key));
                }
            }
            BindingPattern::ArrayPattern(_) => self.has_opaque_use = true,
        }
        None
    }
}

fn static_key(key: &PropertyKey<'_>) -> Option<String> {
    Some(key.static_name()?.text().into_owned())
}

/// The static name in `object["name"]`.
fn static_index(member: &ComputedMemberExpression<'_>) -> Option<String> {
    match member.expression.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(literal.value.text().into_owned()),
        _ => None,
    }
}

/// `expression` without parentheses, type casts and an optional chain.
fn unwrap_chain<'b, 'a>(expression: &'b Expression<'a>) -> &'b Expression<'a> {
    let inner = expression.get_inner_expression();
    let Expression::ChainExpression(chain) = inner else {
        return inner;
    };
    match &chain.expression {
        ChainElement::TSNonNullExpression(non_null) => unwrap_chain(&non_null.expression),
        _ => inner,
    }
}

fn is_this(expression: &Expression<'_>) -> bool {
    matches!(
        expression.get_inner_expression(),
        Expression::ThisExpression(_)
    )
}

/// The element in `<element>.props`.
fn props_owner<'b, 'a>(member: &'b StaticMemberExpression<'a>) -> Option<&'b Expression<'a>> {
    (member.property.name == PROPS && !is_this(&member.object)).then_some(&member.object)
}

/// The element in `<element>["props"]`.
fn indexed_props_owner<'b, 'a>(
    member: &'b ComputedMemberExpression<'a>,
) -> Option<&'b Expression<'a>> {
    (static_index(member).as_deref() == Some(PROPS) && !is_this(&member.object))
        .then_some(&member.object)
}

/// The element when `expression` is `<element>.props` or `<element>?.props`.
fn element_props<'b, 'a>(expression: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    match unwrap_chain(expression) {
        Expression::StaticMemberExpression(member) => props_owner(member),
        Expression::ComputedMemberExpression(member) => indexed_props_owner(member),
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => props_owner(member),
            ChainElement::ComputedMemberExpression(member) => indexed_props_owner(member),
            _ => None,
        },
        _ => None,
    }
}

fn is_clone_element(callee: &Expression<'_>) -> bool {
    match callee.get_inner_expression() {
        Expression::Identifier(id) => id.name == "cloneElement",
        Expression::StaticMemberExpression(member) => member.property.name == "cloneElement",
        _ => false,
    }
}

/// The parameters when `expression` is an inline function.
fn inline_params<'b, 'a>(expression: &'b Expression<'a>) -> Option<&'b FormalParameters<'a>> {
    match expression.get_inner_expression() {
        Expression::ArrowFunctionExpression(arrow) => Some(&arrow.params),
        Expression::FunctionExpression(function) => Some(&function.params),
        _ => None,
    }
}

/// The name `Card` in `Card` and `UI` in `UI.Card`.
fn root_name<'b>(expression: &'b Expression<'_>) -> Option<&'b str> {
    match expression.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(member) => root_name(&member.object),
        _ => None,
    }
}

/// A local that holds the props object of an element, with the function that
/// declares it.
struct PropsAlias {
    name: String,
    scope: Span,
}

/// Records the direct uses of `<element>.props`, and collects the aliases.
struct ElementPropsScan<'s> {
    source: &'s str,
    /// The local names of the imports.
    imported: FxHashSet<&'s str>,
    scopes: Vec<Span>,
    /// The keys that an inline render prop takes from its argument.
    render_prop_keys: FxHashSet<Span>,
    aliases: Vec<PropsAlias>,
    reads: ElementPropReads,
}

impl ElementPropsScan<'_> {
    /// Whether `call` is `memo(Card, areEqual)` with an imported `Card`.
    fn compares_imported_props(&self, call: &CallExpression<'_>) -> bool {
        is_memo_call_with_comparator(call)
            && call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .and_then(|component| root_name(unwrap_component(component).component))
                .is_some_and(|name| self.imported.contains(name))
    }

    fn bind(&mut self, pattern: &BindingPattern<'_>) {
        if let Some(name) = self.reads.read_pattern(pattern)
            && let Some(&scope) = self.scopes.last()
        {
            self.aliases.push(PropsAlias { name, scope });
        }
    }

    fn text(&self, expression: &Expression<'_>) -> &str {
        let span = expression.get_inner_expression().span();
        self.source
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default()
    }

    /// Whether `expression` is the props object of `element`. A clone of an
    /// element that copies its own props reads none of them.
    fn copies_own_props(&self, element: &Expression<'_>, expression: &Expression<'_>) -> bool {
        element_props(expression).is_some_and(|owner| {
            let text = self.text(element);
            !text.is_empty() && text == self.text(owner)
        })
    }
}

impl<'a> Visit<'a> for ElementPropsScan<'_> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.scopes.push(function.span);
        walk::walk_function(self, function, flags);
        self.scopes.pop();
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        self.scopes.push(arrow.span);
        walk::walk_arrow_function_expression(self, arrow);
        self.scopes.pop();
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Some(owner) = element_props(&member.object) {
            self.reads.read(Some(member.property.name.to_string()));
            self.visit_expression(owner);
        } else if let Some(owner) = props_owner(member) {
            self.reads.has_opaque_use = true;
            self.visit_expression(owner);
        } else {
            walk::walk_static_member_expression(self, member);
        }
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if let Some(owner) = element_props(&member.object) {
            self.reads.read(static_index(member));
            self.visit_expression(owner);
            self.visit_expression(&member.expression);
        } else if let Some(owner) = indexed_props_owner(member) {
            self.reads.has_opaque_use = true;
            self.visit_expression(owner);
        } else {
            walk::walk_computed_member_expression(self, member);
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.reads.has_opaque_use |= self.compares_imported_props(call);
        // `wrapper.props()` calls a method of a test library.
        if let Some(owner) = element_props(&call.callee) {
            self.visit_expression(owner);
            self.visit_arguments(&call.arguments);
            return;
        }
        let element = call.arguments.first().and_then(Argument::as_expression);
        let props = call.arguments.get(1).and_then(Argument::as_expression);
        if let (true, Some(element), Some(props)) = (is_clone_element(&call.callee), element, props)
        {
            self.visit_expression(element);
            if let Expression::ObjectExpression(object) = props.get_inner_expression() {
                for property in &object.properties {
                    match property {
                        ObjectPropertyKind::SpreadProperty(spread)
                            if self.copies_own_props(element, &spread.argument) => {}
                        _ => self.visit_object_property_kind(property),
                    }
                }
            } else if !self.copies_own_props(element, props) {
                self.visit_expression(props);
            }
            for argument in call.arguments.iter().skip(2) {
                self.visit_argument(argument);
            }
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let init = declarator.init.as_ref();
        // `const { props } = this` holds the props of the class itself.
        if init.is_some_and(is_this) {
            return;
        }
        if let Some(owner) = init.and_then(element_props) {
            self.bind(&declarator.id);
            self.visit_binding_pattern(&declarator.id);
            self.visit_expression(owner);
        } else {
            walk::walk_variable_declarator(self, declarator);
        }
    }

    fn visit_binding_property(&mut self, property: &BindingProperty<'a>) {
        if static_key(&property.key).as_deref() == Some(PROPS)
            && !self.render_prop_keys.contains(&property.span)
        {
            self.bind(&property.value);
        }
        walk::walk_binding_property(self, property);
    }

    fn visit_jsx_expression_container(&mut self, container: &JSXExpressionContainer<'a>) {
        if let Some(params) = container.expression.as_expression().and_then(inline_params) {
            for param in &params.items {
                if let BindingPattern::ObjectPattern(object) = &param.pattern {
                    self.render_prop_keys
                        .extend(object.properties.iter().map(|property| property.span));
                }
            }
        }
        walk::walk_jsx_expression_container(self, container);
    }
}

/// Records the uses of the locals that hold the props object of an element.
struct AliasScan {
    aliases: Vec<PropsAlias>,
    reads: ElementPropReads,
}

impl AliasScan {
    fn names_alias(&self, expression: &Expression<'_>) -> bool {
        matches!(unwrap_chain(expression), Expression::Identifier(id) if self.is_alias(id))
    }

    fn is_alias(&self, id: &IdentifierReference<'_>) -> bool {
        self.aliases.iter().any(|alias| {
            id.name == alias.name.as_str()
                && alias.scope.start <= id.span.start
                && id.span.end <= alias.scope.end
        })
    }
}

impl<'a> Visit<'a> for AliasScan {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.reads.has_opaque_use |= self.is_alias(id);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if self.names_alias(&member.object) {
            self.reads.read(Some(member.property.name.to_string()));
        } else {
            walk::walk_static_member_expression(self, member);
        }
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if self.names_alias(&member.object) {
            self.reads.read(static_index(member));
            self.visit_expression(&member.expression);
        } else {
            walk::walk_computed_member_expression(self, member);
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let (BindingPattern::ObjectPattern(_), Some(init)) = (&declarator.id, &declarator.init)
            && self.names_alias(init)
        {
            self.reads.read_pattern(&declarator.id);
            self.visit_binding_pattern(&declarator.id);
        } else {
            walk::walk_variable_declarator(self, declarator);
        }
    }
}

impl ModuleInfoExtractor {
    fn note_element_props(&mut self, found: bool) {
        if found {
            self.flags = self
                .flags
                .with_value(VisitorFlags::READS_ELEMENT_PROPS, true);
        }
    }

    /// Mark the file when `member` is `<element>.props`.
    pub(super) fn note_element_props_member(&mut self, member: &StaticMemberExpression<'_>) {
        self.note_element_props(props_owner(member).is_some());
    }

    /// Mark the file when `member` is `<element>["props"]`.
    pub(super) fn note_element_props_index(&mut self, member: &ComputedMemberExpression<'_>) {
        self.note_element_props(indexed_props_owner(member).is_some());
    }

    /// Mark the file when `property` takes the `props` of an object.
    pub(super) fn note_element_props_pattern(&mut self, property: &BindingProperty<'_>) {
        self.note_element_props(static_key(&property.key).as_deref() == Some(PROPS));
    }

    /// Mark the file when `call` is a `memo` call with a comparator.
    pub(super) fn note_memo_comparator(&mut self, call: &CallExpression<'_>) {
        self.note_element_props(is_memo_call_with_comparator(call));
    }

    /// Record the props that the file reads from React elements. The program is
    /// walked again only when the first walk found such an object.
    pub(super) fn finish_react_element_props(&mut self, program: &Program<'_>) {
        if !self.flags.contains(VisitorFlags::READS_ELEMENT_PROPS) {
            return;
        }
        let mut direct = ElementPropsScan {
            source: program.source_text,
            imported: self.imports.iter().map(ImportInfo::local_name).collect(),
            scopes: vec![program.span],
            render_prop_keys: FxHashSet::default(),
            aliases: Vec::new(),
            reads: ElementPropReads::default(),
        };
        direct.visit_program(program);
        let mut reads = direct.reads;
        if !direct.aliases.is_empty() {
            let mut scan = AliasScan {
                aliases: direct.aliases,
                reads,
            };
            scan.visit_program(program);
            reads = scan.reads;
        }
        self.react_element_prop_reads.extend(reads.names);
        self.react_element_prop_reads.sort_unstable();
        self.react_element_prop_reads.dedup();
        self.has_opaque_element_props_use |= reads.has_opaque_use;
    }
}
