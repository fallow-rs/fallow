//! Tokens and AST events for whole-file comparisons and anchor spans.

use std::collections::BTreeSet;
use std::ops::Range;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    AccessorProperty, AccessorPropertyType, Class, ClassElement, Declaration, ExportAllDeclaration,
    ExportDefaultDeclarationKind, ExportFromDeclaration, ExportNamedDeclaration, Expression,
    FormalParameter, FormalParameterRest, Function, ImportDeclaration, ImportDeclarationSpecifier,
    JSXExpressionContainer, MethodDefinition, MethodDefinitionType, Program, PropertyDefinition,
    PropertyDefinitionType, Statement, StringLiteral, TSAccessibility, TSImportEqualsDeclaration,
    TSModuleReference, TSTypeAnnotation, TSTypeParameterDeclaration, TSTypeParameterInstantiation,
    VariableDeclarator,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use xxhash_rust::xxh3::Xxh3;

#[derive(Clone, Copy)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "The erasure policy stays internal to mutation analysis"
)]
pub(crate) enum Erase {
    Trivia,
    TriviaAndTypes,
}

/// Whole-file comparison needs exact values. Only anchor queries need offsets.
pub trait Sink<'s> {
    fn token(&mut self, start: usize, token: Token<'s>);
    fn event(&mut self, kind: AstKind<'_>, code: u16);
}

#[derive(Default)]
pub struct RuntimeFingerprint<'s> {
    is_module: bool,
    skeleton: Vec<u16>,
    tokens: Vec<Token<'s>>,
    imports: Imports,
}

impl<'s> Sink<'s> for RuntimeFingerprint<'s> {
    fn token(&mut self, _: usize, token: Token<'s>) {
        self.tokens.push(token);
    }

    fn event(&mut self, _: AstKind<'_>, code: u16) {
        self.skeleton.push(code);
    }
}

impl<'s> RuntimeFingerprint<'s> {
    pub fn new(program: &Program<'s>) -> Self {
        let mut result = Self {
            is_module: is_external_module(program),
            ..Self::default()
        };
        result.imports = collect(program, Erase::TriviaAndTypes, &mut result);
        result
    }

    pub fn same_runtime(&self, other: &Self) -> bool {
        self.is_module == other.is_module
            && self.skeleton == other.skeleton
            && self.tokens == other.tokens
    }

    pub fn adds_module_specifier_to(&self, original: &Self) -> bool {
        self.imports.dynamic_imports > original.imports.dynamic_imports
            || self
                .imports
                .specifiers
                .iter()
                .any(|spec| !original.imports.specifiers.contains(spec))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorFingerprint(pub u64);

#[derive(Default)]
pub struct TokenIndex<'s> {
    tokens: Vec<(u32, Token<'s>)>,
    events: Vec<Event>,
}

struct Event {
    span: Span,
    code: u16,
}

impl Event {
    fn offset(&self) -> u32 {
        if self.code & LEAVE_BIT == 0 {
            self.span.start
        } else {
            self.span.end.saturating_sub(1).max(self.span.start)
        }
    }
}

impl<'s> Sink<'s> for TokenIndex<'s> {
    fn token(&mut self, start: usize, token: Token<'s>) {
        self.tokens.push((start as u32, token));
    }

    fn event(&mut self, kind: AstKind<'_>, code: u16) {
        // The program can have the same span as its only statement.
        if !matches!(kind, AstKind::Program(_)) {
            self.events.push(Event {
                span: kind.span(),
                code,
            });
        }
    }
}

impl<'s> TokenIndex<'s> {
    pub fn new(program: &Program<'s>, erase: Erase) -> Self {
        let mut index = Self::default();
        collect(program, erase, &mut index);
        // Oxc visits all template elements before the substitutions. Keep
        // visit order at equal offsets and use source order between offsets.
        index.events.sort_by_key(Event::offset);
        index
    }

    fn lower_bound(&self, offset: u32) -> usize {
        self.tokens.partition_point(|(start, _)| *start < offset)
    }

    /// The half-open range of token starts in `site`, relative to the first
    /// token in `anchor`. An erased site gives an empty range.
    pub fn token_range(&self, anchor: Span, site: Span) -> Range<usize> {
        debug_assert!(anchor.contains_inclusive(site));
        let base = self.lower_bound(anchor.start);
        self.lower_bound(site.start) - base..self.lower_bound(site.end) - base
    }

