//! Structural and token comparison of two versions of a file after erasing
//! TypeScript type-only syntax and comments.
//!
//! Two texts compare equal only when they have the same runtime AST skeleton
//! and the same non-erased runtime tokens. Non-erasable TypeScript syntax
//! (non-ambient enums, non-ambient namespaces, constructor parameter
//! properties, `export =`, and value `import =`) stays in both outputs, so any
//! edit to runtime code compares unequal.

use std::collections::BTreeSet;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    AccessorProperty, AccessorPropertyType, Class, ClassElement, Declaration, ExportAllDeclaration,
    ExportDefaultDeclarationKind, ExportFromDeclaration, ExportNamedDeclaration, Expression,
    FormalParameter, FormalParameterRest, Function, ImportDeclaration, ImportDeclarationSpecifier,
    JSXExpressionContainer, JSXText, MethodDefinition, MethodDefinitionType, Program,
    PropertyDefinition, PropertyDefinitionType, RegExpLiteral, Statement, StringLiteral,
    TSAccessibility, TSImportEqualsDeclaration, TSModuleReference, TSTypeAnnotation,
    TSTypeParameterDeclaration, TSTypeParameterInstantiation, TemplateElement, VariableDeclarator,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{SourceKind, parse_text};

/// Outcome of comparing two versions of a file after erasing comments and
/// erasable TypeScript syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeComparison {
    /// True when both versions have the same external-module status, runtime
    /// AST skeleton, and runtime tokens.
    pub same_runtime: bool,
    /// True when `patched` introduces a runtime module specifier (`import`,
    /// `export ... from`, `import = require(...)`, or dynamic `import()` /
    /// `require()`) that was not present in `original`, so the original static
    /// import graph may not cover the patched file's dependencies.
    pub adds_module_specifier: bool,
}

/// Compares `original` and `patched` as `kind` after erasing non-pragma
/// comments and erasable TypeScript syntax.
#[must_use]
pub fn compare_runtime(original: &str, patched: &str, kind: SourceKind) -> RuntimeComparison {
    let alloc_a = oxc_allocator::Allocator::default();
    let parsed_a = parse_text(&alloc_a, original, kind);
    if parsed_a.fatal_error || parsed_a.diagnostics.has_errors() {
        return RuntimeComparison {
            same_runtime: false,
            adds_module_specifier: true,
        };
    }
    let alloc_b = oxc_allocator::Allocator::default();
    let parsed_b = parse_text(&alloc_b, patched, kind);
    if parsed_b.fatal_error || parsed_b.diagnostics.has_errors() {
        return RuntimeComparison {
            same_runtime: false,
            adds_module_specifier: true,
        };
    }
    let fp_a = fingerprint(original, &parsed_a.program);
    let fp_b = fingerprint(patched, &parsed_b.program);
    let adds_module_specifier = fp_b.dynamic_imports > fp_a.dynamic_imports
        || fp_b
            .specifiers
            .iter()
            .any(|spec| !fp_a.specifiers.contains(spec));
    RuntimeComparison {
        same_runtime: fp_a.is_module == fp_b.is_module
            && fp_a.skeleton == fp_b.skeleton
            && fp_a.tokens == fp_b.tokens,
        adds_module_specifier,
    }
}

/// True when `original` and `patched` both parse as `kind` and have the same
/// external-module status, runtime AST skeleton, and runtime tokens after
/// erasing non-pragma comments and erasable TypeScript syntax.
///
/// Source reflection such as `Function.prototype.toString()` over comments or
/// whitespace is outside this guarantee.
///
/// Returns `false` when either text fails to parse or when any runtime token,
/// JSX pragma comment, decorator metadata input, ambient `const enum`,
/// module-loading import/export, external-module status, or runtime AST node
/// differs.
#[must_use]
pub fn same_runtime(original: &str, patched: &str, kind: SourceKind) -> bool {
    compare_runtime(original, patched, kind).same_runtime
}

struct RuntimeFingerprint<'s> {
    is_module: bool,
    skeleton: Vec<u16>,
    tokens: Vec<Token<'s>>,
    specifiers: BTreeSet<String>,
    dynamic_imports: usize,
}

