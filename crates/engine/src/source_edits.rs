//! The byte spans of the top-level export statements of a file, and the
//! edits that remove their `export` keyword.
//!
//! `fallow fix`, the language server and the CI review comments change
//! source text. A line rule cannot tell which `export` keyword of a line
//! belongs to a name, which names one keyword exports, or where a
//! declaration ends. This module parses the file and answers these
//! questions from the syntax tree. A file that does not parse gets no
//! index, and so no edit.

use fallow_extract::sfc::SfcScriptFlags;
use std::path::Path;

use oxc_ast::ast::{
    BinaryOperator, CallExpression, ClassBody, ComputedMemberExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, IdentifierReference, Program, Statement,
    StaticMemberExpression, TSEnumBody, TSEnumDeclaration, TSEnumMemberName,
    TSExternalModuleDeclaration, TSGlobalDeclaration, TSNamespaceDeclaration, UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, SourceType};
use rustc_hash::FxHashSet;

/// One replacement of a byte range of the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanEdit {
    /// The byte offset of the first replaced byte.
    pub start: u32,
    /// The byte offset after the last replaced byte.
    pub end: u32,
    /// The new text. Empty for a deletion.
    pub replacement: String,
}

/// Why the index gives no statement for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRefusal {
    /// No export statement on the line binds the name.
    NameNotFound,
    /// More than one export statement matches, and the column selects none.
    Ambiguous,
    /// The removal of an enum member changes the value of a kept member, and
    /// the index does not know the old value, so it cannot keep it.
    UnknownValue,
    /// The removal of an enum member drops an initializer that can run code
    /// outside the enum.
    SideEffect,
}

/// The form of one export statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportStatementKind {
    /// `export const`, `export let`, `export var`.
    Variable,
    /// `export enum`, `export const enum`, `export declare enum`.
    Enum,
    /// Each other `export <declaration>`.
    Declaration,
    /// `export default function name` or `export default class Name`.
    NamedDefault,
    /// Each other `export default`: no name, an interface, or an expression.
    OtherDefault,
}

/// A declaration form that TypeScript merges with other declarations of the
/// same name. All declarations of one merge must be exported, or none
/// (TS2383 for function overloads, TS2395 for each other merge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MergeKind {
    /// A function declaration or an overload signature.
    Function,
    /// A class declaration.
    Class,
    /// A namespace or module declaration with a name.
    Namespace,
    /// An interface declaration.
    Interface,
    /// An enum declaration.
    Enum,
}

impl MergeKind {
    /// The merge kind of `declaration`, or `None` for a form that TypeScript
    /// does not merge under the export rule, such as a variable or a type
    /// alias.
    #[must_use]
    pub(crate) fn of(declaration: &Declaration<'_>) -> Option<Self> {
        match declaration {
            Declaration::FunctionDeclaration(_) => Some(Self::Function),
            Declaration::ClassDeclaration(_) => Some(Self::Class),
            Declaration::TSNamespaceDeclaration(_) => Some(Self::Namespace),
            Declaration::TSInterfaceDeclaration(_) => Some(Self::Interface),
            Declaration::TSEnumDeclaration(_) => Some(Self::Enum),
            _ => None,
        }
    }

    /// True when TypeScript merges a declaration of `self` with one of
    /// `other`, so that both must have the same export. A value and a type
    /// of one name, such as `const Foo` and `type Foo`, do not merge.
    #[must_use]
    pub(crate) fn merges_with(self, other: Self) -> bool {
        use MergeKind::{Class, Enum, Function, Interface, Namespace};
        matches!(
            (self, other),
            (Function | Namespace, Function)
                | (Function | Class | Namespace | Enum, Namespace)
                | (Namespace | Interface, Class)
                | (Class | Interface, Interface)
                | (Namespace | Enum, Enum)
        )
    }
}

/// One top-level `export <declaration>` or `export default` statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportStatement {
    /// The byte offset of the `export` keyword.
    pub start: u32,
    /// The byte offset after the end of the statement.
    pub end: u32,
    /// The form of the statement.
    pub kind: ExportStatementKind,
    /// Each name that the statement exports, in source order. A default
    /// export has the one name `default`.
    pub names: Vec<String>,
    /// The merge kind of the declaration, or `None` when TypeScript does not
    /// merge it with other declarations of the name.
    pub merge: Option<MergeKind>,
    /// The end of the text that the removal of the export deletes, or `None`
    /// when the statement has no safe removal.
    keyword_end: Option<u32>,
}

impl ExportStatement {
    /// The edit that removes the export and keeps the declaration.
    #[must_use]
    pub(crate) fn keyword_edit(&self) -> Option<SpanEdit> {
        self.keyword_end.map(|end| SpanEdit {
            start: self.start,
            end,
            replacement: String::new(),
        })
    }
}

/// One class element or enum member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberSpan {
    /// The byte offset of the first byte of the member.
    pub start: u32,
    /// The byte offset after the last byte of the member.
    pub end: u32,
    /// True for a class element whose static key another element of the same
    /// class also has, such as an overload signature, its implementation, or
    /// one half of a getter and setter pair. Always false for an enum member.
    pub shares_its_key: bool,
}

/// One enum declaration with the spans of its members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnumSpans {
    /// The name of the enum.
    pub name: String,
    /// The byte offset after the `{` of the body.
    pub body_start: u32,
    /// The byte offset of the `}` of the body.
    pub body_end: u32,
    /// The name and the span of each member, in source order. A member with
    /// a computed template name has no entry, and `complete` is then false.
    pub members: Vec<(String, MemberSpan)>,
    /// True when `members` has an entry for each member of the enum.
    pub complete: bool,
    /// The bytes of the whole declaration.
    declaration: (u32, u32),
    /// The value of each entry of `members`, in the same order.
    values: Vec<MemberValue>,
}

impl EnumSpans {
    /// True when every member of the enum is accounted for and none of its
    /// initializers can run code outside the enum.
    #[must_use]
    pub(crate) fn has_pure_initializers(&self) -> bool {
        self.complete && self.values.iter().all(|value| value.pure)
    }

    /// Subset of `requested` member names that are safe to remove together:
    /// every returned member has a pure initializer, and no member remaining in
    /// `self` references a returned member in its initializer.
    #[must_use]
    pub(crate) fn removable_members<'a>(&self, requested: &[&'a str]) -> Vec<&'a str> {
        if !self.complete {
            return Vec::new();
        }
        let mut removable: FxHashSet<&str> = requested
            .iter()
            .copied()
            .filter(|&name| {
                let mut matched = false;
                for ((member, _), value) in self.members.iter().zip(&self.values) {
                    if member == name {
                        if !value.pure {
                            return false;
                        }
                        matched = true;
                    }
                }
                matched
            })
            .collect();
        loop {
            let mut changed = false;
            for ((member, _), value) in self.members.iter().zip(&self.values) {
                if removable.contains(member.as_str()) {
                    continue;
                }
                if value.opaque_deps {
                    return Vec::new();
                }
                for dep in &value.deps {
                    if removable.remove(dep.as_str()) {
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        requested
            .iter()
            .copied()
            .filter(|name| removable.contains(*name))
            .collect()
    }
}

/// The value of one enum member, as far as the syntax tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MemberValue {
    /// True when the member has an initializer.
    initialized: bool,
    /// True when evaluating the member cannot run code outside the enum.
    pure: bool,
    /// The integer value of the member, or `None` when the syntax does not
    /// give it: a computed or string initializer, a member that counts on
    /// from such a member, or a member of a `declare enum`.
    number: Option<i64>,
    /// Names of members of the same enum referenced inside the initializer.
    deps: Vec<String>,
    /// True when the initializer passes or indexes the enum object in a form
    /// whose accessed member names cannot be enumerated statically.
    opaque_deps: bool,
}

fn enum_member_name(id: &TSEnumMemberName<'_>) -> Option<String> {
    match id {
        TSEnumMemberName::Identifier(ident) => Some(ident.name.to_string()),
        TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => Some(
            name.value
                .as_str()
                .map_or_else(|| name.value.display().to_string(), str::to_owned),
        ),
        TSEnumMemberName::ComputedTemplateString(_) => None,
    }
}

fn unwrap_transparent<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expr = match expr {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            other => return other,
        };
    }
}

