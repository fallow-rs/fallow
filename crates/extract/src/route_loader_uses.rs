//! Reads of React Router and Remix loader data in a route module that need the
//! semantic model.
//!
//! The walk credits reads by name (`data.key`, `loaderData.key`). These forms
//! need the binding behind the name, so that a shadowed local or an unrelated
//! object of the same name gives no credit:
//!
//! - a route component takes `loaderData` from its props
//!   (`({ loaderData: { key } })`, `props.loaderData.key`);
//! - the code hands the data on (`{...data}`, `value={data}`, a call argument,
//!   a returned value, `??` and similar forms), so the receiver can read every
//!   key. An unknown form counts as such a use, so an unclear use never leaves
//!   a live key reported.
//!
//! A default component from another module gets the loader data there, so it
//! also counts as such a use. An `ErrorBoundary` or a `HydrateFallback` from
//! another module does not: these are often shared and read no loader data.
//!
//! `useRouteLoaderData()` names a route by an id and is not read here.

use fallow_types::extract::{ImportInfo, ImportedName};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BindingIdentifier, BindingPattern, CallExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, FormalParameters, ModuleExportName, Program,
    Statement,
};
use oxc_semantic::{AstNodes, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use rustc_hash::FxHashSet;

use crate::js_text::JsText;
use crate::namespace_member_uses::unwrap_upward;
use crate::visitor::{ROUTE_LOADER_DATA_SOURCES, string_literal_union};

/// The module exports that the framework renders with a `loaderData` prop.
const ROUTE_COMPONENT_EXPORTS: &[&str] = &["default", "ErrorBoundary", "HydrateFallback"];

/// The bound on the wrappers (`memo(withAuth(Page))`) and aliases that lead
/// from a route component export to its function.
const MAX_COMPONENT_DEPTH: u8 = 8;

/// The React hooks that take a dependency list.
const DEPENDENCY_HOOKS: &[&str] = &[
    "useCallback",
    "useEffect",
    "useImperativeHandle",
    "useInsertionEffect",
    "useLayoutEffect",
    "useMemo",
];

/// What a route module reads from its own loader data.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RouteLoaderUses {
    /// The code hands the data on, so each key can be read.
    pub whole: bool,
    /// The keys that the code reads.
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Value {
    /// The loader data itself.
    Data,
    /// The props of a route component, which carry `loaderData`.
    Props,
}

/// Where the function of a route component is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    /// In this module, or not found.
    Local,
    /// In another module, where this pass cannot see its reads.
    Imported,
}

/// Collect what a route module reads from its own loader data.
pub fn collect(
    semantic: &Semantic<'_>,
    program: &Program<'_>,
    imports: &[ImportInfo],
) -> RouteLoaderUses {
    let mut pass = Pass {
        semantic,
        nodes: semantic.nodes(),
        imports,
        whole: false,
        keys: FxHashSet::default(),
        seen: FxHashSet::default(),
        pending: Vec::new(),
    };
    pass.bind_route_components(program);
    for node in pass.nodes.iter() {
        if let AstKind::CallExpression(call) = node.kind()
            && pass.is_loader_hook(call)
        {
            pass.read_data(node.id(), call.span);
        }
    }
    while let Some((symbol, value)) = pass.pending.pop() {
        pass.read_references(symbol, value);
    }
    let mut keys: Vec<String> = pass.keys.into_iter().collect();
    keys.sort_unstable();
    RouteLoaderUses {
        whole: pass.whole,
        keys,
    }
}

struct Pass<'s, 'a> {
    semantic: &'s Semantic<'a>,
    nodes: &'s AstNodes<'a>,
    imports: &'s [ImportInfo],
    whole: bool,
    keys: FxHashSet<String>,
    seen: FxHashSet<(SymbolId, Value)>,
    pending: Vec<(SymbolId, Value)>,
}

