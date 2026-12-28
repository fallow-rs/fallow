//! The side-effect rule: the calls that can change files, start or stop
//! processes, or reach a network or a database.
//!
//! The security catalogue finds injection candidates. It prefers a missed
//! call to a false report, and it skips calls with literal arguments. A
//! mutation run needs the opposite: a missed call lets a mutant delete real
//! files, and a false match only prunes a mutant. This module therefore reads
//! the file system, process and shell calls itself. It follows a callee to
//! the module that it comes from, whatever its local name is, and it ignores
//! whether an argument is a literal. It reads the calls of the network
//! modules in the same way. The catalogue and [`database_write`] find the
//! database calls, and the calls of other network clients.
//!
//! The rule reads one module. It does not follow a call into a project
//! function.

use fallow_extract::JsText;
use fallow_types::extract::ModuleInfo;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, AssignmentTarget, AssignmentTargetMaybeDefault,
    AssignmentTargetProperty, BindingPattern, CallExpression, ChainElement, Expression,
    FormalParameters, IdentifierReference, ImportDeclarationSpecifier, MemberExpression,
    ObjectPropertyKind, PropertyKey, TSModuleReference,
};
use oxc_semantic::{Semantic, SemanticBuilder, SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::database_write;
use super::layout::Layout;
use super::plan::is_side_effect_sink;
use super::side_effect_origins::{DISTINCT_SINK_MEMBERS, Origins};

/// `open` flags that only read. `r+` and `rs+` also write.
const READ_FLAGS: [&str; 2] = ["r", "rs"];

/// The template tag of the shell packages, for example `` $`rm ${path}` ``.
const SHELL_TAG: &str = "$";

/// The start offsets of the side-effect sinks of a module.
///
/// `database` is `None` when the module reaches no database client.
/// Otherwise it is the `direct` argument of [`database_write::starts`].
pub(super) fn sink_starts(
    module: &ModuleInfo,
    source: &str,
    layout: Layout,
    database: Option<bool>,
) -> Vec<u32> {
    let calls = Calls::find(source, layout);
    // The catalogue also lists file reads, because a read can leak a file.
    let mut starts: Vec<u32> = module
        .security_sinks()
        .iter()
        .filter(|site| !calls.reads.contains(&(site.span_start, site.span_end)))
        .filter(|site| is_side_effect_sink(module, site))
        .map(|site| site.span_start)
        .collect();
    starts.extend(calls.sinks);
    if let Some(direct) = database {
        starts.extend(database_write::starts(source, layout, direct));
    }
    starts
}

/// The calls of one module, by their effect.
#[derive(Default)]
struct Calls {
    /// The start offsets of the calls that count as a sink.
    sinks: Vec<u32>,
    /// The spans of the file system calls that only read.
    reads: FxHashSet<(u32, u32)>,
}

impl Calls {
    fn find(source: &str, layout: Layout) -> Self {
        let (text, kind) = layout.parse_view(source);
        fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
            let semantic = SemanticBuilder::new()
                .with_build_nodes(true)
                .build(&parsed.program)
                .semantic;
            let bindings = Bindings::collect(&semantic);
            let mut calls = Self::default();
            for node in semantic.nodes().iter() {
                calls.check(&bindings, node.kind());
            }
            calls
        })
    }

    fn check(&mut self, bindings: &Bindings<'_, '_>, kind: AstKind<'_>) {
        match kind {
            AstKind::CallExpression(call) => {
                let callee = bindings.origins(&call.callee);
                // `promisify(exec)` only wraps the function. The call of its
                // result counts.
                let wraps = callee_name(call).as_deref() == Some("promisify");
                if runs_sink(callee, &call.arguments)
                    || (!wraps && bindings.passes_sink(&call.arguments))
                {
                    self.sinks.push(call.span.start);
                } else if [Origins::FS_READ, Origins::FS_READ_FILE, Origins::FS_OPEN]
                    .into_iter()
                    .any(|read| callee.contains(read))
                {
                    self.reads.insert((call.span.start, call.span.end));
                }
            }
            AstKind::NewExpression(new) => {
                let callee = bindings.origins(&new.callee);
                if callee.contains(Origins::SOCKET)
                    || runs_sink(callee, &new.arguments)
                    || bindings.passes_sink(&new.arguments)
                {
                    self.sinks.push(new.span.start);
                }
            }
            AstKind::TaggedTemplateExpression(tagged)
                if bindings.origins(&tagged.tag).contains(Origins::SINK)
                    || bindings.is_shell_tag(&tagged.tag) =>
            {
                self.sinks.push(tagged.span.start);
            }
            _ => {}
        }
    }
}