/// True when `initializer` is built only from primitive literals, earlier
/// pure members of `enum_name`, TypeScript type assertions, and arithmetic or
/// bitwise operators that cannot invoke user code or throw.
fn is_pure_enum_initializer(
    initializer: &Expression<'_>,
    enum_name: &str,
    pure_members: &[String],
) -> bool {
    match unwrap_transparent(initializer) {
        Expression::NumericLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::TemplateLiteral(template) => template
            .expressions
            .iter()
            .all(|expr| is_pure_enum_initializer(expr, enum_name, pure_members)),
        Expression::Identifier(ident) => pure_members
            .iter()
            .any(|known| known == ident.name.as_str()),
        Expression::StaticMemberExpression(member) if !member.optional => {
            matches!(unwrap_transparent(&member.object), Expression::Identifier(obj) if obj.name == enum_name)
                && pure_members
                    .iter()
                    .any(|known| known == member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) if !member.optional => {
            matches!(
                (unwrap_transparent(&member.object), unwrap_transparent(&member.expression)),
                (Expression::Identifier(obj), Expression::StringLiteral(prop))
                    if obj.name == enum_name
                        && prop
                            .value
                            .as_str()
                            .is_some_and(|key| pure_members.iter().any(|known| known == key))
            )
        }
        Expression::UnaryExpression(unary) => {
            matches!(
                unary.operator,
                UnaryOperator::UnaryNegation
                    | UnaryOperator::UnaryPlus
                    | UnaryOperator::BitwiseNot
                    | UnaryOperator::LogicalNot
                    | UnaryOperator::Void
            ) && is_pure_enum_initializer(&unary.argument, enum_name, pure_members)
        }
        Expression::BinaryExpression(binary) => {
            matches!(
                binary.operator,
                BinaryOperator::Addition
                    | BinaryOperator::Subtraction
                    | BinaryOperator::Multiplication
                    | BinaryOperator::Division
                    | BinaryOperator::Remainder
                    | BinaryOperator::Exponential
                    | BinaryOperator::ShiftLeft
                    | BinaryOperator::ShiftRight
                    | BinaryOperator::ShiftRightZeroFill
                    | BinaryOperator::BitwiseOR
                    | BinaryOperator::BitwiseAnd
                    | BinaryOperator::BitwiseXOR
            ) && is_pure_enum_initializer(&binary.left, enum_name, pure_members)
                && is_pure_enum_initializer(&binary.right, enum_name, pure_members)
        }
        _ => false,
    }
}

/// The largest integer that a JavaScript number holds exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The integer value of an enum initializer that is a number literal, with an
/// optional sign.
fn literal_integer(initializer: &Expression<'_>) -> Option<i64> {
    let value = match initializer {
        Expression::NumericLiteral(literal) => literal.value,
        Expression::UnaryExpression(unary) => {
            let Expression::NumericLiteral(literal) = &unary.argument else {
                return None;
            };
            match unary.operator {
                UnaryOperator::UnaryNegation => -literal.value,
                UnaryOperator::UnaryPlus => literal.value,
                _ => return None,
            }
        }
        _ => return None,
    };
    if value.fract() != 0.0 || value.abs() > MAX_SAFE_INTEGER {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the value is an integer inside the safe integer range"
    )]
    Some(value as i64)
}

/// The value of each member of `declaration`, in source order. A member
/// without an initializer counts on from the member before it, and the first
/// member is 0. The members of an ambient enum without `const` have no known
/// value without an initializer, because TypeScript treats them as computed.
/// An enum is ambient when it has `declare`, when it is inside a `declare`
/// module, namespace or global block, or when it is in a declaration file
/// (`in_ambient_context`).
struct EnumMemberDepCollector<'c> {
    enum_name: &'c str,
    declared: &'c FxHashSet<String>,
    deps: Vec<String>,
    opaque: bool,
}

impl EnumMemberDepCollector<'_> {
    fn record(&mut self, candidate: &str) {
        if self.declared.contains(candidate) && !self.deps.iter().any(|dep| dep == candidate) {
            self.deps.push(candidate.to_owned());
        }
    }

    fn record_member_key(&mut self, key: &str) {
        if key.parse::<f64>().is_err() && self.declared.contains(key) {
            self.record(key);
        } else {
            self.opaque = true;
        }
    }
}

impl<'a> Visit<'a> for EnumMemberDepCollector<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if it.name == self.enum_name {
            self.opaque = true;
        }
        self.record(it.name.as_str());
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let enum_method_receiver = match unwrap_transparent(&it.callee) {
            Expression::StaticMemberExpression(member) => Some(unwrap_transparent(&member.object)),
            Expression::ComputedMemberExpression(member) => {
                Some(unwrap_transparent(&member.object))
            }
            _ => None,
        };
        if matches!(
            enum_method_receiver,
            Some(Expression::Identifier(obj)) if obj.name == self.enum_name
        ) {
            self.opaque = true;
        }
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if matches!(
            unwrap_transparent(&it.object),
            Expression::Identifier(obj) if obj.name == self.enum_name
        ) {
            self.record_member_key(it.property.name.as_str());
            return;
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if matches!(
            unwrap_transparent(&it.object),
            Expression::Identifier(obj) if obj.name == self.enum_name
        ) {
            match unwrap_transparent(&it.expression) {
                Expression::StringLiteral(prop) if prop.value.as_str().is_some() => {
                    if let Some(key) = prop.value.as_str() {
                        self.record_member_key(key);
                    }
                    return;
                }
                Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
                    if let Some(quasi) = tpl.quasis.first()
                        && let Some(cooked) = &quasi.value.cooked
                        && let Some(key) = cooked.as_str()
                    {
                        self.record_member_key(key);
                        return;
                    }
                    self.opaque = true;
                }
                _ => {
                    self.opaque = true;
                }
            }
            self.visit_expression(&it.expression);
            return;
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, it);
    }
}

fn member_values(
    declaration: &TSEnumDeclaration<'_>,
    in_ambient_context: bool,
) -> Vec<MemberValue> {
    let ambient_decl = declaration.declare || in_ambient_context;
    let ambient = ambient_decl && !declaration.r#const;
    let enum_name = declaration.id.name.as_str();
    let declared_names: FxHashSet<String> = declaration
        .body
        .members
        .iter()
        .filter_map(|member| enum_member_name(&member.id))
        .collect();
    let mut previous: Option<Option<i64>> = None;
    let mut previous_pure = true;
    let mut seen_impure = false;
    let mut pure_members: Vec<String> = Vec::new();
    let mut values = Vec::with_capacity(declaration.body.members.len());
    for member in &declaration.body.members {
        let name = enum_member_name(&member.id);
        let (deps, opaque_deps) = member
            .initializer
            .as_ref()
            .map(|initializer| {
                let mut collector = EnumMemberDepCollector {
                    enum_name,
                    declared: &declared_names,
                    deps: Vec::new(),
                    opaque: false,
                };
                collector.visit_expression(initializer);
                (collector.deps, collector.opaque)
            })
            .unwrap_or_default();
        let number = match &member.initializer {
            Some(initializer) => literal_integer(initializer),
            None if ambient => None,
            None => match previous {
                None => Some(0),
                Some(before) => before.and_then(|value| value.checked_add(1)),
            },
        };
        let pure = if ambient_decl {
            true
        } else if seen_impure || name.is_none() {
            false
        } else {
            match &member.initializer {
                Some(initializer) => {
                    is_pure_enum_initializer(initializer, enum_name, &pure_members)
                }
                None => previous_pure,
            }
        };
        if !pure {
            seen_impure = true;
        }
        if let Some(name) = name
            && pure
            && !pure_members.contains(&name)
        {
            pure_members.push(name);
        }
        previous = Some(number);
        previous_pure = pure;
        values.push(MemberValue {
            initialized: member.initializer.is_some(),
            pure,
            number,
            deps,
            opaque_deps,
        });
    }
    values
}

/// The export statements and the class and enum members of one file text.
pub struct SourceEditIndex {
    statements: Vec<ExportStatement>,
    members: Vec<MemberSpan>,
    enums: Vec<EnumSpans>,
    source: String,
    line_starts: Vec<u32>,
}