    pub fn fingerprint(&self, anchor: Span) -> AnchorFingerprint {
        let mut hash = Xxh3::new();
        let tokens = &self.tokens[self.lower_bound(anchor.start)..self.lower_bound(anchor.end)];
        hash.update(&(tokens.len() as u64).to_le_bytes());
        for (_, token) in tokens {
            token.encode(|bytes| hash.update(bytes));
        }
        let start = self
            .events
            .partition_point(|event| event.offset() < anchor.start);
        let end = self
            .events
            .partition_point(|event| event.offset() < anchor.end);
        for event in &self.events[start..end] {
            if anchor.contains_inclusive(event.span) {
                hash.update(&event.code.to_le_bytes());
            }
        }
        AnchorFingerprint(hash.digest())
    }
}

#[derive(PartialEq, Eq)]
pub enum Token<'s> {
    Literal(&'s str),
    Word(&'s str),
    Punct(u8),
}

impl Token<'_> {
    /// Gives `update` the bytes of the token, with a tag and a length, so
    /// that two tokens never run together. The mutant ids hash these bytes.
    pub fn encode(&self, mut update: impl FnMut(&[u8])) {
        let (tag, text) = match self {
            Self::Punct(byte) => return update(&[0, *byte]),
            Self::Word(text) => (1, text),
            Self::Literal(text) => (2, text),
        };
        update(&[tag]);
        update(&(text.len() as u64).to_le_bytes());
        update(text.as_bytes());
    }
}

const LEAVE_BIT: u16 = 0x8000;

/// True for a comment that a transform reads, such as `@jsx` or
/// `@jsxImportSource`. Such a comment changes the emitted code of the module.
fn is_pragma_comment(text: &str) -> bool {
    text.contains("@jsx")
}

fn is_external_module(program: &Program<'_>) -> bool {
    program.body.iter().any(|stmt| {
        stmt.is_module_declaration() || matches!(stmt, Statement::TSImportEqualsDeclaration(_))
    })
}

fn collect<'s, S: Sink<'s>>(program: &Program<'s>, erase: Erase, output: &mut S) -> Imports {
    collect_with(program, erase, is_pragma_comment, output)
}

/// Gives `output` the AST events and the tokens of `program`. Each comment
/// for which `keep_comment` is true is one literal token.
pub fn collect_with<'s, S: Sink<'s>>(
    program: &Program<'s>,
    erase: Erase,
    keep_comment: fn(&str) -> bool,
    output: &mut S,
) -> Imports {
    let source = program.source_text;
    let mut comments = Vec::new();
    let mut pragma_literals = Vec::new();
    for comment in &program.comments {
        let range = (comment.span.start, comment.span.end);
        let text = source
            .get(range.0 as usize..range.1 as usize)
            .unwrap_or_default();
        if keep_comment(text) {
            pragma_literals.push(range);
        } else {
            comments.push(range);
        }
    }
    let mut collector = RuntimeCollector {
        source,
        erased: comments.clone(),
        comments,
        syntax: Syntax {
            output,
            literals: pragma_literals,
        },
        preserve_types_depth: 0,
        imports: Imports::default(),
    };
    match erase {
        Erase::Trivia => collector.syntax.visit_program(program),
        Erase::TriviaAndTypes => collector.visit_program(program),
    }
    let erased = merge_ranges(collector.erased);
    let mut literals = collector.syntax.literals;
    literals.sort_unstable();
    tokenize(source, &erased, &literals, collector.syntax.output);
    collector.imports
}

struct Syntax<'o, S> {
    output: &'o mut S,
    literals: Vec<(u32, u32)>,
}

impl<'a, S: Sink<'a>> Visit<'a> for Syntax<'_, S> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        if matches!(
            kind,
            AstKind::StringLiteral(_)
                | AstKind::TemplateElement(_)
                | AstKind::RegExpLiteral(_)
                | AstKind::JSXText(_)
        ) {
            let span = kind.span();
            self.literals.push((span.start, span.end));
        }
        self.output.event(kind, u16::from(kind.ty() as u8));
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        self.output
            .event(kind, LEAVE_BIT | u16::from(kind.ty() as u8));
    }
}

#[derive(Default)]
pub struct Imports {
    specifiers: BTreeSet<String>,
    dynamic_imports: usize,
}