/// The origins of the names and the properties of one module.
///
/// A property matches by its name only, whatever object holds it. A property
/// with the same name on another object can then count too. That error prunes
/// a mutant and never runs one.
struct Bindings<'s, 'a> {
    semantic: &'s Semantic<'a>,
    symbols: FxHashMap<SymbolId, Origins>,
    properties: FxHashMap<String, Origins>,
    /// Whether the current pass found a new origin.
    changed: bool,
}

impl<'s, 'a> Bindings<'s, 'a> {
    /// Reads the declarations and the assignments until no pass adds an
    /// origin, because a value can come before its source in the text. Each
    /// pass adds to a finite set, so the loop ends.
    fn collect(semantic: &'s Semantic<'a>) -> Self {
        let mut bindings = Self {
            semantic,
            symbols: FxHashMap::default(),
            properties: FxHashMap::default(),
            changed: true,
        };
        let sources: Vec<AstKind<'a>> = semantic
            .nodes()
            .iter()
            .map(oxc_semantic::AstNode::kind)
            .filter(|kind| {
                matches!(
                    kind,
                    AstKind::ImportDeclaration(_)
                        | AstKind::TSImportEqualsDeclaration(_)
                        | AstKind::VariableDeclarator(_)
                        | AstKind::FormalParameter(_)
                        | AstKind::AssignmentExpression(_)
                        | AstKind::PropertyDefinition(_)
                        | AstKind::ObjectProperty(_)
                ) || matches!(kind, AstKind::CallExpression(call) if then_object(call).is_some())
            })
            .collect();
        while std::mem::take(&mut bindings.changed) {
            for &source in &sources {
                bindings.read(source);
            }
        }
        bindings
    }

