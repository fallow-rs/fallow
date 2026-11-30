//! Module objects that code holds: the value of an awaited dynamic import,
//! the `importOriginal` argument of a mock factory, `vi.importActual` and
//! `jest.requireActual`.
//!
//! By default such code reads each export of a module (see
//! `outline_refs::LOAD_NAMES`). This pass finds the uses that read fewer
//! exports:
//!
//! - a static member (`actual.run`, `(await import('./m')).run`) reads one
//!   export. A call of the member gives the module object to the function as
//!   `this`; the outline records each use of `this` in a function, and the
//!   reach rule counts it as a read (see `OutlineBody::this_reads`);
//! - an object pattern without a rest element (`const { run } = actual`)
//!   reads the listed exports;
//! - a spread into the object that a Vitest mock factory returns
//!   (`({ ...actual, run: vi.fn() })`) copies each export into the mock
//!   module and reads none.
//!
//! The copy reads no export because only code that gets the mock module can
//! get a copied value, and each way to get it names the export or reads
//! each export: an import of the name, a namespace import, a dynamic import,
//! a `require` call, an `export *` that an import of the name ends, or `this`
//! in a function that runs as a member of the mock. The copy runs no code of
//! the module: an export of a function declaration or of a pure value has no
//! getter, and a module runner gives each live binding through a getter that
//! returns the value. For a module that has not finished its evaluation (an
//! import cycle), the getter of Vite catches the error of a binding before
//! its declaration, and a native `import()` waits for the evaluation.
//!
//! The copy counts only for Vitest. Jest runs a file as CommonJS, and a
//! default import of a module without `__esModule` gives the whole module
//! object. A spread does not copy `__esModule`, because Babel and TypeScript
//! define it as not enumerable, so a default import of the mock reads each
//! export.
//!
//! Each other use keeps the old meaning: it reads each export. A mock API
//! object is `vi`, `vitest` or `jest` as a global or as an import of
//! `vitest` or `@jest/globals`. A held module must be a `const` that the
//! file does not export.
//!
//! `vi.mock(import('./m'))` gives the mock API only the source: Vitest
//! replaces the dynamic import with its source text before the file runs,
//! when the object is named `vi` or `vitest`.

use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BindingPattern, CallExpression, Expression, IdentifierReference, ObjectPattern,
    ObjectPropertyKind, PropertyKey, UnaryOperator, VariableDeclarationKind,
};
use oxc_semantic::{AstNodes, NodeId, Scoping, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashSet;

/// The member names of a mock call whose factory gets the original module.
const FACTORY_MEMBERS: [&str; 3] = ["mock", "doMock", "unstable_mockModule"];

/// The member names of a mock call whose first argument Vitest replaces
/// with the source of a dynamic import.
const SOURCE_MEMBERS: [&str; 4] = ["mock", "unmock", "doMock", "doUnmock"];

/// The names of the Vitest mock API objects.
const VITEST_NAMES: [&str; 2] = ["vi", "vitest"];

/// The test framework of a mock API object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Api {
    Vitest,
    Jest,
}

/// The result of the pass.
#[derive(Default)]
pub struct Held {
    /// The spans of the calls, the identifiers and the dynamic imports that
    /// are no load of each export.
    pub bounded: FxHashSet<(u32, u32)>,
    /// The offset of each read of a held module, with the export name.
    pub reads: Vec<(u32, String)>,
    /// The property names of a copy mock whose value is not a copy, or `*`
    /// for a computed key.
    pub opaque: std::collections::BTreeSet<String>,
    /// The offset of each reference of a `const` that holds the result of
    /// `createRequire()`. Each such reference can load a module.
    pub loads: Vec<u32>,
}

fn key(span: Span) -> (u32, u32) {
    (span.start, span.end)
}

struct Pass<'s, 'a> {
    nodes: &'s AstNodes<'a>,
    scoping: &'s Scoping,
}

/// True when `source` can hold a dynamic import or a call that gives the
/// original module. Only then does the outline build the AST nodes that
/// [`held_modules`] needs.
pub fn may_hold_modules(source: &str) -> bool {
    source.contains("import(")
        || source.contains("ock")
        || source.contains("Actual")
        || source.contains("createRequire")
}

