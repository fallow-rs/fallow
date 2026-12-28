//! The `reverted-change` candidates: the body of a changed function becomes
//! its text at the base ref.
//!
//! The crate gets the head text and the base text of one file. It pairs the
//! functions of the two texts by a name path, for example `class:Cart` then
//! `method:total`. A function without a stable name gets no pair, so a
//! change in an anonymous callback belongs to the innermost named function
//! around it. A name path that occurs more than one time in a text gets no
//! pair, because a pair by position can join two different functions.
//!
//! A pair is changed when the own text of the head function differs from the
//! own text of the base function. The own text leaves out each paired inner
//! function, so a change in an inner function gives one candidate, for the
//! inner function only. The replacement of an outer function keeps the head
//! text of each paired inner function for the same reason. The comparison
//! ignores comments and the white space that cannot change the program: the
//! text of string, template, regular expression and JSX literals stays as it
//! is, and a line break that automatic semicolon insertion can read stays.
//!
//! The candidate replaces the body only. The function form (arrow or not),
//! the parameters, the `async` and the generator flags, the directive
//! prologue and the names that the body hoists to the function scope must be
//! the same in both texts. Otherwise the pair gives a [`RevertSkip`], so that
//! the report shows each changed function that has no candidate.

use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, Class, ExportDefaultDeclaration,
    Expression, Function, FunctionBody, JSXText, MethodDefinition, MethodDefinitionKind,
    ObjectExpression, ObjectMethodKind, ObjectMethodProperty, ObjectProperty, Program,
    PropertyDefinition, PropertyKey, RegExpLiteral, StringLiteral, TemplateElement,
    VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::collect::{Edit, EditPart};
use crate::owner::{MemberKind, OwnerPathId, OwnerSegment, Owners};
use crate::{FunctionRef, is_identifier_byte};

/// Why a changed function has no `reverted-change` mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RevertSkipReason {
    /// The parameter list differs from the base text. The base body can
    /// read a parameter that the head function does not have.
    SignatureChanged,
    /// The function form (arrow or not), the `async` flag or the generator
    /// flag differs from the base text.
    KindChanged,
    /// The head function has a concise body (`x => expr`), and the base
    /// function has a block body. A concise body cannot hold statements.
    BodyFormChanged,
    /// The directive prologue (for example `"use strict"`) differs from the
    /// base text.
    DirectivesChanged,
    /// The head function has an empty block body, so the body has no
    /// statement range to switch.
    EmptyBody,
    /// The two bodies hoist different `var` or function names to the
    /// function scope. The instrumented file holds both bodies, so a name
    /// that only one body declares would change the other body.
    HoistingChanged,
    /// The base body does not parse or does not pass the syntax checks in
    /// the head file, for example a private name that the head class no
    /// longer declares.
    BaseDoesNotFit,
}

impl RevertSkipReason {
    /// The stable kebab-case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SignatureChanged => "signature-changed",
            Self::KindChanged => "kind-changed",
            Self::BodyFormChanged => "body-form-changed",
            Self::DirectivesChanged => "directives-changed",
            Self::EmptyBody => "empty-body",
            Self::HoistingChanged => "hoisting-changed",
            Self::BaseDoesNotFit => "base-does-not-fit",
        }
    }
}

/// A changed function that has no `reverted-change` mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevertSkip {
    /// The head function.
    pub function: FunctionRef,
    /// The 1-based line of the head function start.
    pub line: u32,
    /// Why the function has no mutant.
    pub reason: RevertSkipReason,
}

/// One `reverted-change` candidate in the head text.
pub struct Revert {
    /// The head range that the base text replaces.
    pub region: (u32, u32),
    /// True for a statement range, false for the expression of a concise
    /// arrow body.
    pub statement: bool,
    pub edit: Edit,
    pub function: FunctionRef,
    pub owner: OwnerPathId,
    /// The span of the base function in the base text.
    pub base_span: (u32, u32),
}

/// The `reverted-change` candidates and skips of one file.
pub struct Reverts {
    pub candidates: Vec<Revert>,
    pub skipped: Vec<(FunctionRef, RevertSkipReason)>,
}

/// The facts of one text that the pairing reads.
struct Side<'s> {
    source: &'s str,
    functions: Vec<FunctionFacts>,
    /// The spans whose text the comparison keeps as it is, sorted.
    literals: Vec<(u32, u32)>,
    /// The comment spans, sorted.
    comments: Vec<(u32, u32)>,
}

