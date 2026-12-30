//! Proofs that `value.length` or `value.size` is a non-negative integer.
//! See `SizedValues`.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::{
    ArrayPattern, BinaryExpression, BindingIdentifier, BindingPattern, CallExpression,
    ChainElement, Expression, FormalParameter, FormalParameterRest, NewExpression, Program,
    StaticMemberExpression, TSLiteral, TSType, TSTypeAnnotation, TSTypeName,
    TSTypeOperatorOperator, VariableDeclaration, VariableDeclarationKind, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_syntax::operator::BinaryOperator;
use oxc_syntax::reference::ReferenceId;

use super::{callee_without_wrappers, is_zero, pair};

/// The global names that a proof can depend on. A file that binds one of
/// these names gets no proof through that name.
const GLOBALS: [&str; 8] = [
    "Array",
    "Map",
    "Object",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Set",
    "String",
];

/// The passes over a file that follow one `const` to the next. A longer
/// chain of bindings keeps its mutants.
const MAX_PASSES: usize = 4;

/// What a value is, when it is not `null` or `undefined`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sized {
    Array,
    Text,
    /// An array or a string.
    ArrayOrText,
    /// A `Map` or a `Set`.
    Collection,
}

impl Sized {
    /// The property that holds the number of elements.
    const fn property(self) -> &'static str {
        match self {
            Self::Array | Self::Text | Self::ArrayOrText => "length",
            Self::Collection => "size",
        }
    }

    /// The kind of a value that is `self` or `other`.
    fn or(self, other: Self) -> Option<Self> {
        if self == other {
            Some(self)
        } else if self.property() == other.property() {
            Some(Self::ArrayOrText)
        } else {
            None
        }
    }

    /// The result of the built-in method `name`.
    fn method(self, name: &str) -> Option<Self> {
        match (self, name) {
            (
                Self::Array,
                "concat" | "copyWithin" | "fill" | "filter" | "flat" | "flatMap" | "map"
                | "reverse" | "slice" | "sort" | "splice" | "toReversed" | "toSorted" | "toSpliced"
                | "with",
            )
            | (Self::Text, "split") => Some(Self::Array),
            (Self::Array, "join")
            | (
                Self::Text,
                "charAt" | "concat" | "normalize" | "padEnd" | "padStart" | "repeat" | "replace"
                | "replaceAll" | "slice" | "substring" | "toLowerCase" | "toUpperCase" | "trim"
                | "trimEnd" | "trimStart",
            ) => Some(Self::Text),
            (Self::ArrayOrText, "concat" | "slice") => Some(Self::ArrayOrText),
            _ => None,
        }
    }
}

/// A value with a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Value {
    kind: Sized,
    /// True when TypeScript also gives the value this kind. A `const` can
    /// have a wider type than its value: `const s: { length: number } = ""`.
    typed: bool,
}

impl Value {
    const fn new(kind: Sized) -> Self {
        Self { kind, typed: true }
    }

    /// The value of an expression that gives `self` or `other`.
    fn or(self, other: Self) -> Option<Self> {
        Some(Self {
            kind: self.kind.or(other.kind)?,
            typed: self.typed && other.typed,
        })
    }
}

/// The bindings that qualify, by the span of the name.
type Bindings = BTreeMap<(u32, u32), (Value, Proof)>;

/// How a binding proves its kind.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// A `const` value or a TypeScript type. Each value that the binding can
    /// hold has the kind.
    Fixed,
    /// A rest parameter without a type annotation, or a rest element. It
    /// starts as an array, so it qualifies only when no write to it exists.
    Unwritten,
}