impl SourceEditIndex {
    /// Parse `source`, the text of the file at `path`.
    ///
    /// A JavaScript or TypeScript file is parsed as a whole. A Vue or Svelte
    /// file is parsed per inline `<script>` block and an Astro file per
    /// frontmatter block. Each offset is an offset into `source`.
    ///
    /// Returns `None` for a file type that the engine does not parse here,
    /// or when a block does not parse without an error.
    #[must_use]
    pub fn parse(path: &Path, source: &str) -> Option<Self> {
        let Parsed {
            statements,
            members,
            enums,
        } = parse_file(path, source)?;
        let line_starts = std::iter::once(0)
            .chain(
                source
                    .match_indices('\n')
                    .map(|(offset, _)| u32::try_from(offset + 1).unwrap_or(u32::MAX)),
            )
            .collect();
        Some(Self {
            statements,
            members,
            enums,
            source: source.to_owned(),
            line_starts,
        })
    }

    /// The statement that exports `name` on the 1-based `line`.
    ///
    /// `col` is the 0-based byte column of the name. It decides only between
    /// two statements on one line that both export `name`.
    ///
    /// # Errors
    ///
    /// [`EditRefusal::NameNotFound`] when no statement of the line exports
    /// `name`, and [`EditRefusal::Ambiguous`] when the column does not select
    /// one of several such statements.
    pub(crate) fn export_statement(
        &self,
        name: &str,
        line: u32,
        col: u32,
    ) -> Result<&ExportStatement, EditRefusal> {
        let line_idx = line.saturating_sub(1) as usize;
        let candidates: Vec<&ExportStatement> = self
            .statements
            .iter()
            .filter(|statement| {
                let (first, last) = self.line_range(statement.start, statement.end);
                (first..=last).contains(&line_idx)
                    && statement.names.iter().any(|bound| bound == name)
            })
            .collect();
        match candidates.as_slice() {
            [] => Err(EditRefusal::NameNotFound),
            [only] => Ok(only),
            _ => {
                let offset = self
                    .line_starts
                    .get(line_idx)
                    .map(|start| start.saturating_add(col));
                let mut containing = candidates.iter().filter(|statement| {
                    offset.is_some_and(|offset| statement.start <= offset && offset < statement.end)
                });
                match (containing.next(), containing.next()) {
                    (Some(statement), None) => Ok(statement),
                    _ => Err(EditRefusal::Ambiguous),
                }
            }
        }
    }

    /// Each export statement of the file, in source order.
    #[must_use]
    pub(crate) fn statements(&self) -> &[ExportStatement] {
        &self.statements
    }

    /// The statements whose `export` keyword is on the 1-based `line`.
    pub(crate) fn export_statements_on_line(
        &self,
        line: u32,
    ) -> impl Iterator<Item = &ExportStatement> {
        let line_idx = line.saturating_sub(1) as usize;
        self.statements
            .iter()
            .filter(move |statement| self.line_of(statement.start) == line_idx)
    }

    /// The class elements and enum members whose first byte is on the
    /// 1-based `line`, at each depth of the file.
    pub(crate) fn members_on_line(&self, line: u32) -> impl Iterator<Item = &MemberSpan> {
        let line_idx = line.saturating_sub(1) as usize;
        self.members
            .iter()
            .filter(move |member| self.line_of(member.start) == line_idx)
    }

    /// The enum declarations named `name`, at each depth.
    pub(crate) fn enums_named<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s EnumSpans> {
        self.enums
            .iter()
            .filter(move |enumeration| enumeration.name == name)
    }

    /// The edits that remove `members` from the enum `name`. The 1-based
    /// `line` of one member selects the enum when more than one has the name.
    ///
    /// A member that owns its lines is deleted with its lines, also an
    /// initializer over several lines. A member that shares a line with
    /// another member is deleted with one separating comma, and each other
    /// byte of the enum stays as it is. A kept member without an initializer
    /// that follows a removed member gets an initializer with its old value,
    /// as in `Medium = 1`, so each kept member keeps its value.
    ///
    /// # Errors
    ///
    /// [`EditRefusal::NameNotFound`] when no complete enum of the name has
    /// each member, [`EditRefusal::Ambiguous`] when `line` does not select
    /// one enum, or when two edits overlap, [`EditRefusal::UnknownValue`]
    /// when a kept member needs an initializer and its old value is not a
    /// known integer, and [`EditRefusal::SideEffect`] when a removed member
    /// has an initializer that can run code outside the enum.
    pub(crate) fn remove_enum_members(
        &self,
        name: &str,
        members: &[&str],
        line: u32,
    ) -> Result<Vec<SpanEdit>, EditRefusal> {
        let enumeration = self.select_enum(name, members, line)?;
        let removed: Vec<bool> = enumeration
            .members
            .iter()
            .map(|(member, _)| members.contains(&member.as_str()))
            .collect();
        let pins = self.value_pins(enumeration, &removed)?;
        if removed
            .iter()
            .zip(&enumeration.values)
            .any(|(&gone, value)| {
                (gone && !value.pure)
                    || (!gone
                        && (value.opaque_deps
                            || value.deps.iter().any(|dep| members.contains(&dep.as_str()))))
            })
        {
            return Err(EditRefusal::SideEffect);
        }
        let mut edits = Vec::new();
        let mut packed = Vec::new();
        for (position, (_, span)) in enumeration.members.iter().enumerate() {
            if !removed[position] {
                continue;
            }
            match self.owned_lines(*span) {
                Some((start, end)) => edits.push(deletion(start, end)),
                None => packed.push(position),
            }
        }
        if !packed.is_empty() && removed.iter().all(|&gone| gone) {
            let body = deletion(enumeration.body_start, enumeration.body_end);
            if self.deletes_a_comment(enumeration, &removed, &body) {
                return Err(EditRefusal::Ambiguous);
            }
            return Ok(vec![body]);
        }
        for run in neighbour_runs(&packed) {
            let edit = packed_run_edit(enumeration, &removed, run);
            if self.deletes_a_comment(enumeration, &removed, &edit) {
                return Err(EditRefusal::Ambiguous);
            }
            edits.push(edit);
        }
        edits.extend(pins);
        edits.sort_by_key(|edit| edit.start);
        if edits.windows(2).any(|pair| pair[1].start < pair[0].end) {
            return Err(EditRefusal::Ambiguous);
        }
        Ok(edits)
    }

    /// The edits that give each kept member, whose value counts on from a
    /// removed member, an initializer with its old value. The member keeps
    /// its value after the removal, and each member after it too.
    ///
    /// # Errors
    ///
    /// [`EditRefusal::UnknownValue`] when such a member has no known value.
    fn value_pins(
        &self,
        enumeration: &EnumSpans,
        removed: &[bool],
    ) -> Result<Vec<SpanEdit>, EditRefusal> {
        let mut pins = Vec::new();
        for (position, (_, span)) in enumeration.members.iter().enumerate() {
            let shifts = position > 0
                && removed[position - 1]
                && !removed[position]
                && !enumeration.values[position].initialized;
            if !shifts {
                continue;
            }
            let value = enumeration.values[position]
                .number
                .ok_or(EditRefusal::UnknownValue)?;
            let key = self
                .source
                .get(span.start as usize..span.end as usize)
                .ok_or(EditRefusal::UnknownValue)?;
            pins.push(SpanEdit {
                start: span.start,
                end: span.end,
                replacement: format!("{key} = {value}"),
            });
        }
        Ok(pins)
    }

    /// True when `edit` deletes a comment that lies between members. The
    /// text of a removed member, such as a string with `//` in it, does not
    /// count.
    fn deletes_a_comment(
        &self,
        enumeration: &EnumSpans,
        removed: &[bool],
        edit: &SpanEdit,
    ) -> bool {
        let mut cursor = edit.start;
        let mut gaps = Vec::new();
        for (position, (_, span)) in enumeration.members.iter().enumerate() {
            if !removed[position] || span.end <= edit.start || span.start >= edit.end {
                continue;
            }
            gaps.push((cursor, span.start.max(cursor)));
            cursor = span.end;
        }
        gaps.push((cursor, edit.end));
        gaps.iter().any(|&(start, end)| {
            self.source
                .get(start as usize..end.max(start) as usize)
                .is_some_and(|gap| gap.contains("//") || gap.contains("/*"))
        })
    }