struct RuntimeCollector<'s, 'o, S> {
    source: &'s str,
    comments: Vec<(u32, u32)>,
    erased: Vec<(u32, u32)>,
    syntax: Syntax<'o, S>,
    /// Non-zero inside a decorated class, member, or parameter where
    /// `emitDecoratorMetadata` reads type annotations at runtime.
    preserve_types_depth: u32,
    imports: Imports,
}

impl<S> RuntimeCollector<'_, '_, S> {
    fn record_specifier(&mut self, lit: &StringLiteral<'_>) {
        if let Some(text) = lit.value.as_str() {
            self.imports.specifiers.insert(text.to_owned());
        } else {
            self.imports.dynamic_imports += 1;
        }
    }

    fn erase(&mut self, span: Span) {
        self.erase_range(span.start, span.end);
    }

    fn erase_range(&mut self, start: u32, end: u32) {
        if start < end {
            self.erased.push((start, end));
        }
    }

    fn skip_trivia_forward(&self, mut pos: usize) -> usize {
        let bytes = self.source.as_bytes();
        loop {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if let Some(&(_, end)) = self
                .comments
                .iter()
                .find(|&&(start, _)| start as usize == pos)
            {
                pos = end as usize;
                continue;
            }
            if let Some(ch) = self.source.get(pos..).and_then(|s| s.chars().next())
                && ch.is_whitespace()
            {
                pos += ch.len_utf8();
                continue;
            }
            return pos;
        }
    }

    fn skip_trivia_backward(&self, mut pos: usize) -> usize {
        let bytes = self.source.as_bytes();
        loop {
            while pos > 0 && bytes[pos - 1].is_ascii_whitespace() {
                pos -= 1;
            }
            if let Some(&(start, _)) = self.comments.iter().find(|&&(_, end)| end as usize == pos) {
                pos = start as usize;
                continue;
            }
            if let Some(ch) = self.source.get(..pos).and_then(|s| s.chars().next_back())
                && ch.is_whitespace()
            {
                pos -= ch.len_utf8();
                continue;
            }
            return pos;
        }
    }

    fn erase_next_byte(&mut self, after: u32, expected: u8) {
        let pos = self.skip_trivia_forward(after as usize);
        if self.source.as_bytes().get(pos) == Some(&expected) {
            self.erase_range(pos as u32, (pos + 1) as u32);
        }
    }

    /// Erases each type-only specifier in `items` together with its separating
    /// comma so that `{ type A, b }` and `{ b, type A }` both normalize to `{ b }`.
    fn erase_type_specifiers(&mut self, items: &[(Span, bool)]) {
        let mut erased_trailing: Vec<(u32, u32)> = Vec::new();
        for &(span, is_type) in items {
            if !is_type {
                continue;
            }
            let after = self.skip_trivia_forward(span.end as usize);
            if self.source.as_bytes().get(after) == Some(&b',') {
                let end = (after + 1) as u32;
                self.erase_range(span.start, end);
                erased_trailing.push((span.start, end));
            } else {
                // No trailing comma: erase the leading comma before this
                // specifier (skipping any earlier erased specifiers).
                let mut cursor = span.start as usize;
                loop {
                    cursor = self.skip_trivia_backward(cursor);
                    if let Some(&(prev_start, _)) = erased_trailing
                        .iter()
                        .find(|&&(_, prev_end)| prev_end as usize == cursor)
                    {
                        cursor = prev_start as usize;
                        continue;
                    }
                    break;
                }
                if cursor > 0 && self.source.as_bytes().get(cursor - 1) == Some(&b',') {
                    self.erase_range((cursor - 1) as u32, cursor as u32);
                }
                self.erase(span);
            }
        }
    }

    fn erase_member_prefix_modifiers(
        &mut self,
        start: u32,
        key_start: u32,
        computed: bool,
        modifiers: MemberModifiers,
    ) {
        if modifiers.accessibility.is_none() && !modifiers.readonly && !modifiers.r#override {
            return;
        }
        let end = if computed {
            let before_key = self.skip_trivia_backward(key_start as usize);
            if before_key > 0 && self.source.as_bytes().get(before_key - 1) == Some(&b'[') {
                (before_key - 1) as u32
            } else {
                key_start
            }
        } else {
            key_start
        };
        self.erase_keywords_in(start, end, |word| {
            let acc = match modifiers.accessibility {
                Some(TSAccessibility::Public) => word == "public",
                Some(TSAccessibility::Private) => word == "private",
                Some(TSAccessibility::Protected) => word == "protected",
                None => false,
            };
            acc || (modifiers.readonly && word == "readonly")
                || (modifiers.r#override && word == "override")
        });
    }

