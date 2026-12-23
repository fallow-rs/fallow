//! Details of the syntax that has no token of its own, such as `?.`, `!`, JSX
//! text and class member modifiers (issue #7389).
//!
//! The visitor adds each detail to a neighbor token, so the token count and
//! the token spans do not change.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_syntax::precedence::{GetPrecedence, Precedence};

use super::token_stream::DetailKind;
use super::token_types::IdentifierRole;
use super::token_visitor::TokenExtractor;

/// Whether an operand of the same strength as its operator needs parentheses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operand {
    /// It does not: `(a + b) + c` is `a + b + c`.
    Loose,
    /// It does: `a + (b + c)`.
    Tight,
}

impl<'a> TokenExtractor<'_, 'a> {
    /// Add `syntax` as a detail of the next token.
    pub(super) fn mark_before(&mut self, syntax: &str) {
        self.tokens.push_detail_before(DetailKind::Syntax, syntax);
    }

    /// Add `syntax` as a detail of the last token.
    pub(super) fn mark_after(&mut self, syntax: &str) {
        self.tokens.push_detail_after(DetailKind::Syntax, syntax);
    }

    /// Add the set `flags` as one detail of the next token.
    pub(super) fn mark_flags_before(&mut self, flags: &[(bool, &str)]) {
        let text = joined_flags(flags);
        if !text.is_empty() {
            self.mark_before(&text);
        }
    }

    /// Add the set `flags` as one detail of the last token.
    pub(super) fn mark_flags_after(&mut self, flags: &[(bool, &str)]) {
        let text = joined_flags(flags);
        if !text.is_empty() {
            self.mark_after(&text);
        }
    }

    /// The modifiers and the private name of a class member. `ts_flags` holds
    /// the modifiers that TypeScript adds.
    fn mark_class_member(
        &mut self,
        key: &PropertyKey<'a>,
        js_flags: &[(bool, &str)],
        accessibility: Option<TSAccessibility>,
        ts_flags: &[(bool, &str)],
    ) {
        self.mark_flags_before(js_flags);
        if !self.stripping_declarations() {
            if let Some(accessibility) = accessibility {
                self.mark_before(accessibility.as_str());
            }
            self.mark_flags_before(ts_flags);
        }
        if let PropertyKey::PrivateIdentifier(name) = key {
            self.tokens
                .push_detail_before(DetailKind::Name(IdentifierRole::Member), name.name.as_str());
        }
    }

    /// Details of a node whose syntax has no token. An operator of a type has
    /// the number of its operands, so their nesting needs no parentheses.
    pub(super) fn mark_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::JSXText(it) => {
                let mut words = String::with_capacity(it.value.len());
                for word in it.value.split_whitespace() {
                    if !words.is_empty() {
                        words.push(' ');
                    }
                    words.push_str(word);
                }
                if !words.is_empty() {
                    self.tokens.extend_text_detail_after(&words);
                }
            }
            AstKind::JSXFragment(_) => self.mark_after("<>"),
            AstKind::JSXAttribute(it) => self.mark_flags_before(&[(it.value.is_some(), "=")]),
            AstKind::JSXSpreadChild(_) => self.mark_before("..."),
            AstKind::JSXMemberExpression(_) => self.mark_before("jsx ."),
            AstKind::JSXNamespacedName(_) => self.mark_before("jsx :"),
            _ => self.mark_expression_node(kind),
        }
    }

    /// Details of an expression that is not JSX.
    fn mark_expression_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::BigIntLiteral(it) => {
                self.tokens
                    .push_detail_after(DetailKind::Number, it.value.as_str());
            }
            AstKind::ParenthesizedExpression(it) if is_sequence(it) => self.mark_before("("),
            AstKind::PrivateInExpression(it) => {
                self.tokens.push_detail_before(
                    DetailKind::Name(IdentifierRole::Member),
                    it.left.name.as_str(),
                );
                self.mark_before("in");
            }
            AstKind::ImportExpression(it) => {
                self.mark_before(it.phase.map_or("import()", ImportPhase::as_str));
            }
            AstKind::YieldExpression(it) if it.delegate => self.mark_after("*"),
            AstKind::Function(it) => self.mark_flags_after(&[
                (it.generator, "*"),
                (it.declare && !self.stripping_declarations(), "declare"),
            ]),
            AstKind::ArrayExpression(it)
                if it.elements.iter().any(ArrayExpressionElement::is_elision) =>
            {
                let holes = it
                    .elements
                    .iter()
                    .map(|element| if element.is_elision() { ',' } else { 'x' });
                self.mark_before(&holes.collect::<String>());
            }
            AstKind::ObjectProperty(it) => self.mark_flags_before(&[
                (it.kind == PropertyKind::Get, "get"),
                (it.kind == PropertyKind::Set, "set"),
                (it.computed, "[]"),
            ]),
            _ => self.mark_binding_node(kind),
        }
    }

    /// Details of a pattern, a declaration or a statement.
    fn mark_binding_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::BindingRestElement(_) | AstKind::AssignmentTargetRest(_) => {
                self.mark_before("...");
            }
            AstKind::ArrayPattern(it) => {
                let elements = it
                    .elements
                    .iter()
                    .map(|element| if element.is_none() { ',' } else { 'x' });
                let elements = std::iter::once('[').chain(elements);
                self.mark_before(&elements.collect::<String>());
            }
            AstKind::ArrayAssignmentTarget(it) => {
                let elements = it
                    .elements
                    .iter()
                    .map(|element| if element.is_none() { ',' } else { 'x' });
                let elements = std::iter::once('[').chain(elements);
                self.mark_before(&elements.collect::<String>());
            }
            AstKind::BindingProperty(it) => self.mark_flags_before(&[(it.computed, "[]")]),
            AstKind::VariableDeclaration(it) => self.mark_flags_after(&[
                (it.kind == VariableDeclarationKind::Using, "using"),
                (
                    it.kind == VariableDeclarationKind::AwaitUsing,
                    "await using",
                ),
                (it.declare && !self.stripping_declarations(), "declare"),
            ]),
            AstKind::LabeledStatement(it) => self.mark_label(Some(&it.label)),
            AstKind::DebuggerStatement(_) => self.mark_after("debugger"),
            AstKind::TryStatement(it) if it.finalizer.is_some() => self.mark_after("finally"),
            AstKind::StaticBlock(_) => self.mark_before("static {}"),
            AstKind::Decorator(_) => self.mark_before("@"),
            _ => self.mark_class_node(kind),
        }
    }

    /// Modifiers of a class, of its members and of their parameters.
    fn mark_class_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::Class(it) if !self.stripping_declarations() => self.mark_flags_after(&[
                (it.r#abstract, "abstract"),
                (it.declare, "declare"),
                (!it.implements.is_empty(), "implements"),
            ]),
            AstKind::MethodDefinition(it) => self.mark_class_member(
                &it.key,
                &[
                    (it.r#static, "static"),
                    (it.kind == MethodDefinitionKind::Get, "get"),
                    (it.kind == MethodDefinitionKind::Set, "set"),
                    (it.computed, "[]"),
                ],
                it.accessibility,
                &[
                    (it.r#override, "override"),
                    (it.optional, "?"),
                    (it.r#type.is_abstract(), "abstract"),
                ],
            ),
            AstKind::PropertyDefinition(it) => self.mark_class_member(
                &it.key,
                &[(it.r#static, "static"), (it.computed, "[]")],
                it.accessibility,
                &[
                    (it.declare, "declare"),
                    (it.r#override, "override"),
                    (it.optional, "?"),
                    (it.definite, "!"),
                    (it.readonly, "readonly"),
                    (it.r#type.is_abstract(), "abstract"),
                ],
            ),
            AstKind::AccessorProperty(it) => self.mark_class_member(
                &it.key,
                &[
                    (true, "accessor"),
                    (it.r#static, "static"),
                    (it.computed, "[]"),
                ],
                it.accessibility,
                &[
                    (it.r#override, "override"),
                    (it.definite, "!"),
                    (it.r#type.is_abstract(), "abstract"),
                ],
            ),
            AstKind::FormalParameter(it) if !self.stripping_annotations() => {
                if let Some(accessibility) = it.accessibility {
                    self.mark_before(accessibility.as_str());
                }
                self.mark_flags_before(&[
                    (it.optional, "?"),
                    (it.readonly, "readonly"),
                    (it.r#override, "override"),
                ]);
            }
            _ => self.mark_type_node(kind),
        }
    }

    /// Details of a type. Some types have no token at all, such as `object`, so
    /// each detail goes to the last token. The details of nested types then stay
    /// in the order of the source and cannot reach the code after the type.
    fn mark_type_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::TSArrayType(_) => self.mark_after("T[]"),
            AstKind::TSTupleType(it) => {
                self.mark_after(&format!("tuple {}", it.element_types.len()));
            }
            AstKind::TSUnionType(it) => self.mark_after(&format!("| {}", it.types.len())),
            AstKind::TSIntersectionType(it) => self.mark_after(&format!("& {}", it.types.len())),
            AstKind::TSTypeLiteral(it) => {
                self.mark_after(&format!("type {{}} {}", it.members.len()));
            }
            AstKind::TSOptionalType(_) => self.mark_after("T?"),
            AstKind::TSRestType(_) => self.mark_after("...T"),
            AstKind::TSNamedTupleMember(it) if it.optional => self.mark_after("name?"),
            AstKind::TSTypeOperator(it) => self.mark_after(it.operator.to_str()),
            AstKind::TSTypeQuery(_) => self.mark_after("typeof T"),
            AstKind::TSIndexedAccessType(_) => self.mark_after("T[K]"),
            AstKind::TSConditionalType(_) => self.mark_after("T extends ? :"),
            AstKind::TSInferType(_) => self.mark_after("infer"),
            _ => self.mark_type_signature_node(kind),
        }
    }

    /// Details of a type with a signature or a pattern of its own.
    fn mark_type_signature_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::TSFunctionType(_) => self.mark_after("() => T"),
            AstKind::TSConstructorType(it) => {
                self.mark_after(if it.r#abstract {
                    "abstract new"
                } else {
                    "new () => T"
                });
            }
            AstKind::TSMappedType(it) => self.mark_after(&format!(
                "mapped readonly {:?} optional {:?} as {}",
                it.readonly,
                it.optional,
                it.name_type.is_some()
            )),
            AstKind::TSTemplateLiteralType(it) => {
                let quasis = it.quasis.iter().map(|quasi| quasi.value.raw.as_str());
                let text = quasis.collect::<Vec<_>>().join("${}");
                self.tokens.push_detail_after(DetailKind::Text, &text);
            }
            AstKind::TSTypeParameter(it) => self.mark_flags_before(&[
                (it.r#const, "const"),
                (it.r#in, "in"),
                (it.out, "out"),
                (it.constraint.is_some(), "extends"),
                (it.default.is_some(), "="),
            ]),
            AstKind::TSTypePredicate(it) => {
                self.mark_after(if it.asserts { "asserts" } else { "is" });
            }
            AstKind::TSSymbolKeyword(_) => self.mark_after("symbol"),
            AstKind::TSObjectKeyword(_) => self.mark_after("object"),
            AstKind::TSBigIntKeyword(_) => self.mark_after("bigint"),
            AstKind::TSThisType(_) => self.mark_after("this"),
            _ => self.mark_type_member_node(kind),
        }
    }

    /// Details of a member of a type and of a declaration that has only types.
    fn mark_type_member_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::TSPropertySignature(it) => self.mark_flags_before(&[
                (it.optional, "?"),
                (it.readonly, "readonly"),
                (it.computed, "[]"),
            ]),
            AstKind::TSMethodSignature(it) => self.mark_flags_before(&[
                (it.kind == TSMethodSignatureKind::Get, "get"),
                (it.kind == TSMethodSignatureKind::Set, "set"),
                (it.optional, "?"),
                (it.computed, "[]"),
            ]),
            AstKind::TSIndexSignature(it) => self.mark_flags_after(&[
                (true, "[key]"),
                (it.r#static, "static"),
                (it.readonly, "readonly"),
            ]),
            AstKind::TSEnumDeclaration(it) => {
                self.mark_flags_after(&[(it.r#const, "const"), (it.declare, "declare")]);
            }
            AstKind::TSCallSignatureDeclaration(_) => self.mark_after("()"),
            AstKind::TSConstructSignatureDeclaration(_) => self.mark_after("new ()"),
            AstKind::TSTypeAssertion(_) if !self.stripping_declarations() => {
                self.mark_after("<T>value");
            }
            AstKind::TSExportAssignment(_) => self.mark_after("export ="),
            _ => {}
        }
    }

    /// Tokenize an operand. Parentheses are a detail only when the code groups
    /// in another way without them: `(a + b) * c`, but not `(a * b) + c`.
    pub(super) fn visit_operand(
        &mut self,
        expr: &Expression<'a>,
        parent: Precedence,
        side: Operand,
    ) {
        let mut inner = expr;
        let mut parenthesized = false;
        loop {
            inner = match inner {
                Expression::ParenthesizedExpression(it) => {
                    parenthesized = true;
                    &it.expression
                }
                Expression::TSAsExpression(it) if self.stripping_declarations() => &it.expression,
                Expression::TSSatisfiesExpression(it) if self.stripping_declarations() => {
                    &it.expression
                }
                Expression::TSNonNullExpression(it) if self.stripping_declarations() => {
                    &it.expression
                }
                _ => break,
            };
        }
        let strength = binding_strength(inner);
        let groups = strength < parent || (side == Operand::Tight && strength == parent);
        if parenthesized && groups {
            self.mark_before("(");
            self.visit_expression(inner);
            self.mark_after(")");
        } else {
            self.visit_expression(inner);
        }
    }

    /// The two operands of a binary operator. Only `**` groups from the right.
    pub(super) fn operand_sides(parent: Precedence) -> (Operand, Operand) {
        if parent == Precedence::Exponentiation {
            (Operand::Tight, Operand::Loose)
        } else {
            (Operand::Loose, Operand::Tight)
        }
    }

    pub(super) fn mark_label(&mut self, label: Option<&LabelIdentifier<'a>>) {
        if let Some(label) = label {
            self.tokens
                .push_detail_before(DetailKind::Name(IdentifierRole::Local), label.name.as_str());
        }
    }
}

/// The names of the set `flags`, separated by spaces.
fn joined_flags(flags: &[(bool, &str)]) -> String {
    let set = flags.iter().filter(|(set, _)| *set).map(|(_, name)| *name);
    set.collect::<Vec<_>>().join(" ")
}

/// Whether the parentheses hold a comma expression. `f((a, b))` has one
/// argument and `f(a, b)` has two.
pub(super) const fn is_sequence(it: &ParenthesizedExpression<'_>) -> bool {
    matches!(it.expression, Expression::SequenceExpression(_))
}

/// How strongly `expr` binds as an operand. An optional chain ends at its
/// parentheses, so it binds less than a call.
fn binding_strength(expr: &Expression<'_>) -> Precedence {
    match expr {
        Expression::SequenceExpression(_) => Precedence::Comma,
        Expression::YieldExpression(_) => Precedence::Yield,
        Expression::AssignmentExpression(_) | Expression::ArrowFunctionExpression(_) => {
            Precedence::Assign
        }
        Expression::ConditionalExpression(_) => Precedence::Conditional,
        Expression::LogicalExpression(it) => it.operator.precedence(),
        Expression::BinaryExpression(it) => it.operator.precedence(),
        Expression::PrivateInExpression(_)
        | Expression::TSAsExpression(_)
        | Expression::TSSatisfiesExpression(_) => Precedence::Compare,
        Expression::UnaryExpression(_)
        | Expression::AwaitExpression(_)
        | Expression::TSTypeAssertion(_) => Precedence::Prefix,
        Expression::UpdateExpression(_) => Precedence::Postfix,
        Expression::ChainExpression(_) => Precedence::New,
        Expression::CallExpression(_) | Expression::NewExpression(_) => Precedence::Call,
        _ => Precedence::Member,
    }
}