    fn read(&mut self, source: AstKind<'a>) {
        match source {
            AstKind::ImportDeclaration(import) => {
                let module = Origins::of_module(&import.source.value.text());
                for specifier in import.specifiers.iter().flatten() {
                    let origins = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(named) => {
                            module.member(Some(&named.imported.name()))
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_)
                        | ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => module,
                    };
                    self.add_symbol(specifier.local().symbol_id(), origins);
                }
            }
            AstKind::TSImportEqualsDeclaration(import) => {
                if let TSModuleReference::ExternalModuleReference(module) = &import.module_reference
                {
                    let origins = Origins::of_module(&module.expression.value.text());
                    self.add_symbol(import.id.symbol_id(), origins);
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                let elements = declarator.init.as_ref().and_then(array_elements);
                if let (BindingPattern::ArrayPattern(pattern), Some(elements)) =
                    (&declarator.id, elements)
                    && pattern.rest.is_none()
                {
                    for (target, element) in pattern.elements.iter().zip(elements) {
                        if let Some(target) = target.as_binding_pattern() {
                            let value = self.optional_origins(element.as_expression());
                            self.bind(target, value);
                        }
                    }
                    return;
                }
                let value = self.optional_origins(declarator.init.as_ref());
                self.bind(&declarator.id, value);
            }
            AstKind::FormalParameter(parameter) => {
                let value = self.optional_origins(parameter.initializer.as_deref());
                self.bind(&parameter.pattern, value);
                // `constructor(private disk = fs)` also sets `this.disk`.
                if parameter.has_modifier()
                    && let BindingPattern::BindingIdentifier(id) = &parameter.pattern
                {
                    self.add_property(&id.name, value);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                let value = self.origins(&assignment.right);
                self.assign(&assignment.left, value);
            }
            AstKind::PropertyDefinition(property) => {
                let value = self.optional_origins(property.value.as_ref());
                self.add_key(&property.key, value);
            }
            AstKind::ObjectProperty(property) => {
                let value = self.origins(&property.value);
                self.add_key(&property.key, value);
            }
            // `import("node:fs").then((fs) => ...)`.
            AstKind::CallExpression(call) => {
                let parameter = call
                    .arguments
                    .first()
                    .and_then(callback_parameters)
                    .and_then(|parameters| parameters.items.first());
                if let (Some(object), Some(parameter)) = (then_object(call), parameter) {
                    let value = self.origins(object);
                    self.bind(&parameter.pattern, value);
                }
            }
            _ => {}
        }
    }

    fn add_symbol(&mut self, symbol: SymbolId, origins: Origins) {
        if !origins.is_empty() {
            let known = self.symbols.entry(symbol).or_default();
            self.changed |= !known.contains(origins);
            known.insert(origins);
        }
    }

    fn add_property(&mut self, name: &str, origins: Origins) {
        if origins.is_empty() {
            return;
        }
        if let Some(known) = self.properties.get_mut(name) {
            self.changed |= !known.contains(origins);
            known.insert(origins);
        } else {
            self.properties.insert(name.to_owned(), origins);
            self.changed = true;
        }
    }

    fn add_key(&mut self, key: &PropertyKey<'a>, origins: Origins) {
        if let Some(name) = key.name() {
            self.add_property(&name.text(), origins);
        }
    }

    fn bind(&mut self, pattern: &BindingPattern<'a>, value: Origins) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.add_symbol(id.symbol_id(), value),
            BindingPattern::ObjectPattern(object) => {
                for property in &object.properties {
                    let member = self.key_member(value, &property.key);
                    self.bind(&property.value, member);
                }
                if let Some(rest) = &object.rest {
                    self.bind(&rest.argument, value);
                }
            }
            BindingPattern::AssignmentPattern(pattern) => {
                let value = value.with(self.origins(&pattern.right));
                self.bind(&pattern.left, value);
            }
            // The position of each element is not known here, so each name
            // gets the origins of the whole array.
            BindingPattern::ArrayPattern(array) => {
                for element in array
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    self.bind(element, value);
                }
                if let Some(rest) = &array.rest {
                    self.bind(&rest.argument, value);
                }
            }
        }
    }

    fn assign(&mut self, target: &AssignmentTarget<'a>, value: Origins) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.assign_name(id, value),
            AssignmentTarget::ObjectAssignmentTarget(object) => {
                for property in &object.properties {
                    self.assign_property(property, value);
                }
                if let Some(rest) = &object.rest {
                    self.assign(&rest.target, value);
                }
            }
            target => {
                if let Some(name) = target.as_member_expression().and_then(member_name) {
                    self.add_property(&name, value);
                }
            }
        }
    }

    fn assign_property(&mut self, property: &AssignmentTargetProperty<'a>, object: Origins) {
        match property {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                let value = self
                    .property(object, Some(&property.binding.name))
                    .with(self.optional_origins(property.init.as_ref()));
                self.assign_name(&property.binding, value);
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                let value = self.key_member(object, &property.name);
                match &property.binding {
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
                        let value = value.with(self.origins(&target.init));
                        self.assign(&target.binding, value);
                    }
                    binding => {
                        if let Some(target) = binding.as_assignment_target() {
                            self.assign(target, value);
                        }
                    }
                }
            }
        }
    }

    fn assign_name(&mut self, id: &IdentifierReference<'a>, value: Origins) {
        if let Some(symbol) = self.symbol(id) {
            self.add_symbol(symbol, value);
        }
    }

    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = id.reference_id.get()?;
        self.semantic.scoping().get_reference(reference).symbol_id()
    }

    fn is_import(&self, symbol: SymbolId) -> bool {
        self.semantic.scoping().symbol_flags(symbol).is_import()
    }

    /// Whether the module shows that the name is not an injected value: an
    /// import of another module, a function or a class.
    fn is_declared(&self, symbol: SymbolId) -> bool {
        let flags = self.semantic.scoping().symbol_flags(symbol);
        flags.is_import() || flags.is_function() || flags.is_class()
    }

    fn optional_origins(&self, expression: Option<&Expression<'_>>) -> Origins {
        expression.map_or_else(Origins::empty, |expression| self.origins(expression))
    }

    /// The origins of the value of an expression. A promise has the origins
    /// of its result, and an array has the origins of its elements.
    fn origins(&self, expression: &Expression<'_>) -> Origins {
        match expression.get_inner_expression() {
            Expression::Identifier(id) => self.name(id),
            Expression::AwaitExpression(awaited) => self.origins(&awaited.argument),
            Expression::ImportExpression(import) => module_origins(&import.source),
            Expression::CallExpression(call) => self.call_result(call),
            Expression::NewExpression(new) => self.origins(&new.callee).instance(),
            Expression::ArrayExpression(array) => array
                .elements
                .iter()
                .filter_map(|element| match element {
                    ArrayExpressionElement::SpreadElement(spread) => Some(&spread.argument),
                    element => element.as_expression(),
                })
                .fold(Origins::empty(), |all, element| {
                    all.with(self.origins(element))
                }),
            Expression::AssignmentExpression(assignment) => self.origins(&assignment.right),
            Expression::SequenceExpression(sequence) => {
                self.optional_origins(sequence.expressions.last())
            }
            Expression::ConditionalExpression(condition) => self
                .origins(&condition.consequent)
                .with(self.origins(&condition.alternate)),
            Expression::LogicalExpression(logical) => self
                .origins(&logical.left)
                .with(self.origins(&logical.right)),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call_result(call),
                ChainElement::TSNonNullExpression(inner) => self.origins(&inner.expression),
                element => element
                    .as_member_expression()
                    .map_or_else(Origins::empty, |member| self.member(member)),
            },
            expression => expression
                .as_member_expression()
                .map_or_else(Origins::empty, |member| self.member(member)),
        }
    }

    fn name(&self, id: &IdentifierReference<'_>) -> Origins {
        let Some(symbol) = self.symbol(id) else {
            return Origins::of_global(&id.name);
        };
        match self.symbols.get(&symbol) {
            Some(&origins) => origins,
            None if self.is_declared(symbol) => Origins::empty(),
            None => Origins::of_injected_name(&id.name),
        }
    }

    fn member(&self, member: &MemberExpression<'_>) -> Origins {
        self.property(
            self.origins(member.object()),
            member_name(member).as_deref(),
        )
    }

    fn key_member(&self, object: Origins, key: &PropertyKey<'_>) -> Origins {
        let name = key.name();
        self.property(object, name.as_ref().map(JsText::text).as_deref())
    }

    /// The origins of the property `name` of an object with the origins
    /// `object`. For an object of an unknown origin, the name decides.
    fn property(&self, object: Origins, name: Option<&str>) -> Origins {
        let member = object.member(name);
        let Some(name) = name.filter(|_| member.is_empty()) else {
            return member;
        };
        if let Some(&origins) = self.properties.get(name) {
            origins
        } else if DISTINCT_SINK_MEMBERS.contains(&name) {
            Origins::SINK
        } else {
            Origins::of_injected(name)
        }
    }

    /// The origins of the result of a call that gives a module or a function.
    fn call_result(&self, call: &CallExpression<'_>) -> Origins {
        let first = call.arguments.first().and_then(Argument::as_expression);
        match callee_name(call).as_deref() {
            Some("require" | "getBuiltinModule") => {
                return first.map_or_else(Origins::empty, module_origins);
            }
            Some("promisify" | "all") => return self.optional_origins(first),
            Some("bind") => {
                let function = self.origins(&call.callee);
                // `open.bind(null, path, "w")` hides the flags from the call.
                let binds_arguments = call.arguments.len() > 1 || first.is_none();
                return if function.depends_on_arguments() && binds_arguments {
                    function.with(Origins::SINK)
                } else {
                    function
                };
            }
            Some("then") => {
                // `import("node:fs").then((module) => module.default)`.
                let Some(Expression::ArrowFunctionExpression(callback)) = first else {
                    return Origins::empty();
                };
                return self.optional_origins(callback.get_expression());
            }
            _ => {}
        }
        let callee = self.origins(&call.callee);
        // `$({ cwd })` and `execa({ cwd })` give a function with options.
        if callee.contains(Origins::SINK) && matches!(first, Some(Expression::ObjectExpression(_)))
        {
            Origins::SINK
        } else {
            callee.result()
        }
    }

    /// Whether a call gets a sink function as an argument, such as
    /// `paths.forEach(fs.unlinkSync)`, or in a list, such as
    /// `setTimeout(...[fs.unlinkSync, 0, path])`. The callee can call a
    /// function such as `fs.open` with each argument.
    fn passes_sink(&self, arguments: &[Argument<'_>]) -> bool {
        arguments
            .iter()
            .filter_map(|argument| match argument {
                Argument::SpreadElement(spread) => Some(&spread.argument),
                argument => argument.as_expression(),
            })
            .any(|argument| {
                let value = self.origins(argument);
                value.is_sink() || value.depends_on_arguments()
            })
    }

    /// Whether a template tag is `$` from an unknown source: a global of
    /// `zx/globals`, a parameter or a property. A `$` that another module
    /// exports does not count.
    fn is_shell_tag(&self, tag: &Expression<'_>) -> bool {
        match tag.get_inner_expression() {
            Expression::Identifier(id) => {
                id.name == SHELL_TAG && self.symbol(id).is_none_or(|symbol| !self.is_import(symbol))
            }
            tag => tag
                .as_member_expression()
                .and_then(member_name)
                .is_some_and(|name| name == SHELL_TAG),
        }
    }
}