    fn erase_keywords_in(&mut self, start: u32, end: u32, mut matches: impl FnMut(&str) -> bool) {
        let mut pos = start as usize;
        let limit = end as usize;
        let bytes = self.source.as_bytes();
        while pos < limit {
            pos = self.skip_trivia_forward(pos);
            if pos >= limit {
                break;
            }
            if is_ascii_ident_byte(bytes[pos]) {
                let word_start = pos;
                while pos < limit && is_ascii_ident_byte(bytes[pos]) {
                    pos += 1;
                }
                if let Some(word) = self.source.get(word_start..pos)
                    && matches(word)
                {
                    self.erase_range(word_start as u32, pos as u32);
                }
            } else {
                pos += 1;
            }
        }
    }

    fn erase_first_keyword_before(&mut self, start: u32, end: u32, target: &str, stop_at: &str) {
        let mut pos = start as usize;
        let limit = end as usize;
        let bytes = self.source.as_bytes();
        while pos < limit {
            pos = self.skip_trivia_forward(pos);
            if pos >= limit {
                break;
            }
            if is_ascii_ident_byte(bytes[pos]) {
                let word_start = pos;
                while pos < limit && is_ascii_ident_byte(bytes[pos]) {
                    pos += 1;
                }
                if let Some(word) = self.source.get(word_start..pos) {
                    if word == stop_at {
                        return;
                    }
                    if word == target {
                        self.erase_range(word_start as u32, pos as u32);
                        return;
                    }
                }
            } else {
                pos += 1;
            }
        }
    }

    fn erase_member_key_suffix(
        &mut self,
        key_end: u32,
        computed: bool,
        optional: bool,
        definite: bool,
    ) {
        if !optional && !definite {
            return;
        }
        let mut pos = self.skip_trivia_forward(key_end as usize);
        if computed && self.source.as_bytes().get(pos) == Some(&b']') {
            pos = self.skip_trivia_forward(pos + 1);
        }
        let byte = self.source.as_bytes().get(pos);
        if (optional && byte == Some(&b'?')) || (definite && byte == Some(&b'!')) {
            self.erase_range(pos as u32, (pos + 1) as u32);
        }
    }
}

fn is_erased_declaration(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSGlobalDeclaration(_)
        | Declaration::TSExternalModuleDeclaration(_) => true,
        Declaration::TSNamespaceDeclaration(ns) => ns.declare,
        Declaration::TSEnumDeclaration(en) => en.declare && !en.r#const,
        Declaration::FunctionDeclaration(func) => func.declare || func.body.is_none(),
        Declaration::ClassDeclaration(class) => class.declare && class.decorators.is_empty(),
        Declaration::VariableDeclaration(var) => var.declare,
        Declaration::TSImportEqualsDeclaration(import) => import.import_kind.is_type(),
    }
}

fn is_erased_export_specifiers(
    kind: oxc_ast::ast::ImportOrExportKind,
    specifiers: &[oxc_ast::ast::ExportSpecifier<'_>],
) -> bool {
    kind.is_type()
        || (!specifiers.is_empty() && specifiers.iter().all(|spec| spec.export_kind.is_type()))
}

fn is_erased_default_export(declaration: &ExportDefaultDeclarationKind<'_>) -> bool {
    match declaration {
        ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
        ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
            func.declare || func.body.is_none()
        }
        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
            class.declare && class.decorators.is_empty()
        }
        _ => false,
    }
}

fn is_erased_statement(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSGlobalDeclaration(_)
        | Statement::TSNamespaceExportDeclaration(_)
        | Statement::TSExternalModuleDeclaration(_) => true,
        Statement::TSNamespaceDeclaration(ns) => ns.declare,
        Statement::TSEnumDeclaration(en) => en.declare && !en.r#const,
        Statement::FunctionDeclaration(func) => func.declare || func.body.is_none(),
        Statement::ClassDeclaration(class) => class.declare && class.decorators.is_empty(),
        Statement::VariableDeclaration(var) => var.declare,
        Statement::TSImportEqualsDeclaration(import) => import.import_kind.is_type(),
        // Only declaration-level `import type` and `export type ... from` drop
        // the module dependency; `import { type X } from './side'` keeps the
        // side-effect import in Node's native TypeScript loader.
        Statement::ImportDeclaration(import) => import.import_kind.is_type(),
        Statement::ExportDeclaration(export) => is_erased_declaration(&export.declaration),
        Statement::ExportNamedDeclaration(export) => {
            is_erased_export_specifiers(export.export_kind, &export.specifiers)
        }
        Statement::ExportFromDeclaration(export) => export.export_kind.is_type(),
        Statement::ExportAllDeclaration(export) => export.export_kind.is_type(),
        Statement::ExportDefaultDeclaration(export) => {
            is_erased_default_export(&export.declaration)
        }
        _ => false,
    }
}