    /// The enum named `name` whose declaration covers the 1-based `line`,
    /// when exactly one does.
    #[must_use]
    pub(crate) fn enum_on_line(&self, name: &str, line: u32) -> Option<&EnumSpans> {
        let line_idx = line.saturating_sub(1) as usize;
        let mut covering = self.enums.iter().filter(|enumeration| {
            let (start, end) = enumeration.declaration;
            let (first, last) = self.line_range(start, end);
            enumeration.name == name && (first..=last).contains(&line_idx)
        });
        match (covering.next(), covering.next()) {
            (Some(enumeration), None) => Some(enumeration),
            _ => None,
        }
    }

    fn select_enum(
        &self,
        name: &str,
        members: &[&str],
        line: u32,
    ) -> Result<&EnumSpans, EditRefusal> {
        let candidates: Vec<&EnumSpans> = self
            .enums
            .iter()
            .filter(|enumeration| enumeration.name == name)
            .filter(|enumeration| {
                members
                    .iter()
                    .all(|member| enumeration.members.iter().any(|(known, _)| known == member))
            })
            .collect();
        let enumeration = match candidates.as_slice() {
            [] => return Err(EditRefusal::NameNotFound),
            [only] => *only,
            _ => self
                .enum_on_line(name, line)
                .filter(|selected| {
                    candidates
                        .iter()
                        .any(|candidate| std::ptr::eq(*candidate, *selected))
                })
                .ok_or(EditRefusal::Ambiguous)?,
        };
        if enumeration.complete {
            Ok(enumeration)
        } else {
            Err(EditRefusal::NameNotFound)
        }
    }

    /// The bytes from the start of the first line of `span` to the start of
    /// the line after its last line, when the member and one comma after it
    /// are the only text of these lines, apart from a `//` comment.
    fn owned_lines(&self, span: MemberSpan) -> Option<(u32, u32)> {
        let after = self.source.get(span.end as usize..)?;
        let end = if after.starts_with(',') {
            span.end + 1
        } else {
            span.end
        };
        let (first, last) = self.line_range(span.start, end);
        let before = self
            .source
            .get(self.line_starts[first] as usize..span.start as usize)?;
        let rest_of_line = self.source[end as usize..]
            .split('\n')
            .next()
            .unwrap_or("")
            .trim();
        if !before.trim().is_empty() || !(rest_of_line.is_empty() || rest_of_line.starts_with("//"))
        {
            return None;
        }
        let start = self.line_starts[first];
        let end = self
            .line_starts
            .get(last + 1)
            .copied()
            .unwrap_or_else(|| u32::try_from(self.source.len()).unwrap_or(u32::MAX));
        Some((start, end))
    }

    /// The statement whose `export` keyword is at byte `start`.
    #[must_use]
    pub(crate) fn statement_at(&self, start: u32) -> Option<&ExportStatement> {
        self.statements
            .iter()
            .find(|statement| statement.start == start)
    }

    /// The 0-based first and last line of the bytes `start..end`.
    #[must_use]
    pub(crate) fn line_range(&self, start: u32, end: u32) -> (usize, usize) {
        (
            self.line_of(start),
            self.line_of(end.saturating_sub(1).max(start)),
        )
    }

    fn line_of(&self, offset: u32) -> usize {
        self.line_starts
            .partition_point(|line_start| *line_start <= offset)
            .saturating_sub(1)
    }

    /// True when no other text shares the lines of `start..end`: only white
    /// space is before `start` on its line, and only white space and `;`
    /// are after `end` on its line.
    #[must_use]
    pub(crate) fn owns_its_lines(&self, start: u32, end: u32) -> bool {
        let (first, _) = self.line_range(start, end);
        let line_start = self.line_starts[first] as usize;
        let Some(before) = self.source.get(line_start..start as usize) else {
            return false;
        };
        let Some(after) = self.source.get(end as usize..) else {
            return false;
        };
        let after = after.split('\n').next().unwrap_or("");
        before.trim().is_empty() && after.trim().trim_start_matches(';').trim().is_empty()
    }
}

/// The statements and members of a file or of its script blocks.
#[derive(Default)]
struct Parsed {
    statements: Vec<ExportStatement>,
    members: Vec<MemberSpan>,
    enums: Vec<EnumSpans>,
}

/// One script text of a file: the whole file, an inline `<script>` block of
/// a Vue or Svelte file, or the frontmatter block of an Astro file.
pub(crate) struct ScriptBlock<'s> {
    /// The script text.
    pub(crate) text: std::borrow::Cow<'s, str>,
    /// The dialect of the script text.
    pub(crate) source_type: SourceType,
    /// The byte offset of the script text in the file.
    pub(crate) offset: u32,
}

/// The script blocks of the file at `path`, or `None` for a file type that
/// the engine does not parse here.
pub(crate) fn script_blocks<'s>(path: &Path, source: &'s str) -> Option<Vec<ScriptBlock<'s>>> {
    let owned = |script: &fallow_extract::sfc::SfcScript| {
        let source_type = match (
            script.flags.contains(SfcScriptFlags::IS_TYPESCRIPT),
            script.flags.contains(SfcScriptFlags::IS_JSX),
        ) {
            (true, true) => SourceType::tsx(),
            (true, false) => SourceType::ts(),
            (false, true) => SourceType::jsx(),
            (false, false) => SourceType::mjs(),
        };
        Some(ScriptBlock {
            text: std::borrow::Cow::Owned(script.body.clone()),
            source_type,
            offset: u32::try_from(script.byte_offset).ok()?,
        })
    };
    if fallow_extract::is_sfc_file(path) {
        let scripts = fallow_extract::extract_sfc_scripts(source);
        return scripts
            .iter()
            .filter(|script| script.src.is_none())
            .map(owned)
            .collect();
    }
    if path
        .extension()
        .is_some_and(|extension| extension == "astro")
    {
        let frontmatter = fallow_extract::astro::extract_astro_frontmatter(source);
        return frontmatter.iter().map(owned).collect();
    }
    let source_type = SourceType::from_path(path).ok()?;
    Some(vec![ScriptBlock {
        text: std::borrow::Cow::Borrowed(source),
        source_type,
        offset: 0,
    }])
}

fn parse_file(path: &Path, source: &str) -> Option<Parsed> {
    let mut parsed = Parsed::default();
    for block in script_blocks(path, source)? {
        let block = parse_block(source, &block.text, block.source_type, block.offset)?;
        parsed.statements.extend(block.statements);
        parsed.members.extend(block.members);
        parsed.enums.extend(block.enums);
    }
    Some(parsed)
}

/// Parse one block of script text that starts at byte `offset` of `file`.
fn parse_block(file: &str, source: &str, source_type: SourceType, offset: u32) -> Option<Parsed> {
    fallow_extract::parse_bounded(source, || {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        let mut members = MemberCollector {
            offset,
            members: Vec::new(),
            enums: Vec::new(),
            ambient_depth: usize::from(source_type.is_typescript_definition()),
        };
        members.visit_program(&parsed.program);
        Some(Parsed {
            statements: collect(&parsed.program, file, offset),
            members: members.members,
            enums: members.enums,
        })
    })
    .flatten()
}

/// Collects the span of each class element and each enum member.
struct MemberCollector {
    offset: u32,
    members: Vec<MemberSpan>,
    enums: Vec<EnumSpans>,
    /// The number of enclosing ambient contexts: a declaration file, and each
    /// `declare` module, namespace or global block around the visit position.
    ambient_depth: usize,
}

impl MemberCollector {
    /// Visit `walk` inside one more ambient context when `declare` is true.
    fn within(&mut self, declare: bool, walk: impl FnOnce(&mut Self)) {
        let depth = usize::from(declare);
        self.ambient_depth += depth;
        walk(self);
        self.ambient_depth -= depth;
    }

    fn push(&mut self, span: oxc_span::Span, shares_its_key: bool) {
        self.members.push(MemberSpan {
            start: span.start + self.offset,
            end: span.end + self.offset,
            shares_its_key,
        });
    }
}