/// The property name of a member expression, or `None` for a computed name.
fn member_name<'b>(member: &'b MemberExpression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match member {
        MemberExpression::PrivateFieldExpression(field) => Some(field.field.name.as_str().into()),
        member => member.static_property_name().map(JsText::text),
    }
}

/// The last name of the callee: `require` or `util.promisify`.
fn callee_name<'b>(call: &'b CallExpression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match call.callee.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str().into()),
        callee => callee.as_member_expression().and_then(member_name),
    }
}

/// The object of a `promise.then(...)` call.
fn then_object<'b, 'a>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    let member = call.callee.as_member_expression()?;
    (member_name(member)? == "then").then(|| member.object())
}

fn callback_parameters<'b, 'a>(argument: &'b Argument<'a>) -> Option<&'b FormalParameters<'a>> {
    match argument {
        Argument::ArrowFunctionExpression(function) => Some(&function.params),
        Argument::FunctionExpression(function) => Some(&function.params),
        _ => None,
    }
}

/// The elements of an array literal, or of `await Promise.all([...])`, when
/// each element has a fixed position.
fn array_elements<'b, 'a>(value: &'b Expression<'a>) -> Option<&'b [ArrayExpressionElement<'a>]> {
    match value.get_inner_expression() {
        Expression::AwaitExpression(awaited) => array_elements(&awaited.argument),
        Expression::CallExpression(call) if callee_name(call)? == "all" => {
            array_elements(call.arguments.first()?.as_expression()?)
        }
        Expression::ArrayExpression(array) => {
            let fixed = !array.elements.iter().any(ArrayExpressionElement::is_spread);
            fixed.then_some(array.elements.as_slice())
        }
        _ => None,
    }
}