/// Finds the uses of the held module objects in `semantic`. See the module
/// docs. A semantic model without AST nodes gives no uses, so each module
/// object then reads each export.
pub fn held_modules(semantic: &Semantic<'_>) -> Held {
    let pass = Pass {
        nodes: semantic.nodes(),
        scoping: semantic.scoping(),
    };
    let mut held = Held::default();
    for node in pass.nodes.iter() {
        let mut found = Held::default();
        let span = match node.kind() {
            AstKind::ImportExpression(import) => {
                let bounded = pass
                    .awaited(node.id())
                    .is_some_and(|value| pass.module_uses(value, &mut found));
                if !bounded {
                    continue;
                }
                import.span
            }
            AstKind::CallExpression(call) => {
                let Some(span) = pass.call_uses(call, node.id(), &mut held, &mut found) else {
                    continue;
                };
                span
            }
            _ => continue,
        };
        held.bounded.insert(key(span));
        held.bounded.extend(found.bounded);
        held.reads.extend(found.reads);
        held.opaque.extend(found.opaque);
    }
    held
}

/// The span of the dynamic import of `vi.mock(import('./m'))` or
/// `vi.mock(await import('./m'))`.
fn import_source(argument: &Argument<'_>) -> Option<Span> {
    match argument {
        Argument::ImportExpression(import) => Some(import.span),
        Argument::AwaitExpression(wait) => match wait.argument.without_parentheses() {
            Expression::ImportExpression(import) => Some(import.span),
            _ => None,
        },
        _ => None,
    }
}

/// The export names that `pattern` reads, or `None` when a rest element or
/// a computed key can read each export.
fn pattern_names(pattern: &ObjectPattern<'_>) -> Option<Vec<String>> {
    if pattern.rest.is_some() {
        return None;
    }
    pattern
        .properties
        .iter()
        .map(|property| match &property.key {
            _ if property.computed => None,
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::StringLiteral(literal) => literal.value.as_str().map(str::to_owned),
            _ => None,
        })
        .collect()
}

/// True for a node that only passes the value of its child on: parentheses
/// and the TypeScript expressions that the transform removes.
fn passes_value(kind: AstKind<'_>) -> bool {
    matches!(
        kind,
        AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_)
    )
}