impl<'a> Pass<'_, 'a> {
    fn bind_route_components(&mut self, program: &Program<'a>) {
        for statement in &program.body {
            match statement {
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        self.bind_component(&function.params);
                    }
                    declaration => {
                        if let Some(expression) = declaration.as_expression()
                            && self.bind_component_expression(expression, 0) == Component::Imported
                        {
                            self.whole = true;
                        }
                    }
                },
                Statement::ExportDeclaration(export) => {
                    self.bind_component_declaration(&export.declaration);
                }
                Statement::ExportNamedDeclaration(export) if !export.export_kind.is_type() => {
                    for specifier in &export.specifiers {
                        if !specifier.export_kind.is_type()
                            && is_route_component_export(&specifier.exported)
                            && let ModuleExportName::IdentifierReference(local) = &specifier.local
                            && let Some(reference) = local.reference_id.get()
                            && let Some(symbol) =
                                self.semantic.scoping().get_reference(reference).symbol_id()
                            && self.bind_component_symbol(symbol, 0) == Component::Imported
                            && specifier.exported.name() == "default"
                        {
                            self.whole = true;
                        }
                    }
                }
                Statement::ExportFromDeclaration(export) if !export.export_kind.is_type() => {
                    self.whole |= export.specifiers.iter().any(|specifier| {
                        !specifier.export_kind.is_type() && specifier.exported.name() == "default"
                    });
                }
                _ => {}
            }
        }
    }

    fn bind_component_declaration(&mut self, declaration: &Declaration<'a>) {
        match declaration {
            Declaration::FunctionDeclaration(function)
                if function
                    .id
                    .as_ref()
                    .is_some_and(|id| ROUTE_COMPONENT_EXPORTS.contains(&id.name.as_str())) =>
            {
                self.bind_component(&function.params);
            }
            Declaration::VariableDeclaration(variables) => {
                for declarator in &variables.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id
                        && ROUTE_COMPONENT_EXPORTS.contains(&id.name.as_str())
                        && let Some(init) = &declarator.init
                    {
                        self.bind_component_expression(init, 0);
                    }
                }
            }
            _ => {}
        }
    }

    fn bind_component_expression(&mut self, expression: &Expression<'a>, depth: u8) -> Component {
        if depth > MAX_COMPONENT_DEPTH {
            return Component::Local;
        }
        match expression.get_inner_expression() {
            Expression::FunctionExpression(function) => {
                self.bind_component(&function.params);
                Component::Local
            }
            Expression::ArrowFunctionExpression(arrow) => {
                self.bind_component(&arrow.params);
                Component::Local
            }
            Expression::Identifier(identifier) => {
                if let Some(reference) = identifier.reference_id.get()
                    && let Some(symbol) =
                        self.semantic.scoping().get_reference(reference).symbol_id()
                {
                    self.bind_component_symbol(symbol, depth + 1)
                } else {
                    Component::Local
                }
            }
            // `memo(Page, areEqual)`: only the first argument is the component.
            Expression::CallExpression(call) => {
                match call.arguments.first().and_then(Argument::as_expression) {
                    Some(argument) => self.bind_component_expression(argument, depth + 1),
                    None => Component::Local,
                }
            }
            _ => Component::Local,
        }
    }

    fn bind_component_symbol(&mut self, symbol: SymbolId, depth: u8) -> Component {
        let scoping = self.semantic.scoping();
        if scoping.symbol_flags(symbol).is_import() {
            return Component::Imported;
        }
        match self.nodes.kind(scoping.symbol_declaration(symbol)) {
            AstKind::Function(function) => {
                self.bind_component(&function.params);
                Component::Local
            }
            AstKind::VariableDeclarator(declarator) => match &declarator.init {
                Some(init) => self.bind_component_expression(init, depth),
                None => Component::Local,
            },
            _ => Component::Local,
        }
    }

    fn bind_component(&mut self, params: &FormalParameters<'a>) {
        if let Some(props) = params.items.first() {
            self.bind_pattern(&props.pattern, Value::Props);
        }
    }

    /// Bind the names of a pattern that takes `value` apart.
    fn bind_pattern(&mut self, pattern: &BindingPattern<'a>, value: Value) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.bind_name(id, value),
            BindingPattern::AssignmentPattern(assignment) => {
                self.bind_pattern(&assignment.left, value);
            }
            BindingPattern::ObjectPattern(object) => {
                let mut takes_loader_data = false;
                for property in &object.properties {
                    let name = property
                        .key
                        .static_name()
                        .map(|name| name.text().into_owned());
                    match (value, name) {
                        (Value::Data, Some(name)) => {
                            self.keys.insert(name);
                        }
                        (Value::Props, Some(name)) if name == "loaderData" => {
                            takes_loader_data = true;
                            self.bind_pattern(&property.value, Value::Data);
                        }
                        (_, Some(_)) => {}
                        (_, None) => self.whole = true,
                    }
                }
                if let Some(rest) = &object.rest {
                    match value {
                        Value::Data => self.whole = true,
                        // A rest does not hold a property that the pattern names.
                        Value::Props if takes_loader_data => {}
                        Value::Props => self.bind_pattern(&rest.argument, Value::Props),
                    }
                }
            }
            BindingPattern::ArrayPattern(_) => self.whole = true,
        }
    }

    fn bind_name(&mut self, id: &BindingIdentifier<'a>, value: Value) {
        if let Some(symbol) = id.symbol_id.get()
            && self.seen.insert((symbol, value))
        {
            self.pending.push((symbol, value));
        }
    }

    fn read_references(&mut self, symbol: SymbolId, value: Value) {
        let semantic = self.semantic;
        for reference in semantic.scoping().get_resolved_references(symbol) {
            if !reference.is_read() {
                continue;
            }
            let node_id = reference.node_id();
            let span = self.nodes.kind(node_id).span();
            match value {
                Value::Data => self.read_data(node_id, span),
                Value::Props => self.read_props(node_id, span),
            }
        }
    }

    /// Classify one place where the code has the loader data.
    fn read_data(&mut self, node_id: NodeId, span: Span) {
        let (node_id, span) = self.unwrap_chain(node_id, span);
        match self.nodes.parent_kind(node_id) {
            AstKind::StaticMemberExpression(member) if member.object.span() == span => {
                self.keys.insert(member.property.name.to_string());
            }
            AstKind::JSXMemberExpression(member) if member.object.span() == span => {
                self.keys.insert(member.property.name.to_string());
            }
            AstKind::ComputedMemberExpression(member) if member.object.span() == span => {
                match self.key_names(&member.expression) {
                    Some(names) => self.keys.extend(names),
                    None => self.whole = true,
                }
            }
            // `'key' in data` reads whether the key is there. With an unknown
            // key it is only a test.
            AstKind::BinaryExpression(binary)
                if binary.operator == BinaryOperator::In && binary.right.span() == span =>
            {
                self.keys
                    .extend(self.key_names(&binary.left).unwrap_or_default());
            }
            AstKind::VariableDeclarator(declarator) => {
                self.bind_pattern(&declarator.id, Value::Data);
            }
            _ => self.read_opaque(node_id, span),
        }
    }

    /// Classify one place where the code has the props of a route component.
    fn read_props(&mut self, node_id: NodeId, span: Span) {
        let (node_id, span) = self.unwrap_chain(node_id, span);
        let parent = self.nodes.parent_id(node_id);
        match self.nodes.kind(parent) {
            AstKind::StaticMemberExpression(member) if member.object.span() == span => {
                if member.property.name == "loaderData" {
                    self.read_data(parent, member.span);
                }
            }
            AstKind::JSXMemberExpression(member) if member.object.span() == span => {
                if member.property.name == "loaderData" {
                    self.read_data(parent, member.span);
                }
            }
            AstKind::ComputedMemberExpression(member) if member.object.span() == span => {
                match self.key_names(&member.expression) {
                    Some(names) if names.iter().all(|name| name != "loaderData") => {}
                    Some(_) => self.read_data(parent, member.span),
                    None => self.whole = true,
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                self.bind_pattern(&declarator.id, Value::Props);
            }
            _ => self.read_opaque(node_id, span),
        }
    }

    /// The names that a computed key can have: a string literal, a conditional
    /// of these, or a binding with a string-literal union type, as the walk
    /// reads them. `None` when the key can have any name.
    fn key_names(&self, key: &Expression<'a>) -> Option<Vec<String>> {
        match key.get_inner_expression() {
            Expression::StringLiteral(literal) => Some(vec![literal.value.text().into_owned()]),
            Expression::ConditionalExpression(conditional) => {
                let mut names = self.key_names(&conditional.consequent)?;
                names.extend(self.key_names(&conditional.alternate)?);
                Some(names)
            }
            Expression::Identifier(identifier) => {
                let scoping = self.semantic.scoping();
                let reference = scoping.get_reference(identifier.reference_id.get()?);
                let declaration = scoping.symbol_declaration(reference.symbol_id()?);
                let (pattern, annotation) = match self.nodes.kind(declaration) {
                    AstKind::FormalParameter(param) => (&param.pattern, &param.type_annotation),
                    AstKind::VariableDeclarator(declarator) => {
                        (&declarator.id, &declarator.type_annotation)
                    }
                    _ => return None,
                };
                if !matches!(pattern, BindingPattern::BindingIdentifier(_)) {
                    return None;
                }
                string_literal_union(&annotation.as_deref()?.type_annotation)
            }
            _ => None,
        }
    }

    /// Step out of the wrappers that keep the value, also out of an optional
    /// chain, as in `props?.loaderData`.
    fn unwrap_chain(&self, node_id: NodeId, span: Span) -> (NodeId, Span) {
        let (node_id, span) = unwrap_upward(self.nodes, node_id, span);
        match self.nodes.parent_kind(node_id) {
            AstKind::ChainExpression(chain) => {
                self.unwrap_chain(self.nodes.parent_id(node_id), chain.span)
            }
            _ => (node_id, span),
        }
    }

    /// A use that is not a member access or a destructure. The receiver of a
    /// value that the code passes on can read every key.
    fn read_opaque(&mut self, node_id: NodeId, span: Span) {
        // As in `{data && <View />}`.
        if self.is_only_tested(node_id) {
            return;
        }
        let parent = self.nodes.parent_id(node_id);
        let stays_here = match self.nodes.kind(parent) {
            AstKind::CallExpression(call) => call.callee.span() == span,
            AstKind::AssignmentExpression(assignment) => assignment.right.span() != span,
            // A computed key, as in `{ [data]: 1 }`.
            AstKind::ObjectProperty(property) => property.value.span() != span,
            AstKind::ArrayExpression(array) => self.is_dependency_list(parent, array.span),
            AstKind::UnaryExpression(_)
            | AstKind::BinaryExpression(_)
            | AstKind::SwitchStatement(_)
            | AstKind::SwitchCase(_)
            | AstKind::TSTypeQuery(_)
            | AstKind::TSQualifiedName(_) => true,
            _ => false,
        };
        if !stays_here {
            self.whole = true;
        }
    }

    /// Whether the array at `node_id` is the dependency list of a React hook,
    /// as in `useMemo(() => data.key, [data])`. React only compares its items.
    /// Another hook can read them, as in `useReducer(reducer, [data])`.
    fn is_dependency_list(&self, node_id: NodeId, span: Span) -> bool {
        let (node_id, span) = self.unwrap_chain(node_id, span);
        let AstKind::CallExpression(call) = self.nodes.parent_kind(node_id) else {
            return false;
        };
        call.arguments.len() > 1
            && call.arguments.last().map(GetSpan::span) == Some(span)
            && self
                .imported_callee(call, &["react"])
                .is_some_and(|name| DEPENDENCY_HOOKS.contains(&name))
    }

    /// Whether the code only tests the value at `node_id`, so that no receiver
    /// gets it.
    fn is_only_tested(&self, node_id: NodeId) -> bool {
        let span = self.nodes.kind(node_id).span();
        let (node_id, span) = self.unwrap_chain(node_id, span);
        match self.nodes.parent_kind(node_id) {
            // As in `data || init();`.
            AstKind::ExpressionStatement(_) => true,
            AstKind::IfStatement(statement) => statement.test.span() == span,
            AstKind::WhileStatement(statement) => statement.test.span() == span,
            AstKind::DoWhileStatement(statement) => statement.test.span() == span,
            AstKind::ForStatement(statement) => statement
                .test
                .as_ref()
                .is_some_and(|test| test.span() == span),
            AstKind::ConditionalExpression(conditional) => conditional.test.span() == span,
            AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::LogicalNot,
            AstKind::BinaryExpression(binary) => binary.operator.is_equality(),
            // An operand can be the value of the outer expression.
            AstKind::LogicalExpression(logical) => {
                (logical.operator == LogicalOperator::And && logical.left.span() == span)
                    || self.is_only_tested(self.nodes.parent_id(node_id))
            }
            _ => false,
        }
    }

    /// Whether `call` is `useLoaderData()` of a router package.
    fn is_loader_hook(&self, call: &CallExpression<'a>) -> bool {
        self.imported_callee(call, ROUTE_LOADER_DATA_SOURCES) == Some("useLoaderData")
    }

    /// The export of one of `sources` that `call` calls, by its name or as a
    /// member of the module object. A local binding that shadows the import
    /// gives `None`.
    fn imported_callee<'c>(
        &'c self,
        call: &'c CallExpression<'a>,
        sources: &[&str],
    ) -> Option<&'c str> {
        let (local, member) = match &call.callee {
            Expression::Identifier(local) => (local, None),
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::Identifier(object) => (object, Some(member.property.name.as_str())),
                _ => return None,
            },
            _ => return None,
        };
        let scoping = self.semantic.scoping();
        let symbol = scoping
            .get_reference(local.reference_id.get()?)
            .symbol_id()?;
        if !scoping.symbol_flags(symbol).is_import() {
            return None;
        }
        self.imports
            .iter()
            .filter(|import| {
                import.local_name() == local.name.as_str()
                    && sources.contains(&import.source.as_str())
            })
            .find_map(|import| match (import.imported_name(), member) {
                (ImportedName::Named(name), None) => Some(name),
                (
                    ImportedName::Namespace
                    | ImportedName::Default
                    | ImportedName::Named("default"),
                    Some(member),
                ) => Some(member),
                _ => None,
            })
    }
}

fn is_route_component_export(exported: &ModuleExportName<'_>) -> bool {
    ROUTE_COMPONENT_EXPORTS
        .iter()
        .any(|name| exported.name() == *name)
}