/// Finds the expressions that hold an array, a string, a `Map` or a `Set`,
/// so that `value.length` or `value.size` is a non-negative integer. Then
/// `value.length > 0` and `value.length != 0` are the same test.
///
/// These expressions qualify:
///
/// - an array literal, a string, a template, and a `+` with a string literal
///   or a template as an operand;
/// - `new Array`, `new Map`, `new Set`, `Array.from`, `Array.of`,
///   `Object.keys`, `Object.values`, `Object.entries` and `String(...)`;
/// - a built-in method that gives an array or a string, such as `.filter()`
///   or `.trim()`, on an expression that qualifies;
/// - `a ?? b`, `a || b`, `a && b` and `c ? a : b` when `a` and `b` qualify;
/// - a name that resolves to a binding that qualifies.
///
/// A binding qualifies when it is:
///
/// - a `const` with a value that qualifies, or a `let` or `var` with such a
///   value in a TypeScript file, where the value gives the type;
/// - a declarator or parameter with an array, tuple, string, `Map` or `Set`
///   type, or with a union of such types;
/// - a rest parameter, when no write to it exists or it has an array type;
/// - the rest element of an array pattern (`[first, ...others]`), when no
///   write to it exists.
///
/// A value can also be `null` or `undefined`: the read of `.length` then
/// throws in the original and in the mutant. An optional read
/// (`value?.length`) does not throw, so the collector gives no proof for it.
///
/// Scope resolution decides which binding a reference uses, so a global or
/// a different binding with the same name gets no proof. A binding with a
/// redeclaration is not proven. In a script block of a component, no global
/// proves a value, because another block can declare its name. A `with` statement or a direct `eval` call
/// can bind a name at run time, so they cancel every proof. A type is a
/// type-level proof only: a cast such as `as any` can pass another value. A
/// program can also replace a built-in method, or the constructor that an
/// array method uses (`Symbol.species`). The rule accepts these risks.
#[derive(Default)]
pub(super) struct SizedValues {
    references: BTreeMap<ReferenceId, Value>,
    shadowed: BTreeSet<&'static str>,
    /// False for a file without a size comparison, and for a file with a
    /// `with` statement or a direct `eval` call.
    enabled: bool,
}

impl SizedValues {
    /// Reads the bindings of `program`. In a script block of a component,
    /// another block can hide a global, so a global proves nothing there.
    /// `semantic` is the scope tree when the caller already has it.
    pub(super) fn prove(
        program: &Program<'_>,
        semantic: Option<Semantic<'_>>,
        is_block: bool,
    ) -> Self {
        let mut values = Self::default();
        if is_block {
            values.shadowed.extend(GLOBALS);
        }
        let first = Scan::run(program, &values);
        let (mut bindings, shadowed) = (first.bindings, first.shadowed);
        if first.dynamic_scope {
            return values;
        }
        values.enabled = true;
        if !shadowed.is_empty() && !is_block {
            values.shadowed = shadowed;
            bindings = Scan::run(program, &values).bindings;
        }
        if bindings.is_empty() {
            return values;
        }
        let semantic = semantic.unwrap_or_else(|| SemanticBuilder::new().build(program).semantic);
        // A `const` whose value reads a proven name can then qualify too.
        for _ in 0..MAX_PASSES {
            values.references = resolved_references(&bindings, &semantic);
            let next = Scan::run(program, &values).bindings;
            if next.len() == bindings.len() {
                break;
            }
            bindings = next;
        }
        values
    }

    /// True when `it` is a `size_test` of a value with a proof. The `!=` or
    /// `==` swap then keeps the result. An arbitrary object with a `length`
    /// property has no proof, because it can be negative.
    pub(super) fn is_size_test(&self, it: &BinaryExpression<'_>) -> bool {
        self.enabled
            && size_test(it).is_some_and(|member| {
                self.value(callee_without_wrappers(&member.object))
                    .is_some_and(|value| value.kind.property() == member.property.name)
            })
    }

