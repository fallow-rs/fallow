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
//! own text of the base function. The own text leaves out each named inner
//! function, so a change in an inner function gives one candidate, for the
//! inner function only. The comparison ignores comments and the amount of
//! white space.
//!
//! The candidate replaces the body only. The parameters, the `async` and the
//! generator flags, and the directive prologue must be the same in both
//! texts. Otherwise the pair gives a [`RevertSkip`], so that the report shows
//! each changed function that has no candidate.

use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, Class, ExportDefaultDeclaration, Expression,
    Function, FunctionBody, MethodDefinition, MethodDefinitionKind, ObjectExpression,
    ObjectProperty, Program, PropertyDefinition, PropertyKey, PropertyKind, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::FunctionRef;

/// Why a changed function has no `reverted-change` mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RevertSkipReason {
    /// The parameter list differs from the base text. The base body can
    /// read a parameter that the head function does not have.
    SignatureChanged,
    /// The `async` or the generator flag differs from the base text.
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
    pub replacement: String,
    pub function: FunctionRef,
}

/// The `reverted-change` candidates and skips of one file.
pub struct Reverts {
    pub candidates: Vec<Revert>,
    pub skipped: Vec<(FunctionRef, RevertSkipReason)>,
}

/// Pairs the named functions of `head` and `base` and returns a candidate
/// or a skip for each changed pair.
pub fn reverts(
    head_program: &Program<'_>,
    head: &str,
    base_program: &Program<'_>,
    base: &str,
) -> Reverts {
    let head_functions = functions(head_program, head);
    let base_functions = functions(base_program, base);
    let base_by_key = unique_keys(&base_functions);
    let head_by_key = unique_keys(&head_functions);
    let mut out = Reverts {
        candidates: Vec::new(),
        skipped: Vec::new(),
    };
    for (key, &head_index) in &head_by_key {
        let Some(&base_index) = base_by_key.get(key) else {
            continue;
        };
        let new = &head_functions[head_index];
        let old = &base_functions[base_index];
        if own_text(new, &head_functions, head) == own_text(old, &base_functions, base) {
            continue;
        }
        let reference = FunctionRef {
            name: new.name.clone(),
            span: new.span,
        };
        match candidate(new, head, old, base) {
            Ok((region, statement, replacement)) => out.candidates.push(Revert {
                region,
                statement,
                replacement,
                function: reference,
            }),
            Err(reason) => out.skipped.push((reference, reason)),
        }
    }
    out.candidates.sort_by_key(|revert| revert.region);
    out.skipped.sort_by_key(|(function, _)| function.span);
    out
}

/// The replacement of the head body, or why the pair has none.
fn candidate(
    new: &FunctionFacts,
    head: &str,
    old: &FunctionFacts,
    base: &str,
) -> Result<((u32, u32), bool, String), RevertSkipReason> {
    if new.is_async != old.is_async || new.generator != old.generator {
        return Err(RevertSkipReason::KindChanged);
    }
    if normalized(slice(head, new.params)) != normalized(slice(base, old.params)) {
        return Err(RevertSkipReason::SignatureChanged);
    }
    match (&new.body, &old.body) {
        (BodyFacts::Concise(head_expression), BodyFacts::Concise(base_expression)) => Ok((
            *head_expression,
            false,
            format!("({})", slice(base, *base_expression)),
        )),
        (BodyFacts::Concise(_), BodyFacts::Block { .. }) => Err(RevertSkipReason::BodyFormChanged),
        (
            BodyFacts::Block {
                region, directives, ..
            },
            base_body,
        ) => {
            if region.0 == region.1 {
                return Err(RevertSkipReason::EmptyBody);
            }
            let replacement = match base_body {
                BodyFacts::Block {
                    region: base_region,
                    directives: base_directives,
                    ..
                } => {
                    if normalized(directives) != normalized(base_directives) {
                        return Err(RevertSkipReason::DirectivesChanged);
                    }
                    slice(base, *base_region).to_owned()
                }
                BodyFacts::Concise(expression) => {
                    if !directives.is_empty() {
                        return Err(RevertSkipReason::DirectivesChanged);
                    }
                    format!("return ({});", slice(base, *expression))
                }
            };
            Ok((*region, true, replacement))
        }
    }
}

/// The text of `function` with each named inner function replaced by its
/// key, comments removed and each run of white space as one space.
fn own_text(function: &FunctionFacts, all: &[FunctionFacts], source: &str) -> String {
    let (start, end) = function.span;
    let mut holes: Vec<(u32, u32, &str)> = all
        .iter()
        .filter(|inner| {
            inner.key.is_some()
                && inner.span != function.span
                && start <= inner.span.0
                && inner.span.1 <= end
        })
        .map(|inner| {
            (
                inner.span.0,
                inner.span.1,
                inner.key.as_deref().unwrap_or(""),
            )
        })
        .collect();
    holes.sort_unstable_by_key(|&(from, to, _)| (from, std::cmp::Reverse(to)));
    let mut text = String::new();
    let mut cursor = start;
    for (from, to, key) in holes {
        if from < cursor {
            continue;
        }
        text.push_str(&without_comments(
            source,
            (cursor, from),
            &function.comments,
        ));
        text.push('\u{1}');
        text.push_str(key);
        text.push('\u{1}');
        cursor = to;
    }
    text.push_str(&without_comments(source, (cursor, end), &function.comments));
    normalized(&text)
}

