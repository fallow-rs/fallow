//! Details of the syntax that has no token of its own, such as `?.`, `!`, JSX
//! text and class member modifiers (issue #7389).
//!
//! The visitor adds each detail to a neighbor token, so the token count and
//! the token spans do not change.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_syntax::precedence::{GetPrecedence, Precedence};

use fallow_extract::JsText as _;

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

    /// The end of a node that [`Self::mark_node`] opens. The end mark tells
    /// `{ a: { b }, c }` from `{ a: { b, c } }`. A count of the members at the
    /// start would also do that, but it would split copies that end before a
    /// member that only one of them has.
    pub(super) fn mark_node_end(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::JSXFragment(_) => self.mark_after("</>"),
            AstKind::ParenthesizedExpression(it) if is_sequence(it) => self.mark_after(")"),
            AstKind::ObjectPattern(_) | AstKind::ObjectAssignmentTarget(_) => self.mark_after("}"),
            AstKind::ArrayPattern(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::TSTupleType(_) => self.mark_after("]"),
            AstKind::TSUnionType(it) if it.types.len() > 1 => self.mark_after("|"),
            AstKind::TSIntersectionType(it) if it.types.len() > 1 => self.mark_after("&"),
            _ => {}
        }
    }

    /// The holes of an array: `[, a]` is not `[a]`.
    fn mark_holes(&mut self, is_hole: impl Iterator<Item = bool>) {
        let elements: String = is_hole.map(|hole| if hole { ',' } else { 'x' }).collect();
        if elements.contains(',') {
            self.mark_before(&elements);
        }
    }

    /// Details of a node whose syntax has no token.
    pub(super) fn mark_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::JSXText(it) => {
                let text = rendered_text(it.value.as_str());
                if !text.is_empty() {
                    self.tokens.extend_text_detail_after(&text);
                }
            }
            AstKind::JSXElement(it) => {
                self.mark_flags_before(&[(it.closing_element.is_none(), "/>")]);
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
            AstKind::ImportExpression(it) => {
                self.mark_before(it.phase.map_or("import()", ImportPhase::as_str));
            }
            AstKind::YieldExpression(it) if it.delegate => self.mark_after("*"),
            AstKind::Function(it) => self.mark_flags_after(&[
                (it.generator, "*"),
                (it.declare && !self.stripping_declarations(), "declare"),
            ]),
            AstKind::ArrayExpression(it) => {
                let holes = it.elements.iter().map(ArrayExpressionElement::is_elision);
                self.mark_holes(holes);
            }
            AstKind::ObjectProperty(it) => self.mark_flags_before(&[(it.key.is_computed(), "[]")]),
            AstKind::ObjectMethodProperty(it) => self.mark_flags_before(&[
                (it.kind == ObjectMethodKind::Get, "get"),
                (it.kind == ObjectMethodKind::Set, "set"),
                (it.kind == ObjectMethodKind::Method, "method"),
                (it.key.is_computed(), "[]"),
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
                self.mark_before("[");
                self.mark_holes(it.elements.iter().map(ArrayPatternElement::is_elision));
            }
            AstKind::ArrayAssignmentTarget(it) => {
                self.mark_before("[");
                self.mark_holes(
                    it.elements
                        .iter()
                        .map(ArrayAssignmentTargetElement::is_elision),
                );
            }
            AstKind::ObjectPattern(_) | AstKind::ObjectAssignmentTarget(_) => {
                self.mark_before("{");
            }
            AstKind::AssignmentPattern(_) | AstKind::AssignmentTargetWithDefault(_) => {
                self.mark_before("=");
            }
            AstKind::AssignmentTargetPropertyIdentifier(it) => {
                self.mark_flags_before(&[(it.init.is_some(), "=")]);
            }
            AstKind::AssignmentTargetPropertyProperty(it) => {
                self.mark_flags_before(&[(it.name.is_computed(), "[]")]);
            }
            AstKind::BindingProperty(it) => self.mark_flags_before(&[(it.key.is_computed(), "[]")]),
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
                    (it.key.is_computed(), "[]"),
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
                &[(it.r#static, "static"), (it.key.is_computed(), "[]")],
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
                    (it.key.is_computed(), "[]"),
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
            AstKind::TSTupleType(_) => self.mark_after("[T"),
            AstKind::TSUnionType(it) if it.types.len() > 1 => self.mark_after("| T"),
            AstKind::TSIntersectionType(it) if it.types.len() > 1 => self.mark_after("& T"),
            AstKind::TSTypeLiteral(_) => self.mark_after("type {"),
            AstKind::TSOptionalType(_) => self.mark_after("T?"),
            AstKind::TSRestType(_) => self.mark_after("...T"),
            AstKind::TSNamedTupleMember(it) if it.optional => self.mark_after("name?"),
            AstKind::TSTypeOperator(it) => self.mark_after(it.operator.to_str()),
            AstKind::TSTypeQuery(_) => self.mark_after("typeof T"),
            AstKind::TSIndexedAccessType(_) => self.mark_after("T[K]"),
            AstKind::TSQualifiedName(_) => self.mark_after("T.name"),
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
                "mapped readonly {} optional {} as {}",
                modifier_sign(it.readonly),
                modifier_sign(it.optional),
                it.name_type.is_some()
            )),
            AstKind::TSTemplateLiteralType(it) => {
                self.tokens
                    .push_detail_after(DetailKind::Text, &template_text(&it.quasis));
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
                (it.key.is_computed(), "[]"),
            ]),
            AstKind::TSMethodSignature(it) => self.mark_flags_before(&[
                (it.kind == TSMethodSignatureKind::Get, "get"),
                (it.kind == TSMethodSignatureKind::Set, "set"),
                (it.optional, "?"),
                (it.key.is_computed(), "[]"),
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
            AstKind::TSExportAssignment(_) => self.mark_before("export ="),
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

    /// The value before a type operator: `as`, `satisfies` or `!`. Stripped
    /// types group nothing.
    pub(super) fn visit_type_operand(&mut self, expr: &Expression<'a>, parent: Precedence) {
        if self.stripping_declarations() {
            self.visit_expression(expr);
        } else {
            self.visit_operand(expr, parent, Operand::Loose);
        }
    }

    /// `if (a); b()` does not run `b` in the branch, and `if (a) b()` does.
    pub(super) fn mark_empty_body(&mut self, body: &Statement<'a>) {
        self.mark_flags_after(&[(matches!(body, Statement::EmptyStatement(_)), "empty body")]);
    }

    pub(super) fn mark_module(&mut self, declare: bool) {
        self.mark_before(if declare { "declare module" } else { "module" });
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

/// The text that JSX renders, with one space for a run of spaces. A line break
/// and the spaces around it are layout. Another space at the start or the end
/// is part of the text: `a <b />` is not `a<b />`.
fn rendered_text(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut lines = value.split('\n').enumerate().peekable();
    while let Some((index, mut line)) = lines.next() {
        if index > 0 {
            line = line.trim_ascii_start();
        }
        if lines.peek().is_some() {
            line = line.trim_ascii_end();
        }
        if line.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        for char in line.chars() {
            if !char.is_ascii_whitespace() {
                text.push(char);
            } else if !text.ends_with(' ') {
                text.push(' ');
            }
        }
    }
    text
}

/// `+readonly` is `readonly`, and `+?` is `?`.
const fn modifier_sign(modifier: Option<TSMappedTypeModifierOperator>) -> &'static str {
    match modifier {
        None => "",
        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => "+",
        Some(TSMappedTypeModifierOperator::Minus) => "-",
    }
}

/// The text of a template with `${}` for each value. The cooked value matches
/// the value of a string literal, so escapes compare the same way. A quasi with
/// an invalid escape has no cooked value and uses the raw text.
pub(super) fn template_text(quasis: &[TemplateElement<'_>]) -> String {
    let mut text = String::new();
    for (index, quasi) in quasis.iter().enumerate() {
        if index > 0 {
            text.push_str("${}");
        }
        match &quasi.value.cooked {
            Some(cooked) => text.push_str(&cooked.text()),
            None => text.push_str(quasi.value.raw.as_str()),
        }
    }
    text
}

/// Whether the parentheses hold a comma expression. `f((a, b))` has one
/// argument and `f(a, b)` has two.
const fn is_sequence(it: &ParenthesizedExpression<'_>) -> bool {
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
        Expression::CallExpression(_) => Precedence::Call,
        _ => Precedence::Member,
    }
}