impl<'s> Side<'s> {
    fn new(program: &Program<'_>, source: &'s str, owners: &mut Owners) -> Self {
        let mut collector = Collector {
            owners,
            path: Vec::new(),
            pending: None,
            functions: Vec::new(),
            open: Vec::new(),
            literals: Vec::new(),
            source,
        };
        collector.visit_program(program);
        let mut literals = collector.literals;
        literals.sort_unstable();
        let mut comments: Vec<(u32, u32)> = program
            .comments
            .iter()
            .map(|comment| (comment.span.start, comment.span.end))
            .collect();
        comments.sort_unstable();
        Self {
            source,
            functions: collector.functions,
            literals,
            comments,
        }
    }

    /// The paired inner functions of `outer`, outermost first: each paired
    /// function inside `outer` that no other paired function inside `outer`
    /// holds.
    fn paired_inner(&self, outer: &FunctionFacts, paired: &FxHashMap<&str, usize>) -> Vec<usize> {
        let mut inner: Vec<usize> = self
            .functions
            .iter()
            .enumerate()
            .filter(|(_, function)| {
                function.span != outer.span
                    && outer.span.0 <= function.span.0
                    && function.span.1 <= outer.span.1
                    && function
                        .key
                        .as_deref()
                        .is_some_and(|key| paired.contains_key(key))
            })
            .map(|(index, _)| index)
            .collect();
        inner.sort_unstable_by_key(|&index| {
            let span = self.functions[index].span;
            (span.0, std::cmp::Reverse(span.1))
        });
        let mut outermost: Vec<usize> = Vec::with_capacity(inner.len());
        for index in inner {
            let span = self.functions[index].span;
            let nested = outermost.last().is_some_and(|&last| {
                let held = self.functions[last].span;
                held.0 <= span.0 && span.1 <= held.1
            });
            if !nested {
                outermost.push(index);
            }
        }
        outermost
    }

    /// The comparison text of `function`: each paired inner function becomes
    /// its key. See [`Side::normalized`].
    fn own_text(&self, function: &FunctionFacts, paired: &FxHashMap<&str, usize>) -> String {
        let mut text = String::new();
        let mut cursor = function.span.0;
        for index in self.paired_inner(function, paired) {
            let inner = &self.functions[index];
            text.push_str(&self.normalized((cursor, inner.span.0)));
            text.push('\u{1}');
            text.push_str(inner.key.as_deref().unwrap_or_default());
            text.push('\u{1}');
            cursor = inner.span.1;
        }
        text.push_str(&self.normalized((cursor, function.span.1)));
        text
    }