#[derive(PartialEq, Eq)]
enum Token<'s> {
    Literal(&'s str),
    Word(&'s str),
    Punct(u8),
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

fn fingerprint<'s>(source: &'s str, program: &Program<'_>) -> RuntimeFingerprint<'s> {
    let mut comments = Vec::new();
    let mut pragma_literals = Vec::new();
    for comment in &program.comments {
        let range = (comment.span.start, comment.span.end);
        let text = source
            .get(range.0 as usize..range.1 as usize)
            .unwrap_or_default();
        if is_pragma_comment(text) {
            pragma_literals.push(range);
        } else {
            comments.push(range);
        }
    }
    let mut collector = RuntimeCollector {
        source,
        erased: comments.clone(),
        comments,
        literals: pragma_literals,
        skeleton: Vec::new(),
        preserve_types_depth: 0,
        specifiers: BTreeSet::new(),
        dynamic_imports: 0,
    };
    collector.visit_program(program);
    let erased = merge_ranges(collector.erased);
    let mut literals = collector.literals;
    literals.sort_unstable();
    let tokens = tokenize(source, &erased, &literals);
    RuntimeFingerprint {
        is_module: is_external_module(program),
        skeleton: collector.skeleton,
        tokens,
        specifiers: collector.specifiers,
        dynamic_imports: collector.dynamic_imports,
    }
}

struct RuntimeCollector<'s> {
    source: &'s str,
    comments: Vec<(u32, u32)>,
    erased: Vec<(u32, u32)>,
    literals: Vec<(u32, u32)>,
    skeleton: Vec<u16>,
    /// Non-zero inside a decorated class, member, or parameter where
    /// `emitDecoratorMetadata` reads type annotations at runtime.
    preserve_types_depth: u32,
    specifiers: BTreeSet<String>,
    dynamic_imports: usize,
}

impl RuntimeCollector<'_> {
    fn record_specifier(&mut self, lit: &StringLiteral<'_>) {
        if let Some(text) = lit.value.as_str() {
            self.specifiers.insert(text.to_owned());
        } else {
            self.dynamic_imports += 1;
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

impl<'a> Visit<'a> for RuntimeCollector<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.skeleton.push(u16::from(kind.ty() as u8));
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        self.skeleton.push(LEAVE_BIT | u16::from(kind.ty() as u8));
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
                    self.dynamic_imports += 1;
                }
                oxc_ast_visit::walk::walk_expression(self, it);
            }
            Expression::CallExpression(call) => {
                if let Expression::Identifier(id) = &call.callee
                    && id.name == "require"
                {
                    match call.arguments.first().and_then(|arg| arg.as_expression()) {
                        Some(Expression::StringLiteral(lit)) => self.record_specifier(lit),
                        _ => self.dynamic_imports += 1,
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
        self.skeleton
            .push(u16::from(oxc_ast::AstType::ImportDeclaration as u8));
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
        self.skeleton
            .push(LEAVE_BIT | u16::from(oxc_ast::AstType::ImportDeclaration as u8));
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        self.skeleton
            .push(u16::from(oxc_ast::AstType::ExportNamedDeclaration as u8));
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
        self.skeleton
            .push(LEAVE_BIT | u16::from(oxc_ast::AstType::ExportNamedDeclaration as u8));
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.record_specifier(&it.source);
        self.skeleton
            .push(u16::from(oxc_ast::AstType::ExportFromDeclaration as u8));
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
        self.skeleton
            .push(LEAVE_BIT | u16::from(oxc_ast::AstType::ExportFromDeclaration as u8));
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
        self.skeleton
            .push(u16::from(oxc_ast::AstType::Function as u8));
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
        self.skeleton
            .push(LEAVE_BIT | u16::from(oxc_ast::AstType::Function as u8));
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
        self.skeleton.push(u16::from(oxc_ast::AstType::Class as u8));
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
        self.skeleton
            .push(LEAVE_BIT | u16::from(oxc_ast::AstType::Class as u8));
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

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.literals.push((it.span.start, it.span.end));
        oxc_ast_visit::walk::walk_string_literal(self, it);
    }

    fn visit_template_element(&mut self, it: &TemplateElement<'a>) {
        self.literals.push((it.span.start, it.span.end));
        oxc_ast_visit::walk::walk_template_element(self, it);
    }

    fn visit_reg_exp_literal(&mut self, it: &RegExpLiteral<'a>) {
        self.literals.push((it.span.start, it.span.end));
        oxc_ast_visit::walk::walk_reg_exp_literal(self, it);
    }

    fn visit_jsx_text(&mut self, it: &JSXText<'a>) {
        self.literals.push((it.span.start, it.span.end));
        oxc_ast_visit::walk::walk_jsx_text(self, it);
    }
}

#[derive(Clone, Copy)]
struct MemberModifiers {
    accessibility: Option<TSAccessibility>,
    readonly: bool,
    r#override: bool,
}

impl RuntimeCollector<'_> {
    fn erase_property_ts(&mut self, prop: &PropertyDefinition<'_>) {
        let prefix_start = prop
            .decorators
            .last()
            .map_or(prop.span.start, |decorator| decorator.span.end);
        self.erase_member_prefix_modifiers(
            prefix_start,
            prop.key.span().start,
            prop.computed,
            MemberModifiers {
                accessibility: prop.accessibility,
                readonly: prop.readonly,
                r#override: prop.r#override,
            },
        );
        self.erase_member_key_suffix(
            prop.key.span().end,
            prop.computed,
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
            method.computed,
            MemberModifiers {
                accessibility: method.accessibility,
                readonly: false,
                r#override: method.r#override,
            },
        );
        self.erase_member_key_suffix(
            method.key.span().end,
            method.computed,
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
            acc.computed,
            MemberModifiers {
                accessibility: acc.accessibility,
                readonly: false,
                r#override: acc.r#override,
            },
        );
        self.erase_member_key_suffix(acc.key.span().end, acc.computed, false, acc.definite);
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

fn tokenize<'s>(source: &'s str, erased: &[(u32, u32)], literals: &[(u32, u32)]) -> Vec<Token<'s>> {
    let mut tokens = Vec::new();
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
            tokens.push(Token::Literal(&source[pos..end]));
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
        tokenize_chunk(&source[pos..chunk_end], &mut tokens);
        pos = chunk_end;
    }
    tokens
}

fn tokenize_chunk<'s>(chunk: &'s str, tokens: &mut Vec<Token<'s>>) {
    let bytes = chunk.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let byte = bytes[pos];
        if byte.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if byte.is_ascii_punctuation() && !matches!(byte, b'_' | b'$') {
            tokens.push(Token::Punct(byte));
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
        tokens.push(Token::Word(&chunk[start..pos]));
    }
}