impl<'a> Visit<'a> for MemberCollector {
    fn visit_class_body(&mut self, it: &ClassBody<'a>) {
        let names: Vec<_> = it
            .body
            .iter()
            .map(|element| element.static_name())
            .collect();
        for (position, element) in it.body.iter().enumerate() {
            let shares_its_key = names[position].as_ref().is_some_and(|name| {
                names.iter().enumerate().any(|(other, other_name)| {
                    other != position && other_name.as_ref() == Some(name)
                })
            });
            self.push(element.span(), shares_its_key);
        }
        oxc_ast_visit::walk::walk_class_body(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        let offset = self.offset;
        let all_values = member_values(it, self.ambient_depth > 0);
        let mut values = Vec::with_capacity(it.body.members.len());
        let mut members = Vec::with_capacity(it.body.members.len());
        for (member, value) in it.body.members.iter().zip(all_values) {
            let Some(name) = enum_member_name(&member.id) else {
                continue;
            };
            values.push(value);
            members.push((
                name,
                MemberSpan {
                    start: member.span.start + offset,
                    end: member.span.end + offset,
                    shares_its_key: false,
                },
            ));
        }
        self.enums.push(EnumSpans {
            name: it.id.name.to_string(),
            body_start: it.body.span.start + offset + 1,
            body_end: it.body.span.end.saturating_sub(1) + offset,
            complete: members.len() == it.body.members.len(),
            members,
            declaration: (it.span.start + offset, it.span.end + offset),
            values,
        });
        oxc_ast_visit::walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_external_module_declaration(collector, it);
        });
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_namespace_declaration(collector, it);
        });
    }

    fn visit_ts_global_declaration(&mut self, it: &TSGlobalDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_global_declaration(collector, it);
        });
    }

    fn visit_ts_enum_body(&mut self, it: &TSEnumBody<'a>) {
        for member in &it.members {
            self.push(member.span, false);
        }
        oxc_ast_visit::walk::walk_ts_enum_body(self, it);
    }
}

fn collect(program: &Program<'_>, file: &str, offset: u32) -> Vec<ExportStatement> {
    program
        .body
        .iter()
        .filter_map(|statement| {
            let (span, kind, names, merge) = match statement {
                Statement::ExportDeclaration(export) => {
                    let (kind, names) = declaration_names(&export.declaration)?;
                    (
                        export.span(),
                        kind,
                        names,
                        MergeKind::of(&export.declaration),
                    )
                }
                Statement::ExportDefaultDeclaration(export) => {
                    let named = match &export.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            function.id.is_some()
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => class.id.is_some(),
                        _ => false,
                    };
                    let kind = if named {
                        ExportStatementKind::NamedDefault
                    } else {
                        ExportStatementKind::OtherDefault
                    };
                    (export.span(), kind, vec!["default".to_owned()], None)
                }
                _ => return None,
            };
            let start = span.start + offset;
            let end = span.end + offset;
            Some(ExportStatement {
                start,
                end,
                kind,
                names,
                merge,
                keyword_end: keyword_end(file, start, kind),
            })
        })
        .collect()
}

/// The deletion of a run of neighbour members that share their lines.
fn packed_run_edit(
    enumeration: &EnumSpans,
    removed: &[bool],
    (first, last): (usize, usize),
) -> SpanEdit {
    let members = &enumeration.members;
    let next = members.get(last + 1).map(|(_, span)| (last + 1, *span));
    let previous = first
        .checked_sub(1)
        .map(|position| (position, members[position].1));
    let kept = |neighbour: Option<(usize, MemberSpan)>| {
        neighbour.filter(|(position, _)| !removed[*position])
    };
    let start = members[first].1.start;
    let end = members[last].1.end;
    if let Some((_, next)) = kept(next) {
        return deletion(start, next.start);
    }
    if let Some((_, previous)) = kept(previous) {
        return deletion(previous.end, end);
    }
    if let Some((_, next)) = next {
        return deletion(start, next.start);
    }
    if let Some((_, previous)) = previous {
        return deletion(previous.end, end);
    }
    deletion(enumeration.body_start, enumeration.body_end)
}

fn deletion(start: u32, end: u32) -> SpanEdit {
    SpanEdit {
        start,
        end,
        replacement: String::new(),
    }
}

/// Each run of neighbour positions in the sorted `positions`, as the first
/// and the last position of the run.
fn neighbour_runs(positions: &[usize]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &position in positions {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == position => *last = position,
            _ => runs.push((position, position)),
        }
    }
    runs
}

/// The kind and the exported names of an `export <declaration>`, or `None`
/// for a declaration without a name.
pub(crate) fn declaration_names(
    declaration: &Declaration<'_>,
) -> Option<(ExportStatementKind, Vec<String>)> {
    let single = |name: &str| Some((ExportStatementKind::Declaration, vec![name.to_owned()]));
    match declaration {
        Declaration::VariableDeclaration(variables) => {
            let names: Vec<String> = variables
                .declarations
                .iter()
                .flat_map(|declarator| declarator.id.get_binding_identifiers())
                .map(|identifier| identifier.name.to_string())
                .collect();
            (!names.is_empty()).then_some((ExportStatementKind::Variable, names))
        }
        Declaration::FunctionDeclaration(function) => single(function.id.as_ref()?.name.as_str()),
        Declaration::ClassDeclaration(class) => single(class.id.as_ref()?.name.as_str()),
        Declaration::TSTypeAliasDeclaration(alias) => single(alias.id.name.as_str()),
        Declaration::TSInterfaceDeclaration(interface) => single(interface.id.name.as_str()),
        Declaration::TSEnumDeclaration(enumeration) => Some((
            ExportStatementKind::Enum,
            vec![enumeration.id.name.to_string()],
        )),
        Declaration::TSNamespaceDeclaration(namespace) => single(namespace.id.name.as_str()),
        Declaration::TSImportEqualsDeclaration(import) => single(import.id.name.as_str()),
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => None,
    }
}

/// The end of the removable `export` prefix of the statement at `start`.
fn keyword_end(file: &str, start: u32, kind: ExportStatementKind) -> Option<u32> {
    let text = file.get(start as usize..)?.strip_prefix("export")?;
    let after_export = skip_blank(text)?;
    let removed = match kind {
        ExportStatementKind::Variable
        | ExportStatementKind::Enum
        | ExportStatementKind::Declaration => text.len() - after_export.len(),
        ExportStatementKind::NamedDefault => {
            let after_default = skip_blank(after_export.strip_prefix("default")?)?;
            text.len() - after_default.len()
        }
        ExportStatementKind::OtherDefault => return None,
    };
    let removed = u32::try_from("export".len() + removed).ok()?;
    Some(start + removed)
}