impl<'a> Pass<'_, 'a> {
    /// The span of the call `call` at `id` when it gives a module object
    /// whose uses are bounded, with the uses in `found`. A `createRequire()`
    /// call and the dynamic import of `vi.mock(import('./m'))` go straight
    /// into `held`.
    fn call_uses(
        &self,
        call: &CallExpression<'a>,
        id: NodeId,
        held: &mut Held,
        found: &mut Held,
    ) -> Option<Span> {
        if let Some(callee) = self.create_require(call) {
            let references = self.held_const(id)?;
            held.bounded.insert(key(callee));
            held.loads
                .extend(references.into_iter().map(|span| span.start));
            return None;
        }
        let (api, property) = self.api_member(call)?;
        if api == Api::Vitest
            && Pass::vitest_named(call)
            && SOURCE_MEMBERS.contains(&property)
            && let Some(source) = call.arguments.first().and_then(import_source)
        {
            held.bounded.insert(key(source));
        }
        let bounded = match property {
            _ if FACTORY_MEMBERS.contains(&property) => self.factory_original(call, found),
            "importActual" => self
                .awaited(id)
                .is_some_and(|value| self.module_uses(value, found)),
            "requireActual" => self.module_uses(id, found),
            _ => false,
        };
        bounded.then_some(call.span)
    }

    /// The node that takes the value of `id`, past each node that only
    /// passes it on, and the child of that node that holds the value. A
    /// branch of a conditional expression and an operand of a logical
    /// expression also pass the value on.
    fn taker(&self, mut id: NodeId) -> (NodeId, NodeId) {
        loop {
            let parent = self.nodes.parent_id(id);
            let span = self.nodes.kind(id).span();
            let passes = match self.nodes.kind(parent) {
                AstKind::ConditionalExpression(conditional) => conditional.test.span() != span,
                AstKind::LogicalExpression(_) => true,
                kind => passes_value(kind),
            };
            if parent == id || !passes {
                return (id, parent);
            }
            id = parent;
        }
    }

    /// True when the node `taker` only tests the truth or the identity of
    /// its child at `span`. The truth of an object reads no property, and a
    /// strict comparison reads none.
    fn tests(&self, span: Span, taker: NodeId) -> bool {
        match self.nodes.kind(taker) {
            AstKind::IfStatement(it) => it.test.span() == span,
            AstKind::WhileStatement(it) => it.test.span() == span,
            AstKind::DoWhileStatement(it) => it.test.span() == span,
            AstKind::ForStatement(it) => it.test.as_ref().is_some_and(|test| test.span() == span),
            AstKind::ConditionalExpression(it) => it.test.span() == span,
            AstKind::UnaryExpression(unary) => matches!(
                unary.operator,
                UnaryOperator::LogicalNot | UnaryOperator::Typeof | UnaryOperator::Void
            ),
            AstKind::BinaryExpression(binary) => matches!(
                binary.operator,
                oxc_syntax::operator::BinaryOperator::StrictEquality
                    | oxc_syntax::operator::BinaryOperator::StrictInequality
            ),
            _ => false,
        }
    }

    /// The framework and the member name of a call on the mock API, such as
    /// `mock` of `vi.mock(...)`.
    fn api_member(&self, call: &CallExpression<'a>) -> Option<(Api, &'a str)> {
        let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
            return None;
        };
        let Expression::Identifier(object) = &member.object else {
            return None;
        };
        let api = self.api(object)?;
        Some((api, member.property.name.as_str()))
    }

    /// True when the object of the call is named `vi` or `vitest` in the
    /// text. Vitest rewrites `vi.mock(import('./m'))` only then.
    fn vitest_named(call: &CallExpression<'a>) -> bool {
        matches!(
            call.callee.without_parentheses(),
            Expression::StaticMemberExpression(member)
                if matches!(&member.object, Expression::Identifier(object)
                    if VITEST_NAMES.contains(&object.name.as_str()))
        )
    }

    /// The framework of a mock API object: a global of that name, or an
    /// import of it from the framework.
    fn api(&self, object: &IdentifierReference<'_>) -> Option<Api> {
        let by_name = |name: &str| match name {
            "vi" | "vitest" => Some(Api::Vitest),
            "jest" => Some(Api::Jest),
            _ => None,
        };
        let Some(symbol) = self
            .scoping
            .get_reference(object.reference_id())
            .symbol_id()
        else {
            return by_name(object.name.as_str());
        };
        let declaration = self.scoping.symbol_declaration(symbol);
        let AstKind::ImportSpecifier(specifier) = self.nodes.kind(declaration) else {
            return None;
        };
        let AstKind::ImportDeclaration(import) = self.nodes.parent_kind(declaration) else {
            return None;
        };
        let api = by_name(specifier.imported.name().as_str())?;
        let source = import.source.value.as_str()?;
        let expected = match api {
            Api::Vitest => "vitest",
            Api::Jest => "@jest/globals",
        };
        (source == expected).then_some(api)
    }

    /// True when the factory of a mock call gets the original module only
    /// through bounded uses: an arrow with one plain parameter, and each use
    /// of the parameter a call without arguments whose awaited value has
    /// bounded uses.
    fn factory_original(&self, call: &CallExpression<'a>, found: &mut Held) -> bool {
        let Some(Argument::ArrowFunctionExpression(arrow)) = call.arguments.get(1) else {
            return false;
        };
        let params = &arrow.params;
        let [param] = params.items.as_slice() else {
            return false;
        };
        if params.rest.is_some() || param.initializer.is_some() {
            return false;
        }
        let BindingPattern::BindingIdentifier(id) = &param.pattern else {
            return false;
        };
        let Some(symbol) = id.symbol_id.get() else {
            return false;
        };
        self.references(symbol).all(|reference| {
            let AstKind::IdentifierReference(name) = self.nodes.kind(reference) else {
                return false;
            };
            let call_id = self.nodes.parent_id(reference);
            let AstKind::CallExpression(get) = self.nodes.kind(call_id) else {
                return false;
            };
            if get.callee.span() != name.span || !get.arguments.is_empty() {
                return false;
            }
            found.bounded.insert(key(name.span));
            self.awaited(call_id)
                .is_some_and(|value| self.module_uses(value, found))
        })
    }

    fn references(&self, symbol: SymbolId) -> impl Iterator<Item = NodeId> + '_ {
        self.scoping
            .get_resolved_references(symbol)
            .map(oxc_syntax::reference::Reference::node_id)
    }

    /// The await expression that takes the value of `id`.
    fn awaited(&self, id: NodeId) -> Option<NodeId> {
        let (_, taker) = self.taker(id);
        matches!(self.nodes.kind(taker), AstKind::AwaitExpression(_)).then_some(taker)
    }

    /// True when each use of the module object that `value` gives is
    /// bounded: a static member, a spread into the object that a mock
    /// factory returns, an object pattern, or a `const` whose uses are
    /// bounded.
    fn module_uses(&self, value: NodeId, found: &mut Held) -> bool {
        let (child, taker) = self.taker(value);
        let child_span = self.nodes.kind(child).span();
        if let Some(bounded) = self.object_use(child_span, taker, found) {
            return bounded;
        }
        let AstKind::VariableDeclarator(declarator) = self.nodes.kind(taker) else {
            return false;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return false;
        };
        self.is_const(taker)
            && !self.exported(taker)
            && id.symbol_id.get().is_some_and(|symbol| {
                self.references(symbol).all(|reference| {
                    let (child, taker) = self.taker(reference);
                    let span = self.nodes.kind(child).span();
                    self.object_use(span, taker, found) == Some(true)
                })
            })
    }

    /// The use of a module object at `span` by the node `taker`: `Some(true)`
    /// for a bounded use, `Some(false)` for a use that reads each export, and
    /// `None` for a variable declarator with a plain name.
    fn object_use(&self, span: Span, taker: NodeId, found: &mut Held) -> Option<bool> {
        match self.nodes.kind(taker) {
            AstKind::StaticMemberExpression(member) if member.object.span() == span => {
                if self.writes(taker, member.span) {
                    return Some(false);
                }
                found
                    .reads
                    .push((span.start, member.property.name.to_string()));
                if self.called(taker) {
                    found.reads.push((
                        span.start,
                        format!("{}{}", crate::outline::MEMBER_CALL, member.property.name),
                    ));
                }
                Some(true)
            }
            AstKind::SpreadElement(_) => Some(self.spread_into_mock(taker, found)),
            _ if self.tests(span, taker) => Some(true),
            AstKind::VariableDeclarator(declarator)
                if declarator
                    .init
                    .as_ref()
                    .is_some_and(|init| init.span() == span) =>
            {
                match &declarator.id {
                    BindingPattern::ObjectPattern(pattern) => {
                        let Some(names) = pattern_names(pattern) else {
                            return Some(false);
                        };
                        found
                            .reads
                            .extend(names.into_iter().map(|name| (span.start, name)));
                        Some(true)
                    }
                    BindingPattern::BindingIdentifier(_) => None,
                    _ => Some(false),
                }
            }
            _ => Some(false),
        }
    }

    /// The span of the callee of `createRequire(...)`, when the callee is an
    /// import of `createRequire` from `node:module` or `module`.
    fn create_require(&self, call: &CallExpression<'a>) -> Option<Span> {
        let Expression::Identifier(callee) = call.callee.without_parentheses() else {
            return None;
        };
        let symbol = self
            .scoping
            .get_reference(callee.reference_id())
            .symbol_id()?;
        let declaration = self.scoping.symbol_declaration(symbol);
        let AstKind::ImportSpecifier(specifier) = self.nodes.kind(declaration) else {
            return None;
        };
        let AstKind::ImportDeclaration(import) = self.nodes.parent_kind(declaration) else {
            return None;
        };
        let source = import.source.value.as_str()?;
        (specifier.imported.name().as_str() == "createRequire"
            && matches!(source, "node:module" | "module"))
        .then_some(callee.span)
    }

    /// The spans of the references of the `const` that holds the value of
    /// `value`, when the value goes straight into a `const` that the file
    /// does not export.
    fn held_const(&self, value: NodeId) -> Option<Vec<Span>> {
        let (child, taker) = self.taker(value);
        let AstKind::VariableDeclarator(declarator) = self.nodes.kind(taker) else {
            return None;
        };
        let child_span = self.nodes.kind(child).span();
        if declarator
            .init
            .as_ref()
            .is_none_or(|init| init.span() != child_span)
            || !self.is_const(taker)
            || self.exported(taker)
        {
            return None;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return None;
        };
        let symbol = id.symbol_id.get()?;
        Some(
            self.references(symbol)
                .map(|reference| self.nodes.kind(reference).span())
                .collect(),
        )
    }

    /// True when the member `member` is the callee of a call or the tag of
    /// a tagged template.
    fn called(&self, member: NodeId) -> bool {
        // `(held?.run)()` gives `held` as `this` too.
        let mut child = member;
        let mut taker = self.nodes.parent_id(child);
        while matches!(self.nodes.kind(taker), AstKind::ChainExpression(_))
            || passes_value(self.nodes.kind(taker))
        {
            child = taker;
            taker = self.nodes.parent_id(child);
        }
        let span = self.nodes.kind(child).span();
        match self.nodes.kind(taker) {
            AstKind::CallExpression(call) => call.callee.span() == span,
            AstKind::TaggedTemplateExpression(tagged) => tagged.tag.span() == span,
            _ => false,
        }
    }

    /// True when the declarator `id` is part of a `const` declaration.
    fn is_const(&self, id: NodeId) -> bool {
        matches!(
            self.nodes.parent_kind(id),
            AstKind::VariableDeclaration(declaration)
                if declaration.kind == VariableDeclarationKind::Const
        )
    }

    /// True when the declarator `id` is part of an exported declaration.
    fn exported(&self, id: NodeId) -> bool {
        let declaration = self.nodes.parent_id(id);
        matches!(
            self.nodes.parent_kind(declaration),
            AstKind::ExportDeclaration(_) | AstKind::ExportNamedDeclaration(_)
        )
    }

    /// True when the member at `member` is a write target or the operand of
    /// `delete`.
    fn writes(&self, member: NodeId, span: Span) -> bool {
        let (child, taker) = self.taker(member);
        let child_span = self.nodes.kind(child).span();
        match self.nodes.kind(taker) {
            AstKind::AssignmentExpression(assign) => assign.left.span() == child_span,
            AstKind::UpdateExpression(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetPropertyProperty(_) => true,
            AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::Delete,
            AstKind::ForInStatement(statement) => statement.left.span() == span,
            AstKind::ForOfStatement(statement) => statement.left.span() == span,
            _ => false,
        }
    }

    /// True when the spread `spread` is a property of the object that a
    /// Vitest mock factory returns, and no other property of the object is a
    /// method, a getter, a setter or a function expression. Such a function
    /// gets the mock object as `this`.
    fn spread_into_mock(&self, spread: NodeId, found: &mut Held) -> bool {
        let object = self.nodes.parent_id(spread);
        let AstKind::ObjectExpression(literal) = self.nodes.kind(object) else {
            return false;
        };
        let binds_this = literal.properties.iter().any(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                property.method
                    || property.kind != oxc_ast::ast::PropertyKind::Init
                    || (!property.computed
                        && match &property.key {
                            PropertyKey::StaticIdentifier(id) => id.name == "__proto__",
                            PropertyKey::StringLiteral(literal) => {
                                literal.value.as_str() == Some("__proto__")
                            }
                            _ => false,
                        })
                    || matches!(
                        property.value.without_parentheses(),
                        Expression::FunctionExpression(_) | Expression::ClassExpression(_)
                    )
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        });
        if binds_this {
            return false;
        }
        // Another property can hold any function, so a call of it as a
        // member of the mock can give the mock to it as `this`.
        let spread_span = self.nodes.kind(spread).span();
        for property in &literal.properties {
            if let ObjectPropertyKind::SpreadProperty(other) = property
                && other.span != spread_span
            {
                found.opaque.insert("*".to_owned());
            }
            if let ObjectPropertyKind::ObjectProperty(property) = property {
                let name = match &property.key {
                    _ if property.computed => None,
                    PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                    PropertyKey::StringLiteral(literal) => {
                        literal.value.as_str().map(str::to_owned)
                    }
                    _ => None,
                };
                found.opaque.insert(name.unwrap_or_else(|| "*".to_owned()));
            }
        }
        let (child, taker) = self.taker(object);
        let child_span = self.nodes.kind(child).span();
        let function = match self.nodes.kind(taker) {
            AstKind::ArrowFunctionExpression(arrow)
                if arrow
                    .get_expression()
                    .is_some_and(|body| body.span() == child_span) =>
            {
                taker
            }
            AstKind::ReturnStatement(_) => {
                let Some(function) = self.nodes.ancestor_ids(taker).find(|id| {
                    matches!(
                        self.nodes.kind(*id),
                        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
                    )
                }) else {
                    return false;
                };
                function
            }
            _ => return false,
        };
        self.is_vitest_factory(function)
    }

    /// True when `function` is the factory argument of a Vitest mock call.
    fn is_vitest_factory(&self, function: NodeId) -> bool {
        let span = self.nodes.kind(function).span();
        let AstKind::CallExpression(call) = self.nodes.parent_kind(function) else {
            return false;
        };
        call.arguments
            .get(1)
            .is_some_and(|argument| argument.span() == span)
            && self.api_member(call).is_some_and(|(api, property)| {
                api == Api::Vitest && FACTORY_MEMBERS.contains(&property)
            })
    }
}