    /// The text of `range` without comments and without the white space that
    /// cannot change the program. A literal keeps its text. A run of white
    /// space stays as one space between two identifier characters and
    /// between two `+` or `-` signs. A run with a line break stays as a line
    /// break, except after `{`, `;`, `,`, `(` or `[` and before `}`, `)`,
    /// `]`, `;`, `,` or `.`, where automatic semicolon insertion cannot read
    /// it.
    fn normalized(&self, range: (u32, u32)) -> String {
        let bytes = self.source.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity((range.1 - range.0) as usize);
        let mut gap: Option<bool> = None;
        let mut position = range.0;
        while position < range.1 {
            if let Some(end) = span_end_at(&self.comments, position) {
                gap = Some(gap.unwrap_or(false) || self.has_line_break((position, end)));
                position = end.min(range.1).max(position + 1);
                continue;
            }
            let byte = bytes[position as usize];
            if byte.is_ascii_whitespace() {
                gap = Some(gap.unwrap_or(false) || matches!(byte, b'\n' | b'\r'));
                position += 1;
                continue;
            }
            if let Some(line_break) = gap.take() {
                push_gap(&mut out, line_break, byte);
            }
            if let Some(end) = span_end_at(&self.literals, position) {
                let end = end.min(range.1);
                out.extend_from_slice(&bytes[position as usize..end as usize]);
                position = end.max(position + 1);
                continue;
            }
            out.push(byte);
            position += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn has_line_break(&self, span: (u32, u32)) -> bool {
        slice(self.source, span).contains(['\n', '\r'])
    }
}

/// The end of the span in the sorted `spans` that starts at `position`.
fn span_end_at(spans: &[(u32, u32)], position: u32) -> Option<u32> {
    spans
        .binary_search_by_key(&position, |&(from, _)| from)
        .ok()
        .map(|index| spans[index].1)
}

/// Writes the separator of a run of white space before `next`.
fn push_gap(out: &mut Vec<u8>, line_break: bool, next: u8) {
    let Some(&previous) = out.last() else {
        return;
    };
    if line_break
        && !matches!(previous, b'{' | b';' | b',' | b'(' | b'[')
        && !matches!(next, b'}' | b')' | b']' | b';' | b',' | b'.')
    {
        out.push(b'\n');
    } else if (is_identifier_byte(previous) && is_identifier_byte(next))
        || (matches!(previous, b'+' | b'-') && matches!(next, b'+' | b'-'))
    {
        out.push(b' ');
    }
}

/// Pairs the named functions of `head` and `base` and returns a candidate
/// or a skip for each changed pair.
pub fn reverts(
    head_program: &Program<'_>,
    head: &str,
    base_program: &Program<'_>,
    base: &str,
    owners: &mut Owners,
) -> Reverts {
    let head = Side::new(head_program, head, owners);
    let base = Side::new(base_program, base, &mut Owners::default());
    let head_keys = unique_keys(&head.functions);
    let base_keys = unique_keys(&base.functions);
    let head_paired: FxHashMap<&str, usize> = head_keys
        .iter()
        .filter(|(key, _)| base_keys.contains_key(*key))
        .map(|(key, index)| (*key, *index))
        .collect();
    let base_paired: FxHashMap<&str, usize> = base_keys
        .iter()
        .filter(|(key, _)| head_keys.contains_key(*key))
        .map(|(key, index)| (*key, *index))
        .collect();
    let mut out = Reverts {
        candidates: Vec::new(),
        skipped: Vec::new(),
    };
    for (key, &head_index) in &head_paired {
        let new = &head.functions[head_index];
        let old = &base.functions[base_paired[key]];
        if head.own_text(new, &head_paired) == base.own_text(old, &base_paired) {
            continue;
        }
        let reference = FunctionRef {
            name: new.name.clone(),
            span: new.span,
        };
        let pair = Pair {
            head: &head,
            new,
            base: &base,
            old,
            head_paired: &head_paired,
            base_paired: &base_paired,
        };
        match pair.candidate() {
            Ok((region, statement, edit)) => out.candidates.push(Revert {
                region,
                statement,
                edit,
                function: reference,
                owner: new.owner,
                base_span: old.span,
            }),
            Err(reason) => out.skipped.push((reference, reason)),
        }
    }
    out.candidates.sort_by_key(|revert| revert.region);
    out.skipped.sort_by_key(|(function, _)| function.span);
    out
}

/// One changed pair with the facts of both texts.
struct Pair<'p, 's> {
    head: &'p Side<'s>,
    new: &'p FunctionFacts,
    base: &'p Side<'s>,
    old: &'p FunctionFacts,
    head_paired: &'p FxHashMap<&'p str, usize>,
    base_paired: &'p FxHashMap<&'p str, usize>,
}

impl Pair<'_, '_> {
    /// The replacement of the head body, or why the pair has none.
    fn candidate(&self) -> Result<((u32, u32), bool, Edit), RevertSkipReason> {
        let (new, old) = (self.new, self.old);
        if new.arrow != old.arrow || new.is_async != old.is_async || new.generator != old.generator
        {
            return Err(RevertSkipReason::KindChanged);
        }
        if self.head.normalized(new.params) != self.base.normalized(old.params) {
            return Err(RevertSkipReason::SignatureChanged);
        }
        if new.hoisted != old.hoisted {
            return Err(RevertSkipReason::HoistingChanged);
        }
        match (&new.body, &old.body) {
            (BodyFacts::Concise(head_expression), BodyFacts::Concise(base_expression)) => Ok((
                *head_expression,
                false,
                self.base_edit(*base_expression, "(", ")"),
            )),
            (BodyFacts::Concise(_), BodyFacts::Block { .. }) => {
                Err(RevertSkipReason::BodyFormChanged)
            }
            (
                BodyFacts::Block {
                    region,
                    directives,
                    empty,
                },
                base_body,
            ) => {
                if *empty {
                    return Err(RevertSkipReason::EmptyBody);
                }
                let replacement = match base_body {
                    BodyFacts::Block {
                        region: base_region,
                        directives: base_directives,
                        ..
                    } => {
                        if directives != base_directives {
                            return Err(RevertSkipReason::DirectivesChanged);
                        }
                        self.base_edit(*base_region, "", "")
                    }
                    BodyFacts::Concise(expression) => {
                        if !directives.is_empty() {
                            return Err(RevertSkipReason::DirectivesChanged);
                        }
                        self.base_edit(*expression, "return (", ");")
                    }
                };
                Ok((*region, true, replacement))
            }
        }
    }

    /// The base text of `range` with the head text of each paired inner
    /// function, so that the candidate reverts only the own change of the
    /// function.
    fn base_edit(&self, range: (u32, u32), prefix: &'static str, suffix: &'static str) -> Edit {
        let mut parts = Vec::new();
        let mut text = prefix.to_owned();
        let mut cursor = range.0;
        for index in self.base.paired_inner(self.old, self.base_paired) {
            let inner = &self.base.functions[index];
            if inner.span.0 < cursor || inner.span.1 > range.1 {
                continue;
            }
            let Some(head_inner) = inner
                .key
                .as_deref()
                .and_then(|key| self.head_paired.get(key))
                .map(|&head_index| &self.head.functions[head_index])
            else {
                continue;
            };
            text.push_str(slice(self.base.source, (cursor, inner.span.0)));
            parts.push(EditPart::Text(std::mem::take(&mut text).into()));
            parts.push(EditPart::Source(head_inner.span));
            cursor = inner.span.1;
        }
        text.push_str(slice(self.base.source, (cursor, range.1)));
        text.push_str(suffix);
        parts.push(EditPart::Text(text.into()));
        Edit(parts)
    }
}

fn slice(source: &str, span: (u32, u32)) -> &str {
    source
        .get(span.0 as usize..span.1 as usize)
        .unwrap_or_default()
}

fn unique_keys(functions: &[FunctionFacts]) -> FxHashMap<&str, usize> {
    let mut counts: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
    for (index, function) in functions.iter().enumerate() {
        if let Some(key) = &function.key {
            counts.entry(key).or_insert((index, 0)).1 += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(_, (_, count))| *count == 1)
        .map(|(key, (index, _))| (key, index))
        .collect()
}

enum BodyFacts {
    /// A block body. `region` is the statement range: after the directive
    /// prologue, or after the `{` when the body has no directive, up to the
    /// `}`. It is the region of the `block-statement` mutant of the body.
    Block {
        region: (u32, u32),
        /// The directive texts, joined with a space.
        directives: String,
        /// True when the body has no statement after its directives.
        empty: bool,
    },
    /// The expression span of a concise arrow body.
    Concise((u32, u32)),
}

struct FunctionFacts {
    owner: OwnerPathId,
    /// The name path, or `None` when a part of the path has no name.
    key: Option<String>,
    name: Option<String>,
    span: (u32, u32),
    params: (u32, u32),
    arrow: bool,
    is_async: bool,
    generator: bool,
    body: BodyFacts,
    /// The `var` and function declaration names of the body that are not
    /// inside an inner function, sorted. They bind in the function scope
    /// from each block of the body.
    hoisted: Vec<String>,
}

/// The name of the next function, class or object: the binding or the
/// property key that holds it, with the kind of that holder.
struct PendingName {
    span: Span,
    tag: &'static str,
    name: String,
}

struct Collector<'s, 'o> {
    /// Reverts also visit subtrees skipped by ordinary operators, such as
    /// logger arguments. Record their owners during the pairing walk.
    owners: &'o mut Owners,
    source: &'s str,
    /// The name path of the containers around the current node. `None` is a
    /// container without a name.
    path: Vec<Option<String>>,
    pending: Option<PendingName>,
    functions: Vec<FunctionFacts>,
    /// The indices in `functions` of the functions around the current node.
    open: Vec<usize>,
    literals: Vec<(u32, u32)>,
}

impl Collector<'_, '_> {
    /// The pending name when it names the node at `span`.
    fn take_name(&mut self, span: Span) -> Option<PendingName> {
        let pending = self.pending.take()?;
        (pending.span == span).then_some(pending)
    }

    /// Names the node of `value`. A TypeScript wrapper such as `satisfies`,
    /// `as` or `!` and parentheses do not hide the name.
    fn set_pending(&mut self, value: &Expression<'_>, tag: &'static str, name: Option<String>) {
        self.pending = name.map(|name| PendingName {
            span: value.get_inner_expression().span(),
            tag,
            name,
        });
    }

    fn key(&self, part: Option<&str>) -> Option<String> {
        let mut parts = Vec::with_capacity(self.path.len() + 1);
        for container in &self.path {
            parts.push(container.as_deref()?);
        }
        parts.push(part?);
        Some(parts.join("\u{0}"))
    }

    fn hoist(&mut self, name: &str) {
        if let Some(&index) = self.open.last() {
            let hoisted = &mut self.functions[index].hoisted;
            if let Err(position) = hoisted.binary_search_by(|known| known.as_str().cmp(name)) {
                hoisted.insert(position, name.to_owned());
            }
        }
    }

    /// Records one function and returns its index and its part of the name
    /// path.
    fn record(
        &mut self,
        span: Span,
        named: Option<(&str, String)>,
        shape: Shape,
    ) -> (usize, Option<String>) {
        let part = named.as_ref().map(|(tag, name)| format!("{tag}:{name}"));
        let key = self.key(part.as_deref());
        self.functions.push(FunctionFacts {
            owner: self.owners.current(),
            key,
            name: named.map(|(_, name)| name),
            span: (span.start, span.end),
            params: (shape.params.start, shape.params.end),
            arrow: shape.arrow,
            is_async: shape.is_async,
            generator: shape.generator,
            body: shape.body,
            hoisted: Vec::new(),
        });
        (self.functions.len() - 1, part)
    }

    fn block_body(&self, body: &FunctionBody<'_>) -> BodyFacts {
        let directives = body
            .directives
            .iter()
            .map(|directive| slice(self.source, (directive.span.start, directive.span.end)))
            .collect::<Vec<_>>()
            .join(" ");
        let Some(first) = body.statements.first() else {
            let end = body.span.end.saturating_sub(1).max(body.span.start + 1);
            return BodyFacts::Block {
                region: (end, end),
                directives,
                empty: true,
            };
        };
        let start = if body.directives.is_empty() {
            body.span.start + 1
        } else {
            first.span().start
        };
        BodyFacts::Block {
            region: (start, body.span.end.saturating_sub(1).max(start)),
            directives,
            empty: false,
        }
    }

    fn enter(&mut self, span: Span, named: Option<(&str, String)>, shape: Shape) {
        let (index, part) = self.record(span, named, shape);
        self.path.push(part);
        self.open.push(index);
    }

    fn leave(&mut self) {
        self.path.pop();
        self.open.pop();
    }

    fn literal(&mut self, span: Span) {
        self.literals.push((span.start, span.end));
    }
}

/// The parameters, flags and body of one function.
struct Shape {
    params: Span,
    arrow: bool,
    is_async: bool,
    generator: bool,
    body: BodyFacts,
}

const fn method_tag(kind: MethodDefinitionKind, is_static: bool) -> &'static str {
    match (kind, is_static) {
        (MethodDefinitionKind::Get, false) => "get",
        (MethodDefinitionKind::Get, true) => "static-get",
        (MethodDefinitionKind::Set, false) => "set",
        (MethodDefinitionKind::Set, true) => "static-set",
        (MethodDefinitionKind::Constructor, _) => "constructor",
        (MethodDefinitionKind::Method, false) => "method",
        (MethodDefinitionKind::Method, true) => "static-method",
    }
}

fn key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::PrivateIdentifier(identifier) => Some(format!("#{}", identifier.name)),
        _ => key
            .static_name()
            .and_then(|name| name.as_js_str().as_str().map(str::to_owned)),
    }
}