fn without_comments(source: &str, range: (u32, u32), comments: &[(u32, u32)]) -> String {
    let mut text = String::new();
    let mut cursor = range.0;
    for &(from, to) in comments {
        if to <= cursor || from >= range.1 {
            continue;
        }
        text.push_str(slice(source, (cursor, from.max(cursor))));
        text.push(' ');
        cursor = to.min(range.1);
    }
    text.push_str(slice(source, (cursor, range.1)));
    text
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
        directives: String,
    },
    /// The expression span of a concise arrow body.
    Concise((u32, u32)),
}

struct FunctionFacts {
    /// The name path, or `None` when a part of the path has no name.
    key: Option<String>,
    name: Option<String>,
    span: (u32, u32),
    params: (u32, u32),
    is_async: bool,
    generator: bool,
    body: BodyFacts,
    /// The comment spans inside the function.
    comments: Vec<(u32, u32)>,
}

/// The name of the next function, class or object: the binding or the
/// property key that holds it, with the kind of that holder.
struct PendingName {
    span: Span,
    tag: &'static str,
    name: String,
}

struct Collector<'s> {
    source: &'s str,
    comments: Vec<(u32, u32)>,
    /// The name path of the containers around the current node. `None` is a
    /// container without a name.
    path: Vec<Option<String>>,
    pending: Option<PendingName>,
    functions: Vec<FunctionFacts>,
}

fn functions(program: &Program<'_>, source: &str) -> Vec<FunctionFacts> {
    let mut collector = Collector {
        source,
        comments: program
            .comments
            .iter()
            .map(|comment| (comment.span.start, comment.span.end))
            .collect(),
        path: Vec::new(),
        pending: None,
        functions: Vec::new(),
    };
    collector.visit_program(program);
    collector.functions
}

impl Collector<'_> {
    /// The pending name when it names the node at `span`.
    fn take_name(&mut self, span: Span) -> Option<PendingName> {
        let pending = self.pending.take()?;
        (pending.span == span).then_some(pending)
    }

    fn set_pending(&mut self, value: &Expression<'_>, tag: &'static str, name: Option<String>) {
        self.pending = name.map(|name| PendingName {
            span: value.without_parentheses().span(),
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

    /// Records one function and returns its part of the name path.
    fn record(
        &mut self,
        span: Span,
        named: Option<(&str, String)>,
        shape: Shape,
    ) -> Option<String> {
        let part = named.as_ref().map(|(tag, name)| format!("{tag}:{name}"));
        let key = self.key(part.as_deref());
        let comments = self
            .comments
            .iter()
            .copied()
            .filter(|&(from, to)| span.start <= from && to <= span.end)
            .collect();
        self.functions.push(FunctionFacts {
            key,
            name: named.map(|(_, name)| name),
            span: (span.start, span.end),
            params: (shape.params.start, shape.params.end),
            is_async: shape.is_async,
            generator: shape.generator,
            body: shape.body,
            comments,
        });
        part
    }

    fn block_body(&self, body: &FunctionBody<'_>) -> BodyFacts {
        let Some(first) = body.statements.first() else {
            return BodyFacts::Block {
                region: (body.span.start + 1, body.span.start + 1),
                directives: String::new(),
            };
        };
        let start = if body.directives.is_empty() {
            body.span.start + 1
        } else {
            first.span().start
        };
        let directives = body
            .directives
            .iter()
            .map(|directive| slice(self.source, (directive.span.start, directive.span.end)))
            .collect::<Vec<_>>()
            .join(" ");
        BodyFacts::Block {
            region: (start, body.span.end.saturating_sub(1).max(start)),
            directives,
        }
    }
}

/// The parameters, flags and body of one function.
struct Shape {
    params: Span,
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

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let pending = self.take_name(it.span);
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
            is_async: it.r#async,
            generator: it.generator,
            body: self.block_body(body),
        };
        let part = self.record(it.span, named, shape);
        self.path.push(part);
        walk::walk_function(self, it, flags);
        self.path.pop();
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
            is_async: it.r#async,
            generator: false,
            body,
        };
        let part = self.record(it.span, named, shape);
        self.path.push(part);
        walk::walk_arrow_function_expression(self, it);
        self.path.pop();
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
        walk::walk_class(self, it);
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
        self.pending = key_name(&it.key).map(|name| PendingName {
            span: it.value.span,
            tag: method_tag(it.kind, it.r#static),
            name,
        });
        self.visit_function(&it.value, ScopeFlags::Function);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if let Some(value) = &it.value {
            let tag = if it.r#static { "static-field" } else { "field" };
            self.set_pending(value, tag, key_name(&it.key));
            self.visit_expression(value);
        }
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        let tag = match it.kind {
            PropertyKind::Init => "property",
            PropertyKind::Get => "get",
            PropertyKind::Set => "set",
        };
        self.set_pending(&it.value, tag, key_name(&it.key));
        self.visit_expression(&it.value);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some(init) = &it.init {
            let name = it
                .id
                .get_binding_identifier()
                .map(|id| id.name.as_str().to_owned());
            self.set_pending(init, "function", name);
            self.visit_expression(init);
        }
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        self.pending = Some(PendingName {
            span: it.declaration.span(),
            tag: "function",
            name: "default".to_owned(),
        });
        walk::walk_export_default_declaration(self, it);
    }
}