    /// The value of `expression`. A cast gives no value, because the cast
    /// can hide another type.
    fn value(&self, expression: &Expression<'_>) -> Option<Value> {
        match expression {
            Expression::ParenthesizedExpression(inner) => self.value(&inner.expression),
            Expression::TSSatisfiesExpression(inner) => self.value(&inner.expression),
            Expression::TSNonNullExpression(inner) => self.value(&inner.expression),
            Expression::TSAsExpression(inner)
                if inner.type_annotation.is_const_type_reference() =>
            {
                self.value(&inner.expression)
            }
            Expression::ArrayExpression(_) => Some(Value::new(Sized::Array)),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => {
                Some(Value::new(Sized::Text))
            }
            Expression::BinaryExpression(binary) => {
                is_text_concatenation(binary).then_some(Value::new(Sized::Text))
            }
            Expression::Identifier(id) => self.references.get(&id.reference_id.get()?).copied(),
            Expression::NewExpression(new) => self.constructed(new).map(Value::new),
            Expression::CallExpression(call) => self.call(call),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call(call),
                _ => None,
            },
            Expression::LogicalExpression(logical) => {
                self.value(&logical.left)?.or(self.value(&logical.right)?)
            }
            Expression::ConditionalExpression(conditional) => self
                .value(&conditional.consequent)?
                .or(self.value(&conditional.alternate)?),
            _ => None,
        }
    }

    fn constructed(&self, new: &NewExpression<'_>) -> Option<Sized> {
        let Expression::Identifier(callee) = &new.callee else {
            return None;
        };
        match self.global(callee.name.as_str())? {
            "Array" => Some(Sized::Array),
            "Map" | "Set" => Some(Sized::Collection),
            _ => None,
        }
    }

    fn call(&self, call: &CallExpression<'_>) -> Option<Value> {
        let member = match &call.callee {
            Expression::Identifier(callee) => {
                return (self.global(callee.name.as_str())? == "String")
                    .then_some(Value::new(Sized::Text));
            }
            Expression::StaticMemberExpression(member) => member,
            _ => return None,
        };
        let method = member.property.name.as_str();
        if let Expression::Identifier(object) = &member.object
            && let Some(global) = self.global(object.name.as_str())
        {
            return matches!(
                (global, method),
                ("Array", "from" | "of") | ("Object", "entries" | "keys" | "values")
            )
            .then_some(Value::new(Sized::Array));
        }
        let receiver = self.value(&member.object)?;
        if matches!(method, "replace" | "replaceAll" | "split") && !self.is_pattern(call) {
            return None;
        }
        Some(Value {
            kind: receiver.kind.method(method)?,
            ..receiver
        })
    }

    /// True when the first argument of `call` is a string or a regular
    /// expression literal. Another object can have a `Symbol.split` or
    /// `Symbol.replace` method that gives any result.
    fn is_pattern(&self, call: &CallExpression<'_>) -> bool {
        let Some(pattern) = call.arguments.first().and_then(|it| it.as_expression()) else {
            return false;
        };
        matches!(pattern, Expression::RegExpLiteral(_))
            || self
                .value(pattern)
                .is_some_and(|value| value.kind == Sized::Text)
    }

    /// The name of a known global that no binding of the file hides.
    fn global(&self, name: &str) -> Option<&'static str> {
        GLOBALS
            .into_iter()
            .find(|global| *global == name && !self.shadowed.contains(global))
    }

    /// The value that a type annotation gives.
    fn annotated(&self, annotation: Option<&TSTypeAnnotation<'_>>) -> Option<Value> {
        self.typed(&annotation?.type_annotation)
    }

    fn typed(&self, annotation: &TSType<'_>) -> Option<Value> {
        match annotation {
            TSType::TSArrayType(_) | TSType::TSTupleType(_) => Some(Value::new(Sized::Array)),
            TSType::TSStringKeyword(_) | TSType::TSTemplateLiteralType(_) => {
                Some(Value::new(Sized::Text))
            }
            TSType::TSLiteralType(literal) => {
                matches!(literal.literal, TSLiteral::StringLiteral(_))
                    .then_some(Value::new(Sized::Text))
            }
            TSType::TSParenthesizedType(inner) => self.typed(&inner.type_annotation),
            TSType::TSTypeOperatorType(operator) => (operator.operator
                == TSTypeOperatorOperator::Readonly)
                .then(|| self.typed(&operator.type_annotation))?,
            TSType::TSUnionType(union) => {
                let mut values = union
                    .types
                    .iter()
                    .filter(|member| {
                        !matches!(
                            member,
                            TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_)
                        )
                    })
                    .map(|member| self.typed(member));
                let first = values.next()??;
                values.try_fold(first, |value, member| value.or(member?))
            }
            TSType::TSTypeReference(reference) => {
                reference.type_arguments.as_ref()?;
                let TSTypeName::IdentifierReference(name) = &reference.type_name else {
                    return None;
                };
                match self.global(name.name.as_str())? {
                    "Array" | "ReadonlyArray" => Some(Value::new(Sized::Array)),
                    "Map" | "ReadonlyMap" | "ReadonlySet" | "Set" => {
                        Some(Value::new(Sized::Collection))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The size `n` of `n > 0` and `n <= 0`, and of `0 < n` and `0 >= n`, where
/// `n` is a `.length` or `.size` read without an optional link.
pub(super) fn size_test<'e, 'a>(
    it: &'e BinaryExpression<'a>,
) -> Option<&'e StaticMemberExpression<'a>> {
    let size = match it.operator {
        BinaryOperator::GreaterThan | BinaryOperator::LessEqualThan if is_zero(&it.right) => {
            &it.left
        }
        BinaryOperator::LessThan | BinaryOperator::GreaterEqualThan if is_zero(&it.left) => {
            &it.right
        }
        _ => return None,
    };
    match callee_without_wrappers(size) {
        Expression::StaticMemberExpression(member)
            if !member.optional && matches!(member.property.name.as_str(), "length" | "size") =>
        {
            Some(member)
        }
        _ => None,
    }
}

fn resolved_references(
    bindings: &Bindings,
    semantic: &Semantic<'_>,
) -> BTreeMap<ReferenceId, Value> {
    let scoping = semantic.scoping();
    let mut references = BTreeMap::new();
    for symbol in scoping.symbol_ids() {
        let Some((value, proof)) = bindings.get(&pair(scoping.symbol_span(symbol))) else {
            continue;
        };
        if !scoping.symbol_redeclarations(symbol).is_empty() {
            continue;
        }
        if *proof == Proof::Unwritten
            && scoping
                .get_resolved_references(symbol)
                .any(|reference| reference.is_write())
        {
            continue;
        }
        for reference in scoping.get_resolved_reference_ids(symbol) {
            references.insert(*reference, *value);
        }
    }
    references
}

/// True for `+` with a string literal or a template as an operand. The
/// result is a string for each value of the other operand.
fn is_text_concatenation(binary: &BinaryExpression<'_>) -> bool {
    binary.operator == BinaryOperator::Addition
        && [&binary.left, &binary.right].into_iter().any(|operand| {
            matches!(
                operand.without_parentheses(),
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
            )
        })
}

/// One pass that finds the bindings that qualify, with the references that
/// `values` already has.
struct Scan<'v> {
    values: &'v SizedValues,
    typescript: bool,
    bindings: Bindings,
    shadowed: BTreeSet<&'static str>,
    dynamic_scope: bool,
}

impl<'v> Scan<'v> {
    fn run(program: &Program<'_>, values: &'v SizedValues) -> Self {
        let mut scan = Self {
            values,
            typescript: program.source_type.is_typescript(),
            bindings: BTreeMap::new(),
            shadowed: BTreeSet::new(),
            dynamic_scope: false,
        };
        scan.visit_program(program);
        scan
    }

    fn bind(&mut self, id: &BindingIdentifier<'_>, value: Option<Value>, proof: Proof) {
        if let Some(value) = value {
            self.bindings.insert(pair(id.span), (value, proof));
        }
    }
}

impl<'a> Visit<'a> for Scan<'_> {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        let constant = it.kind == VariableDeclarationKind::Const;
        for declarator in &it.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let annotated = self.values.annotated(declarator.type_annotation.as_deref());
            let value = annotated.or_else(|| {
                let value = self.values.value(declarator.init.as_ref()?)?;
                let typed = value.typed && declarator.type_annotation.is_none();
                // The type of a `let` without an annotation is the type of
                // its first value, so each later value has the same kind.
                (constant || (self.typescript && typed)).then_some(Value { typed, ..value })
            });
            self.bind(id, value, Proof::Fixed);
        }
        walk::walk_variable_declaration(self, it);
    }

    /// A default value proves nothing: the type of the function can give the
    /// parameter a wider type than the type of the default value.
    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.pattern {
            let value = self.values.annotated(it.type_annotation.as_deref());
            self.bind(id, value, Proof::Fixed);
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_formal_parameter_rest(&mut self, it: &FormalParameterRest<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.rest.argument {
            let typed = self.values.annotated(it.type_annotation.as_deref());
            let proof = if typed.is_some() {
                Proof::Fixed
            } else {
                Proof::Unwritten
            };
            self.bind(id, Some(Value::new(Sized::Array)), proof);
        }
        walk::walk_formal_parameter_rest(self, it);
    }

    fn visit_array_pattern(&mut self, it: &ArrayPattern<'a>) {
        if let Some(rest) = &it.rest
            && let BindingPattern::BindingIdentifier(id) = &rest.argument
        {
            self.bind(id, Some(Value::new(Sized::Array)), Proof::Unwritten);
        }
        walk::walk_array_pattern(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.shadowed
            .extend(GLOBALS.into_iter().filter(|name| *name == it.name));
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.dynamic_scope = true;
        walk::walk_with_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.dynamic_scope |= callee_without_wrappers(&it.callee).is_specific_id("eval");
        walk::walk_call_expression(self, it);
    }
}