/// The module that a static import source names.
fn module_origins(source: &Expression<'_>) -> Origins {
    static_text(source).map_or_else(Origins::empty, |source| Origins::of_module(&source))
}

fn static_text<'b>(expression: &'b Expression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match expression.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(literal.value.text()),
        Expression::TemplateLiteral(template) => template.single_quasi().map(JsText::text),
        _ => None,
    }
}

/// Whether a call of a value with these origins is a sink.
fn runs_sink(callee: Origins, arguments: &[Argument<'_>]) -> bool {
    callee.is_sink()
        || (callee.contains(Origins::FS_OPEN) && !shows_read(arguments, is_read_flag))
        || (callee.contains(Origins::FS_READ_FILE) && !shows_read(arguments, is_read_option))
}

/// Whether the second argument of `open(path, flags)` or
/// `readFile(path, options)` shows that the call only reads. `reads` checks a
/// value. A missing argument and a callback leave the default, which reads. A
/// spread argument can hold the flags.
fn shows_read(arguments: &[Argument<'_>], reads: fn(&Expression<'_>) -> bool) -> bool {
    if arguments.iter().take(2).any(Argument::is_spread) {
        return false;
    }
    match arguments.get(1).and_then(Argument::as_expression) {
        None
        | Some(
            Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::NullLiteral(_),
        ) => true,
        Some(value) => reads(value),
    }
}

fn is_read_flag(value: &Expression<'_>) -> bool {
    static_text(value).is_some_and(|flag| READ_FLAGS.contains(&&*flag))
}

/// Whether the options of a read function open the file only to read it. A
/// text is an encoding. An options object with `flag: "w+"` empties the file,
/// and a spread or a computed key can hold that flag.
fn is_read_option(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::ObjectExpression(options) => {
            options.properties.iter().all(|property| match property {
                ObjectPropertyKind::SpreadProperty(_) => false,
                ObjectPropertyKind::MethodProperty(property) => match property.key.static_name() {
                    None => false,
                    Some(name) if name == "flag" || name == "flags" => false,
                    Some(_) => true,
                },
                ObjectPropertyKind::ObjectProperty(property) => match property.key.static_name() {
                    None => false,
                    Some(name) if name == "flag" || name == "flags" => {
                        is_read_flag(&property.value)
                    }
                    Some(_) => true,
                },
            })
        }
        value => static_text(value).is_some(),
    }
}

#[cfg(test)]
#[path = "side_effect_calls_tests.rs"]
mod tests;