impl<'a> Visit<'a> for Collector<'_, '_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let pending = self.take_name(it.span);
        if it.is_declaration()
            && let Some(id) = &it.id
        {
            self.hoist(id.name.as_str());
        }
        let Some(body) = &it.body else {
            return;
        };
        if it.declare {
            return;
        }
        let named = pending
            .map(|pending| (pending.tag, pending.name))
            .or_else(|| {
                it.id
                    .as_ref()
                    .map(|id| ("function", id.name.as_str().to_owned()))
            });
        let shape = Shape {
            params: it.params.span,
            arrow: false,
            is_async: it.r#async,
            generator: it.generator,
            body: self.block_body(body),
        };
        self.owners.push(
            it.id
                .as_ref()
                .map(|id| OwnerSegment::Binding(id.name.as_str().into())),
        );
        self.enter(it.span, named, shape);
        walk::walk_function(self, it, flags);
        self.leave();
        self.owners.pop();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let named = self
            .take_name(it.span)
            .map(|pending| (pending.tag, pending.name));
        let body = match (it.get_expression(), &it.body) {
            (Some(expression), _) => {
                let span = expression.span();
                BodyFacts::Concise((span.start, span.end))
            }
            (None, ArrowFunctionBody::FunctionBody(body)) => self.block_body(body),
            (None, other) => {
                let span = other.span();
                BodyFacts::Concise((span.start, span.end))
            }
        };
        let shape = Shape {
            params: it.params.span,
            arrow: true,
            is_async: it.r#async,
            generator: false,
            body,
        };
        self.enter(it.span, named, shape);
        walk::walk_arrow_function_expression(self, it);
        self.leave();
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let pending = self.take_name(it.span);
        if it.declare {
            return;
        }
        let name = pending
            .map(|pending| pending.name)
            .or_else(|| it.id.as_ref().map(|id| id.name.as_str().to_owned()));
        self.path.push(name.map(|name| format!("class:{name}")));
        self.owners.push(
            it.id
                .as_ref()
                .map(|id| OwnerSegment::Binding(id.name.as_str().into())),
        );
        walk::walk_class(self, it);
        self.owners.pop();
        self.path.pop();
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        let pending = self.take_name(it.span);
        self.path
            .push(pending.map(|pending| format!("object:{}:{}", pending.tag, pending.name)));
        walk::walk_object_expression(self, it);
        self.path.pop();
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.visit_property_key(&it.key);
        self.pending = key_name(&it.key).map(|name| PendingName {
            span: it.value.span,
            tag: method_tag(it.kind, it.r#static),
            name,
        });
        self.owners.push(OwnerSegment::member(
            &it.key,
            it.key.is_computed(),
            it.kind.into(),
            it.r#static,
        ));
        self.visit_function(&it.value, ScopeFlags::Function);
        self.owners.pop();
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.visit_property_key(&it.key);
        if let Some(value) = &it.value {
            let tag = if it.r#static { "static-field" } else { "field" };
            self.set_pending(value, tag, key_name(&it.key));
            self.owners.push(OwnerSegment::member(
                &it.key,
                it.key.is_computed(),
                MemberKind::Field,
                it.r#static,
            ));
            self.visit_expression(value);
            self.owners.pop();
        }
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        self.visit_property_key(&it.key);
        self.set_pending(&it.value, "property", key_name(&it.key));
        self.owners.push(OwnerSegment::member(
            &it.key,
            it.key.is_computed(),
            MemberKind::Field,
            false,
        ));
        self.visit_expression(&it.value);
        self.owners.pop();
    }

    fn visit_object_method_property(&mut self, it: &ObjectMethodProperty<'a>) {
        self.visit_property_key(&it.key);
        let tag = match it.kind {
            ObjectMethodKind::Method => "property",
            ObjectMethodKind::Get => "get",
            ObjectMethodKind::Set => "set",
        };
        self.pending = key_name(&it.key).map(|name| PendingName {
            span: it.value.span,
            tag,
            name,
        });
        self.owners.push(OwnerSegment::member(
            &it.key,
            it.key.is_computed(),
            it.kind.into(),
            false,
        ));
        self.visit_function(&it.value, ScopeFlags::Function);
        self.owners.pop();
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind == VariableDeclarationKind::Var {
            for declarator in &it.declarations {
                for identifier in declarator.id.get_binding_identifiers() {
                    self.hoist(identifier.name.as_str());
                }
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        self.visit_binding_pattern(&it.id);
        if let Some(init) = &it.init {
            let name = it
                .id
                .get_binding_identifier()
                .map(|id| id.name.as_str().to_owned());
            self.owners
                .push(OwnerSegment::binding(name.as_deref(), init));
            self.set_pending(init, "function", name);
            self.visit_expression(init);
            self.owners.pop();
        }
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        self.pending = None;
        walk::walk_binding_pattern(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        self.pending = Some(PendingName {
            span: it.declaration.span(),
            tag: "function",
            name: "default".to_owned(),
        });
        self.owners
            .push(OwnerSegment::default_export(&it.declaration));
        walk::walk_export_default_declaration(self, it);
        self.owners.pop();
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.literal(it.span);
    }

    fn visit_template_element(&mut self, it: &TemplateElement<'a>) {
        self.literal(it.span);
    }

    fn visit_reg_exp_literal(&mut self, it: &RegExpLiteral<'a>) {
        self.literal(it.span);
    }

    fn visit_jsx_text(&mut self, it: &JSXText<'a>) {
        self.literal(it.span);
    }
}