/// `text` without its leading spaces and tabs when white space, a line break,
/// or a comment separates the keyword from the next token.
fn skip_blank(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches([' ', '\t']);
    (rest.len() < text.len()
        || rest.starts_with(['\r', '\n'])
        || rest.starts_with("/*")
        || rest.starts_with("//"))
    .then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(path: &str, source: &str) -> SourceEditIndex {
        SourceEditIndex::parse(Path::new(path), source).expect("the source parses")
    }

    fn apply(source: &str, edit: &SpanEdit) -> String {
        let mut result = source.to_owned();
        result.replace_range(edit.start as usize..edit.end as usize, &edit.replacement);
        result
    }

    fn summary(index: &SourceEditIndex) -> Vec<(ExportStatementKind, Vec<String>)> {
        index
            .statements
            .iter()
            .map(|statement| (statement.kind, statement.names.clone()))
            .collect()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn finds_the_names_and_kind_of_each_statement_form() {
        use ExportStatementKind::{Declaration, Enum, NamedDefault, Variable};
        let source = "export const single = 1;\nexport var g = 1, h = 2;\nexport const { a = 1, b: { c }, ...rest } = x;\nexport let [d, , [e], ...f] = y;\nexport function fn1() {}\nexport async function fn2() {}\nexport class C1 {}\nexport abstract class C2 {}\nexport type T = 1;\nexport interface I {}\nexport enum E { A }\nexport const enum CE { A }\nexport namespace N {}\n";
        assert_eq!(
            summary(&index("store.ts", source)),
            vec![
                (Variable, names(&["single"])),
                (Variable, names(&["g", "h"])),
                (Variable, names(&["a", "c", "rest"])),
                (Variable, names(&["d", "e", "f"])),
                (Declaration, names(&["fn1"])),
                (Declaration, names(&["fn2"])),
                (Declaration, names(&["C1"])),
                (Declaration, names(&["C2"])),
                (Declaration, names(&["T"])),
                (Declaration, names(&["I"])),
                (Enum, names(&["E"])),
                (Enum, names(&["CE"])),
                (Declaration, names(&["N"])),
            ]
        );
        let defaults = [
            ("export default function named() {}\n", NamedDefault),
            ("export default class Named {}\n", NamedDefault),
            (
                "export default function () {}\n",
                ExportStatementKind::OtherDefault,
            ),
            (
                "export default class {}\n",
                ExportStatementKind::OtherDefault,
            ),
            ("export default thing;\n", ExportStatementKind::OtherDefault),
            (
                "export default { a: 1, b: 2 };\n",
                ExportStatementKind::OtherDefault,
            ),
        ];
        for (source, kind) in defaults {
            assert_eq!(
                summary(&index("store.ts", source)),
                vec![(kind, names(&["default"]))],
                "{source}"
            );
        }
    }

    #[test]
    fn skips_lists_re_exports_and_assignments() {
        let source =
            "const a = 1;\nexport { a };\nexport { b } from './b';\nexport * from './c';\n";
        assert!(index("store.ts", source).statements.is_empty());
        assert!(
            index("store.ts", "const a = 1;\nexport = a;\n")
                .statements
                .is_empty()
        );
    }

    #[test]
    fn keyword_edit_keeps_the_declaration() {
        let cases = [
            ("export const a = 1;\n", "const a = 1;\n"),
            ("export\tconst a = 1, b = 2;\n", "const a = 1, b = 2;\n"),
            (
                "export /* values */ const a = 1;\n",
                "/* values */ const a = 1;\n",
            ),
            ("export async function f() {}\n", "async function f() {}\n"),
            ("export abstract class C {}\n", "abstract class C {}\n"),
            ("export enum E { A }\n", "enum E { A }\n"),
            ("export/* keep */enum E { A }\n", "/* keep */enum E { A }\n"),
            ("export\nenum E { A }\n", "\nenum E { A }\n"),
            ("export\r\nenum E { A }\r\n", "\r\nenum E { A }\r\n"),
            ("export// keep\nenum E { A }\n", "// keep\nenum E { A }\n"),
            (
                "export default/* keep */function named() {}\n",
                "/* keep */function named() {}\n",
            ),
            (
                "export default function named() {}\n",
                "function named() {}\n",
            ),
            (
                "export default async function named() {}\n",
                "async function named() {}\n",
            ),
            ("export default class Named {}\n", "class Named {}\n"),
            (
                "export default abstract class Named {}\n",
                "abstract class Named {}\n",
            ),
        ];
        for (source, expected) in cases {
            let index = index("store.ts", source);
            let edit = index.statements[0].keyword_edit().expect(source);
            assert_eq!(apply(source, &edit), expected, "{source}");
        }
        for source in [
            "export default function () {}\n",
            "export default class {}\n",
            "export default thing;\n",
            "export default { a: 1, b: 2 };\n",
        ] {
            assert_eq!(index("store.ts", source).statements[0].keyword_edit(), None);
        }
    }

    #[test]
    fn offsets_count_a_leading_byte_order_mark() {
        let source = "\u{feff}export const a = 1;\n";
        let index = index("store.ts", source);
        let statement = &index.statements[0];
        assert_eq!(statement.start, 3);
        assert_eq!(
            apply(source, &statement.keyword_edit().unwrap()),
            "\u{feff}const a = 1;\n"
        );
    }

    #[test]
    fn export_statement_selects_by_line_and_column() {
        let source = "export function live() {} export function dead() {}\nexport const x = 1;\n";
        let index = index("store.ts", source);
        let dead = index.export_statement("dead", 1, 42).unwrap();
        assert_eq!(
            &source[dead.start as usize..dead.end as usize],
            "export function dead() {}"
        );
        let dead = index.export_statement("dead", 1, 0).unwrap();
        assert_eq!(dead.start, 26, "one candidate needs no column");
        assert_eq!(
            index.export_statement("x", 1, 0),
            Err(EditRefusal::NameNotFound)
        );
        assert_eq!(index.export_statement("x", 2, 13).unwrap().start, 52);

        let twice = "export namespace N {} export namespace N {}\n";
        let index = super::tests::index("store.ts", twice);
        assert_eq!(index.export_statement("N", 1, 0).unwrap().start, 0);
        assert_eq!(index.export_statement("N", 1, 39).unwrap().start, 22);
    }

    #[test]
    fn a_statement_over_several_lines_holds_each_of_its_lines() {
        let source = "const x = {};\nexport const {\n  a,\n} = x;\nexport function f() {}\n";
        let index = index("store.ts", source);
        let statement = index.export_statement("a", 3, 2).unwrap();
        assert_eq!(
            &source[statement.start as usize..statement.end as usize],
            "export const {\n  a,\n} = x;"
        );
        assert_eq!(index.line_range(statement.start, statement.end), (1, 3));
        assert!(index.owns_its_lines(statement.start, statement.end));
        let f = index.export_statement("f", 5, 16).unwrap();
        assert_eq!(index.line_range(f.start, f.end), (4, 4));
    }

    #[test]
    fn owns_its_lines_sees_other_text_on_the_line() {
        let source =
            "export enum E { A };\nexport enum F { A } const x = 1;\n  export enum G {\n  A,\n}\n";
        let index = index("store.ts", source);
        let statements = &index.statements;
        assert!(index.owns_its_lines(statements[0].start, statements[0].end));
        assert!(!index.owns_its_lines(statements[1].start, statements[1].end));
        assert!(index.owns_its_lines(statements[2].start, statements[2].end));
    }

    /// The text of each statement that `source` holds.
    fn texts(path: &str, source: &str) -> Vec<String> {
        index(path, source)
            .statements
            .into_iter()
            .map(|statement| source[statement.start as usize..statement.end as usize].to_owned())
            .collect()
    }

    #[test]
    fn reads_each_script_block_of_a_vue_file() {
        let source = "<template><div /></template>\n<script lang=\"ts\">\nexport const c = 1, d = 2;\n</script>\n<script setup lang=\"ts\">\nconst e = 1;\n</script>\n";
        assert_eq!(
            texts("store.vue", source),
            vec!["export const c = 1, d = 2;"]
        );
    }

    #[test]
    fn reads_the_module_script_of_a_svelte_file() {
        let source =
            "<script context=\"module\">\n  export const { a, b } = x;\n</script>\n<p>hi</p>\n";
        assert_eq!(
            texts("store.svelte", source),
            vec!["export const { a, b } = x;"]
        );
    }

    #[test]
    fn reads_the_frontmatter_of_an_astro_file() {
        let source = "---\nexport const [a, b] = [1, 2];\n---\n<p>{a}</p>\n";
        assert_eq!(
            texts("page.astro", source),
            vec!["export const [a, b] = [1, 2];"]
        );
    }

    /// The text of each member that starts on `line`.
    fn members(source: &str, line: u32) -> Vec<String> {
        let index = index("store.ts", source);
        index
            .members_on_line(line)
            .map(|member| source[member.start as usize..member.end as usize].to_owned())
            .collect()
    }

    #[test]
    fn members_on_line_gives_class_and_enum_members() {
        let class = "class C {\n  one() { return 1; }\n  legacy() {\n    return null;\n  }\n  value = 1;\n}\n";
        assert_eq!(members(class, 2), vec!["one() { return 1; }"]);
        assert_eq!(members(class, 3), vec!["legacy() {\n    return null;\n  }"]);
        assert_eq!(members(class, 6), vec!["value = 1;"]);
        assert!(members(class, 4).is_empty());

        let enumeration = "enum E {\n  A,\n  B, C,\n  D = \"x,y\"\n}\n";
        assert_eq!(members(enumeration, 2), vec!["A"]);
        assert_eq!(members(enumeration, 3), vec!["B", "C"]);
        assert_eq!(members(enumeration, 4), vec!["D = \"x,y\""]);
    }

    #[test]
    fn a_class_element_knows_whether_it_shares_its_key() {
        let source = "class K {\n  m(a: string): void;\n  m(a: any) {}\n  get x() { return 1; }\n  set x(v) {}\n  only() {}\n}\n";
        let index = index("store.ts", source);
        let shares = |line| {
            index
                .members_on_line(line)
                .map(|member| member.shares_its_key)
                .collect::<Vec<_>>()
        };
        assert_eq!(shares(2), vec![true]);
        assert_eq!(shares(3), vec![true]);
        assert_eq!(shares(4), vec![true]);
        assert_eq!(shares(5), vec![true]);
        assert_eq!(shares(6), vec![false]);
    }

    #[test]
    fn members_on_line_reads_a_nested_class() {
        let source = "export function f() {\n  return class {\n    inner() {}\n  };\n}\n";
        assert_eq!(members(source, 3), vec!["inner() {}"]);
    }

    #[test]
    fn export_statements_on_line_gives_each_keyword_of_the_line() {
        let source = "export const a = 1; export const b = 2;\nexport function f() {\n}\n";
        let index = index("store.ts", source);
        assert_eq!(index.export_statements_on_line(1).count(), 2);
        assert_eq!(index.export_statements_on_line(2).count(), 1);
        assert_eq!(index.export_statements_on_line(3).count(), 0);
    }

    /// `source` after the removal of `members` from the enum `name`.
    fn remove(
        source: &str,
        name: &str,
        members: &[&str],
        line: u32,
    ) -> Result<String, EditRefusal> {
        let index = index("store.ts", source);
        let edits = index.remove_enum_members(name, members, line)?;
        let mut result = source.to_owned();
        for edit in edits.iter().rev() {
            result.replace_range(edit.start as usize..edit.end as usize, &edit.replacement);
        }
        Ok(result)
    }

    #[test]
    fn keeps_the_value_of_a_kept_member_that_counts_on() {
        let source = "export enum Level {\n  Low,\n  Medium,\n  High,\n}\n";
        assert_eq!(
            remove(source, "Level", &["Low"], 2).unwrap(),
            "export enum Level {\n  Medium = 1,\n  High,\n}\n"
        );
        let run = "enum E {\n  A,\n  B,\n  C,\n  D,\n}\n";
        assert_eq!(
            remove(run, "E", &["A", "B"], 2).unwrap(),
            "enum E {\n  C = 2,\n  D,\n}\n",
            "a run of removed members pins only the next kept member"
        );
        assert_eq!(
            remove(run, "E", &["B", "D"], 3).unwrap(),
            "enum E {\n  A,\n  C = 2,\n}\n"
        );
        let chained = "enum E { A = -3, B, C = 0x10, D, 'e-f' }\n";
        assert_eq!(
            remove(chained, "E", &["A"], 1).unwrap(),
            "enum E { B = -2, C = 0x10, D, 'e-f' }\n"
        );
        assert_eq!(
            remove(chained, "E", &["C", "D"], 1).unwrap(),
            "enum E { A = -3, B, 'e-f' = 18 }\n"
        );
        let initialized = "enum E {\n  A = 1,\n  B = 2,\n}\n";
        assert_eq!(
            remove(initialized, "E", &["A"], 2).unwrap(),
            "enum E {\n  B = 2,\n}\n",
            "a member with an initializer needs no pin"
        );
        let declared = "export declare const enum E {\n  A,\n  B,\n}\n";
        assert_eq!(
            remove(declared, "E", &["A"], 2).unwrap(),
            "export declare const enum E {\n  B = 1,\n}\n"
        );
    }

    #[test]
    fn refuses_a_removal_that_shifts_an_unknown_value() {
        for source in [
            "enum E {\n  A = x,\n  B,\n}\n",
            "enum E {\n  A = 1.5,\n  B,\n}\n",
            "enum E {\n  A = \"a\".length,\n  B,\n}\n",
            "declare enum E {\n  A,\n  B,\n}\n",
        ] {
            assert_eq!(
                remove(source, "E", &["A"], 2),
                Err(EditRefusal::UnknownValue),
                "{source}"
            );
        }
        let ambient_last = "declare enum E {\n  A,\n  B,\n}\n";
        assert_eq!(
            remove(ambient_last, "E", &["B"], 3).unwrap(),
            "declare enum E {\n  A,\n}\n",
            "the removal of the last member shifts no value"
        );
    }

    #[test]
    fn refuses_a_shift_in_an_ambient_context() {
        let namespace = "declare namespace N {\n  enum E {\n    A,\n    B,\n  }\n}\n";
        let module = "declare module 'm' {\n  export enum E {\n    A,\n    B,\n  }\n}\n";
        let nested = "declare namespace N {\n  namespace M {\n    enum E {\n      A,\n      B,\n    }\n  }\n}\n";
        let global = "export {};\ndeclare global {\n  enum E {\n    A,\n    B,\n  }\n}\n";
        for (source, line) in [(namespace, 3), (module, 3), (nested, 4), (global, 4)] {
            let index = index("store.ts", source);
            assert_eq!(
                index.remove_enum_members("E", &["A"], line),
                Err(EditRefusal::UnknownValue),
                "{source}"
            );
        }
        let definition = index("a.d.ts", "export enum E {\n  A,\n  B,\n}\n");
        assert_eq!(
            definition.remove_enum_members("E", &["A"], 2),
            Err(EditRefusal::UnknownValue),
            "a member of a declaration file is ambient"
        );
        let constant = "declare namespace N {\n  const enum E {\n    A,\n    B,\n  }\n}\n";
        assert_eq!(
            remove(constant, "E", &["A"], 3).unwrap(),
            "declare namespace N {\n  const enum E {\n    B = 1,\n  }\n}\n",
            "a const enum keeps known values in an ambient context"
        );
        let plain = "namespace N {\n  enum E {\n    A,\n    B,\n  }\n}\n";
        assert_eq!(
            remove(plain, "E", &["A"], 3).unwrap(),
            "namespace N {\n  enum E {\n    B = 1,\n  }\n}\n",
            "a namespace without declare is not ambient"
        );
    }

    #[test]
    fn removes_a_member_on_its_own_line() {
        let source = "enum E {\n  A,\n  B,\n  C,\n}\n";
        assert_eq!(
            remove(source, "E", &["A"], 2).unwrap(),
            "enum E {\n  B = 1,\n  C,\n}\n"
        );
        assert_eq!(
            remove(source, "E", &["B"], 3).unwrap(),
            "enum E {\n  A,\n  C = 2,\n}\n"
        );
        assert_eq!(
            remove(source, "E", &["C"], 4).unwrap(),
            "enum E {\n  A,\n  B,\n}\n"
        );
        let no_comma = "enum E {\n  A,\n  B\n}\n";
        assert_eq!(
            remove(no_comma, "E", &["B"], 3).unwrap(),
            "enum E {\n  A,\n}\n"
        );
    }

    #[test]
    fn removes_a_member_with_a_trailing_comment_or_a_long_initializer() {
        let comment = "enum E {\n  A, // }\n  B,\n}\n";
        assert_eq!(
            remove(comment, "E", &["A"], 2).unwrap(),
            "enum E {\n  B = 1,\n}\n"
        );
        let long = "enum E {\n  A = 1 +\n    2,\n  B,\n}\n";
        assert_eq!(
            remove(long, "E", &["A"], 2),
            Err(EditRefusal::UnknownValue),
            "B counts on from a computed value"
        );
        let long_kept = "enum E {\n  A = 1 +\n    2,\n  B = 5,\n}\n";
        assert_eq!(
            remove(long_kept, "E", &["A"], 2).unwrap(),
            "enum E {\n  B = 5,\n}\n"
        );
    }

    #[test]
    fn removes_packed_members_and_keeps_each_other_byte() {
        let source = "enum E { A, B, C }\n";
        assert_eq!(
            remove(source, "E", &["A"], 1).unwrap(),
            "enum E { B = 1, C }\n"
        );
        assert_eq!(
            remove(source, "E", &["B"], 1).unwrap(),
            "enum E { A, C = 2 }\n"
        );
        assert_eq!(remove(source, "E", &["C"], 1).unwrap(), "enum E { A, B }\n");
        assert_eq!(
            remove(source, "E", &["A", "B"], 1).unwrap(),
            "enum E { C = 2 }\n"
        );
        assert_eq!(
            remove(source, "E", &["B", "C"], 1).unwrap(),
            "enum E { A }\n"
        );
        assert_eq!(
            remove(source, "E", &["A", "B", "C"], 1).unwrap(),
            "enum E {}\n"
        );
        let string_value = "enum E { A = \"x,y\", B }\n";
        assert_eq!(
            remove(string_value, "E", &["B"], 1).unwrap(),
            "enum E { A = \"x,y\" }\n"
        );
        let trailing = "enum Foo { A, B, }\n";
        assert_eq!(
            remove(trailing, "Foo", &["B"], 1).unwrap(),
            "enum Foo { A, }\n"
        );
    }

    #[test]
    fn removes_a_mix_of_own_line_and_packed_members() {
        let source = "enum E {\n  A,\n  B, C,\n  D\n}\n";
        assert_eq!(
            remove(source, "E", &["A", "B"], 2).unwrap(),
            "enum E {\n  C = 2,\n  D\n}\n"
        );
        let packed_first = "enum E {\n  A, B,\n  C\n}\n";
        assert_eq!(
            remove(packed_first, "E", &["A"], 2).unwrap(),
            "enum E {\n  B = 1,\n  C\n}\n"
        );
    }

    #[test]
    fn reads_a_string_member_name() {
        let source = "enum E {\n  'my-key' = 1,\n  B = 2,\n}\n";
        assert_eq!(
            remove(source, "E", &["my-key"], 2).unwrap(),
            "enum E {\n  B = 2,\n}\n"
        );
    }

    #[test]
    fn selects_one_of_two_enums_with_the_same_name_by_line() {
        let source = "namespace N {\n  enum E {\n    A,\n    B,\n  }\n}\nnamespace M {\n  enum E {\n    A,\n    B,\n  }\n}\n";
        assert_eq!(
            remove(source, "E", &["A"], 9).unwrap(),
            "namespace N {\n  enum E {\n    A,\n    B,\n  }\n}\nnamespace M {\n  enum E {\n    B = 1,\n  }\n}\n"
        );
        assert_eq!(remove(source, "E", &["A"], 1), Err(EditRefusal::Ambiguous));
        assert_eq!(
            remove(source, "E", &["Z"], 3),
            Err(EditRefusal::NameNotFound)
        );
    }

    #[test]
    fn keeps_a_comment_between_members() {
        let after_kept = "enum E {\n  A, // about A\n  B, C\n}\n";
        assert_eq!(
            remove(after_kept, "E", &["B", "C"], 3),
            Err(EditRefusal::Ambiguous)
        );
        let before_kept = "enum E {\n  A, B,\n  // about C\n  C,\n}\n";
        assert_eq!(
            remove(before_kept, "E", &["A", "B"], 2),
            Err(EditRefusal::Ambiguous)
        );
        let in_a_string = "enum E { A = \"http://x\", B = \"y\" }\n";
        assert_eq!(
            remove(in_a_string, "E", &["A"], 1).unwrap(),
            "enum E { B = \"y\" }\n"
        );
    }

    #[test]
    fn removes_each_member_of_a_mixed_enum() {
        let source = "enum E {\n  A, B,\n  C\n}\n";
        assert_eq!(
            remove(source, "E", &["A", "B", "C"], 2).unwrap(),
            "enum E {}\n"
        );
    }

    #[test]
    fn keeps_a_comment_of_an_enum_whose_members_are_all_removed() {
        let source = "enum E {\n  // keep this\n  A, B,\n}\n";
        assert_eq!(
            remove(source, "E", &["A", "B"], 3),
            Err(EditRefusal::Ambiguous)
        );
        let tail = "enum E { A, B /* tail */ }\n";
        assert_eq!(
            remove(tail, "E", &["A", "B"], 1),
            Err(EditRefusal::Ambiguous)
        );
    }

    #[test]
    fn selects_one_of_two_one_line_enums_by_line() {
        let source = "namespace N {\n  export enum E { A, B }\n}\nnamespace M {\n  export enum E { A, B }\n}\n";
        assert_eq!(
            remove(source, "E", &["A"], 5).unwrap(),
            "namespace N {\n  export enum E { A, B }\n}\nnamespace M {\n  export enum E { B = 1 }\n}\n"
        );
    }

    #[test]
    fn refuses_an_enum_with_a_computed_template_name() {
        let source = "enum E {\n  A = 1,\n  [`b`] = 2,\n}\n";
        if SourceEditIndex::parse(Path::new("store.ts"), source).is_some() {
            assert_eq!(
                remove(source, "E", &["A"], 2),
                Err(EditRefusal::NameNotFound)
            );
        }
    }

    #[test]
    fn refuses_a_removal_that_drops_a_side_effecting_initializer() {
        for (source, member, line) in [
            ("enum E {\n  A = install(),\n  B = 2,\n}\n", "A", 2),
            ("enum E { A = install() }\n", "A", 1),
            ("enum E {\n  A = `${tag}`,\n}\n", "A", 2),
            (
                "const Infinity = { valueOf() { return 1; } };\nenum E {\n  A = +(Infinity as unknown as number),\n}\n",
                "A",
                3,
            ),
            (
                "enum E {\n  Touch = init(),\n  Later = 1,\n  Read = E.Later,\n}\n",
                "Later",
                3,
            ),
            (
                "enum E {\n  Touch = init(),\n  Later = 1,\n  Read = E.Later,\n}\n",
                "Read",
                4,
            ),
            (
                "const Seed = 99;\nenum E {\n  Seed = 2,\n  Init = register(Seed),\n  Offset = 1 << 4,\n  Used,\n}\n",
                "Seed",
                3,
            ),
            (
                "enum E {\n  Seed = 2,\n  Init = register((E as any).Seed),\n  Used = 3,\n}\n",
                "Seed",
                2,
            ),
            (
                "enum E {\n  Seed = 2,\n  Init = register(((obj: any) => obj.Seed)(E)),\n  Used = 3,\n}\n",
                "Seed",
                2,
            ),
        ] {
            assert_eq!(
                remove(source, "E", &[member], line),
                Err(EditRefusal::SideEffect),
                "{source}"
            );
        }
        let wrapped = index(
            "store.ts",
            "enum E {\n  A = 1,\n  B = A + 1,\n  Unused = 9,\n  Init = register((E as any).B),\n}\n",
        );
        assert_eq!(
            wrapped.enums[0].removable_members(&["A", "B", "Unused", "Init"]),
            vec!["Unused"]
        );
        let escaped = index(
            "store.ts",
            "enum E {\n  Seed = 2,\n  Unused = 9,\n  Init = register(((obj: any) => obj.Seed)(E)),\n}\n",
        );
        assert!(
            escaped.enums[0]
                .removable_members(&["Seed", "Unused", "Init"])
                .is_empty()
        );
        let pure_exprs = "enum E {\n  A = 1 << 0,\n  B = A | 2,\n  C = E.A | B,\n}\n";
        assert_eq!(
            remove(pure_exprs, "E", &["C"], 4).unwrap(),
            "enum E {\n  A = 1 << 0,\n  B = A | 2,\n}\n"
        );
    }

    #[test]
    fn removable_members_treats_reverse_lookup_and_method_calls_as_opaque() {
        for expr in [
            "register((E as any)[2])",
            "register((E as any)[\"2\"])",
            "register((E as any)[`2`])",
            "register(E.hasOwnProperty(\"Seed\"))",
        ] {
            let source = format!("enum E {{\n  Seed = 2,\n  Init = {expr},\n  Used = 3,\n}}\n");
            let parsed = index("store.ts", &source);
            assert!(
                parsed.enums[0]
                    .removable_members(&["Seed", "Init"])
                    .is_empty(),
                "{source}"
            );
            assert_eq!(
                remove(&source, "E", &["Seed"], 2),
                Err(EditRefusal::SideEffect),
                "{source}"
            );
        }
    }

    #[test]
    fn gives_none_for_another_file_type_or_a_syntax_error() {
        assert!(SourceEditIndex::parse(Path::new("notes.md"), "export const a = 1;\n").is_none());
        assert!(
            SourceEditIndex::parse(
                Path::new("store.ts"),
                "export const [a, b] = x;\nexport const = ;\n"
            )
            .is_none()
        );
    }
}