impl<'a, S: Sink<'a>> Visit<'a> for RuntimeCollector<'_, '_, S> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.syntax.enter_node(kind);
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        self.syntax.leave_node(kind);
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if is_erased_statement(it) {
            self.erase(it.span());
            return;
        }
        oxc_ast_visit::walk::walk_statement(self, it);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        match it {
            Expression::TSAsExpression(inner) => {
                self.erase_range(inner.expression.span().end, inner.span.end);
                self.visit_expression(&inner.expression);
            }
            Expression::TSSatisfiesExpression(inner) => {
                self.erase_range(inner.expression.span().end, inner.span.end);
                self.visit_expression(&inner.expression);
            }
            Expression::TSNonNullExpression(inner) => {
                self.erase_range(inner.expression.span().end, inner.span.end);
                self.visit_expression(&inner.expression);
            }
            Expression::TSTypeAssertion(inner) => {
                self.erase_range(inner.span.start, inner.expression.span().start);
                self.visit_expression(&inner.expression);
            }
            Expression::TSInstantiationExpression(inner) => {
                self.erase_range(inner.expression.span().end, inner.span.end);
                self.visit_expression(&inner.expression);
            }
            Expression::ImportExpression(imp) => {
                if let Expression::StringLiteral(lit) = &imp.source {
                    self.record_specifier(lit);
                } else {
                    self.imports.dynamic_imports += 1;
                }
                oxc_ast_visit::walk::walk_expression(self, it);
            }
            Expression::CallExpression(call) => {
                if let Expression::Identifier(id) = &call.callee
                    && id.name == "require"
                {
                    match call.arguments.first().and_then(|arg| arg.as_expression()) {
                        Some(Expression::StringLiteral(lit)) => self.record_specifier(lit),
                        _ => self.imports.dynamic_imports += 1,
                    }
                }
                oxc_ast_visit::walk::walk_expression(self, it);
            }
            _ => oxc_ast_visit::walk::walk_expression(self, it),
        }
    }

    fn visit_ts_type_annotation(&mut self, it: &TSTypeAnnotation<'a>) {
        if self.preserve_types_depth > 0 {
            oxc_ast_visit::walk::walk_ts_type_annotation(self, it);
        } else {
            self.erase(it.span);
        }
    }

    fn visit_ts_type_parameter_declaration(&mut self, it: &TSTypeParameterDeclaration<'a>) {
        self.erase(it.span);
    }

    fn visit_ts_type_parameter_instantiation(&mut self, it: &TSTypeParameterInstantiation<'a>) {
        self.erase(it.span);
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.record_specifier(&it.source);
        let kind = AstKind::ImportDeclaration(self.alloc(it));
        self.enter_node(kind);
        if let Some(specs) = &it.specifiers {
            let items: Vec<(Span, bool)> = specs
                .iter()
                .map(|spec| {
                    let is_type = matches!(
                        spec,
                        ImportDeclarationSpecifier::ImportSpecifier(named)
                            if named.import_kind.is_type()
                    );
                    (spec.span(), is_type)
                })
                .collect();
            self.erase_type_specifiers(&items);
            for (spec, &(_, is_type)) in specs.iter().zip(&items) {
                if !is_type {
                    self.visit_import_declaration_specifier(spec);
                }
            }
        }
        self.visit_string_literal(&it.source);
        if let Some(with_clause) = &it.with_clause {
            self.visit_with_clause(with_clause);
        }
        self.leave_node(kind);
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        let kind = AstKind::ExportNamedDeclaration(self.alloc(it));
        self.enter_node(kind);
        let items: Vec<(Span, bool)> = it
            .specifiers
            .iter()
            .map(|spec| (spec.span, spec.export_kind.is_type()))
            .collect();
        self.erase_type_specifiers(&items);
        for (spec, &(_, is_type)) in it.specifiers.iter().zip(&items) {
            if !is_type {
                self.visit_export_specifier(spec);
            }
        }
        self.leave_node(kind);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.record_specifier(&it.source);
        let kind = AstKind::ExportFromDeclaration(self.alloc(it));
        self.enter_node(kind);
        let items: Vec<(Span, bool)> = it
            .specifiers
            .iter()
            .map(|spec| (spec.span, spec.export_kind.is_type()))
            .collect();
        self.erase_type_specifiers(&items);
        for (spec, &(_, is_type)) in it.specifiers.iter().zip(&items) {
            if !is_type {
                self.visit_export_specifier(spec);
            }
        }
        self.visit_string_literal(&it.source);
        if let Some(with_clause) = &it.with_clause {
            self.visit_with_clause(with_clause);
        }
        self.leave_node(kind);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.record_specifier(&it.source);
        oxc_ast_visit::walk::walk_export_all_declaration(self, it);
    }

    fn visit_ts_import_equals_declaration(&mut self, it: &TSImportEqualsDeclaration<'a>) {
        if let TSModuleReference::ExternalModuleReference(ext) = &it.module_reference {
            self.record_specifier(&ext.expression);
        }
        oxc_ast_visit::walk::walk_ts_import_equals_declaration(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        let kind = AstKind::Function(self.alloc(it));
        self.enter_node(kind);
        if let Some(id) = &it.id {
            self.visit_binding_identifier(id);
        }
        if let Some(type_parameters) = &it.type_parameters {
            self.erase(type_parameters.span);
        }
        if let Some(this_param) = &it.this_param {
            self.erase(this_param.span);
            if !it.params.items.is_empty() || it.params.rest.is_some() {
                self.erase_next_byte(this_param.span.end, b',');
            }
        }
        self.visit_formal_parameters(&it.params);
        if let Some(return_type) = &it.return_type {
            self.visit_ts_type_annotation(return_type);
        }
        if let Some(body) = &it.body {
            self.visit_function_body(body);
        }
        self.leave_node(kind);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if it.optional {
            self.erase_next_byte(it.pattern.span().end, b'?');
        }
        let decorated = !it.decorators.is_empty();
        if decorated {
            self.preserve_types_depth += 1;
        }
        oxc_ast_visit::walk::walk_formal_parameter(self, it);
        if decorated {
            self.preserve_types_depth -= 1;
        }
    }

    fn visit_formal_parameter_rest(&mut self, it: &FormalParameterRest<'a>) {
        let decorated = !it.decorators.is_empty();
        if decorated {
            self.preserve_types_depth += 1;
        }
        oxc_ast_visit::walk::walk_formal_parameter_rest(self, it);
        if decorated {
            self.preserve_types_depth -= 1;
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if it.definite {
            self.erase_next_byte(it.id.span().end, b'!');
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let kind = AstKind::Class(self.alloc(it));
        self.enter_node(kind);
        if it.r#abstract {
            let prefix_start = it
                .decorators
                .last()
                .map_or(it.span.start, |decorator| decorator.span.end);
            let prefix_end = it
                .id
                .as_ref()
                .map_or(it.body.span.start, |id| id.span.start);
            self.erase_first_keyword_before(prefix_start, prefix_end, "abstract", "class");
        }
        if let (Some(first), Some(last)) = (it.implements.first(), it.implements.last()) {
            let before = self.skip_trivia_backward(first.span.start as usize);
            let kw = "implements";
            if before >= kw.len() && self.source.get(before - kw.len()..before) == Some(kw) {
                self.erase_range((before - kw.len()) as u32, last.span.end);
            } else {
                self.erase_range(first.span.start, last.span.end);
            }
        }
        for decorator in &it.decorators {
            self.visit_decorator(decorator);
        }
        if let Some(id) = &it.id {
            self.visit_binding_identifier(id);
        }
        if let Some(type_parameters) = &it.type_parameters {
            self.erase(type_parameters.span);
        }
        if let Some(heritage) = &it.heritage {
            self.visit_expression(&heritage.expression);
            if let Some(type_arguments) = &heritage.type_arguments {
                self.erase(type_arguments.span);
            }
        }
        let decorated = !it.decorators.is_empty();
        if decorated {
            self.preserve_types_depth += 1;
        }
        self.visit_class_body(&it.body);
        if decorated {
            self.preserve_types_depth -= 1;
        }
        self.leave_node(kind);
    }

    fn visit_class_element(&mut self, it: &ClassElement<'a>) {
        let decorated = match it {
            ClassElement::TSIndexSignature(sig) => {
                self.erase(sig.span);
                return;
            }
            ClassElement::MethodDefinition(method)
                if method.value.body.is_none()
                    || method.r#type == MethodDefinitionType::TSAbstractMethodDefinition =>
            {
                self.erase(method.span);
                return;
            }
            ClassElement::PropertyDefinition(prop)
                if (prop.declare && prop.decorators.is_empty())
                    || prop.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition =>
            {
                self.erase(prop.span);
                return;
            }
            ClassElement::AccessorProperty(acc)
                if acc.r#type == AccessorPropertyType::TSAbstractAccessorProperty =>
            {
                self.erase(acc.span);
                return;
            }
            ClassElement::PropertyDefinition(prop) => {
                self.erase_property_ts(prop);
                !prop.decorators.is_empty()
            }
            ClassElement::MethodDefinition(method) => {
                self.erase_method_ts(method);
                !method.decorators.is_empty()
                    || method
                        .value
                        .params
                        .items
                        .iter()
                        .any(|param| !param.decorators.is_empty())
                    || method
                        .value
                        .params
                        .rest
                        .as_ref()
                        .is_some_and(|rest| !rest.decorators.is_empty())
            }
            ClassElement::AccessorProperty(acc) => {
                self.erase_accessor_ts(acc);
                !acc.decorators.is_empty()
            }
            ClassElement::StaticBlock(_) => false,
        };
        if decorated {
            self.preserve_types_depth += 1;
        }
        oxc_ast_visit::walk::walk_class_element(self, it);
        if decorated {
            self.preserve_types_depth -= 1;
        }
    }

    fn visit_jsx_expression_container(&mut self, it: &JSXExpressionContainer<'a>) {
        if matches!(
            it.expression,
            oxc_ast::ast::JSXExpression::EmptyExpression(_)
        ) {
            self.erase(it.span);
            return;
        }
        oxc_ast_visit::walk::walk_jsx_expression_container(self, it);
    }
}

#[derive(Clone, Copy)]
struct MemberModifiers {
    accessibility: Option<TSAccessibility>,
    readonly: bool,
    r#override: bool,
}

impl<S> RuntimeCollector<'_, '_, S> {
    fn erase_property_ts(&mut self, prop: &PropertyDefinition<'_>) {
        let prefix_start = prop
            .decorators
            .last()
            .map_or(prop.span.start, |decorator| decorator.span.end);
        self.erase_member_prefix_modifiers(
            prefix_start,
            prop.key.span().start,
            prop.key.is_computed(),
            MemberModifiers {
                accessibility: prop.accessibility,
                readonly: prop.readonly,
                r#override: prop.r#override,
            },
        );
        self.erase_member_key_suffix(
            prop.key.span().end,
            prop.key.is_computed(),
            prop.optional,
            prop.definite,
        );
    }

    fn erase_method_ts(&mut self, method: &MethodDefinition<'_>) {
        let prefix_start = method
            .decorators
            .last()
            .map_or(method.span.start, |decorator| decorator.span.end);
        self.erase_member_prefix_modifiers(
            prefix_start,
            method.key.span().start,
            method.key.is_computed(),
            MemberModifiers {
                accessibility: method.accessibility,
                readonly: false,
                r#override: method.r#override,
            },
        );
        self.erase_member_key_suffix(
            method.key.span().end,
            method.key.is_computed(),
            method.optional,
            false,
        );
    }

    fn erase_accessor_ts(&mut self, acc: &AccessorProperty<'_>) {
        let prefix_start = acc
            .decorators
            .last()
            .map_or(acc.span.start, |decorator| decorator.span.end);
        self.erase_member_prefix_modifiers(
            prefix_start,
            acc.key.span().start,
            acc.key.is_computed(),
            MemberModifiers {
                accessibility: acc.accessibility,
                readonly: false,
                r#override: acc.r#override,
            },
        );
        self.erase_member_key_suffix(
            acc.key.span().end,
            acc.key.is_computed(),
            false,
            acc.definite,
        );
    }
}

const fn is_ascii_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

fn merge_ranges(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if start >= end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn tokenize<'s>(
    source: &'s str,
    erased: &[(u32, u32)],
    literals: &[(u32, u32)],
    output: &mut impl Sink<'s>,
) {
    let len = source.len();
    let mut pos = 0;
    let mut erase_idx = 0;
    let mut lit_idx = 0;
    while pos < len {
        while erase_idx < erased.len() && erased[erase_idx].1 as usize <= pos {
            erase_idx += 1;
        }
        if erase_idx < erased.len() && erased[erase_idx].0 as usize <= pos {
            pos = (erased[erase_idx].1 as usize).min(len);
            continue;
        }
        while lit_idx < literals.len() && literals[lit_idx].1 as usize <= pos {
            lit_idx += 1;
        }
        if lit_idx < literals.len() && literals[lit_idx].0 as usize == pos {
            let end = (literals[lit_idx].1 as usize).min(len);
            output.token(pos, Token::Literal(&source[pos..end]));
            pos = end;
            lit_idx += 1;
            continue;
        }
        let next_erase = erased
            .get(erase_idx)
            .map_or(len, |&(start, _)| start as usize);
        let next_lit = literals
            .get(lit_idx)
            .map_or(len, |&(start, _)| start as usize);
        let chunk_end = next_erase.min(next_lit).min(len);
        tokenize_chunk(&source[pos..chunk_end], pos, output);
        pos = chunk_end;
    }
}

fn tokenize_chunk<'s>(chunk: &'s str, offset: usize, output: &mut impl Sink<'s>) {
    let bytes = chunk.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let byte = bytes[pos];
        if byte.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if byte.is_ascii_punctuation() && !matches!(byte, b'_' | b'$') {
            output.token(offset + pos, Token::Punct(byte));
            pos += 1;
            continue;
        }
        if !byte.is_ascii()
            && let Some(ch) = chunk[pos..].chars().next()
            && ch.is_whitespace()
        {
            pos += ch.len_utf8();
            continue;
        }
        let start = pos;
        while pos < bytes.len() {
            let next = bytes[pos];
            if next.is_ascii_whitespace()
                || (next.is_ascii_punctuation() && !matches!(next, b'_' | b'$'))
            {
                break;
            }
            if !next.is_ascii()
                && let Some(ch) = chunk[pos..].chars().next()
            {
                if ch.is_whitespace() {
                    break;
                }
                pos += ch.len_utf8();
            } else {
                pos += 1;
            }
        }
        output.token(offset + start, Token::Word(&chunk[start..pos]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SourceKind, parse_text};

    #[expect(
        clippy::expect_used,
        reason = "Each fixture has a statement and a value site"
    )]
    fn index(source: &str, erase: Erase) -> (AnchorFingerprint, Range<usize>) {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = parse_text(&allocator, source, SourceKind::Ts);
        assert!(!parsed.fatal_error && !parsed.diagnostics.has_errors());
        let index = TokenIndex::new(&parsed.program, erase);
        let anchor = parsed.program.body.last().expect("anchor statement").span();
        let start = source.rfind("value").expect("value site") as u32;
        let site = Span::new(start, start + 5);
        (index.fingerprint(anchor), index.token_range(anchor, site))
    }

    #[test]
    fn anchor_ignores_neighbors_and_trivia_but_keeps_literal_contents() {
        let plain = index("const x = 'a b' + value;", Erase::Trivia);
        let shifted = index("f(); const x = 'a b' /* é */ + value;", Erase::Trivia);
        assert_eq!(plain, shifted);
        assert_eq!(plain.1, 5..6);
        assert_ne!(plain.0, index("const x = 'ab' + value;", Erase::Trivia).0);
    }

    #[test]
    fn erasure_controls_both_anchor_and_site() {
        let source = "const x: number = value;";
        let plain = index("const x = value;", Erase::TriviaAndTypes);
        let typed = index(source, Erase::Trivia);
        assert_eq!(plain, index(source, Erase::TriviaAndTypes));
        assert_ne!(plain.0, typed.0);
        assert_eq!(plain.1, 3..4);
        assert_eq!(typed.1, 5..6);
    }

    #[test]
    fn line_break_after_return_changes_the_skeleton_with_equal_tokens() {
        for erase in [Erase::Trivia, Erase::TriviaAndTypes] {
            let returned = index("function f() { return value; }", erase);
            let separate = index("function f() { return\nvalue; }", erase);
            assert_eq!(returned.1, separate.1);
            assert_ne!(returned.0, separate.0);
        }
    }
}
