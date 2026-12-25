//! Oxc-comment-aware TypeScript fragment normalization, reference collection,
//! and CommonJS export detection.

use std::collections::BTreeSet;

use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, CallExpression, Comment, Expression, Program,
    TSImportType, TSType, TSTypeName, TSTypeParameterDeclaration, TSTypeQuery, TSTypeQueryExprName,
    TSTypeReference,
};
use oxc_ast_visit::Visit;
use oxc_span::Span;
use rustc_hash::FxHashSet;
use xxhash_rust::xxh3::xxh3_64;

/// Built-in TypeScript and JavaScript type names that never refer to a local
/// or imported user declaration.
const BUILTIN_TYPE_NAMES: &[&str] = &[
    "Array",
    "ArrayBuffer",
    "ArrayLike",
    "Awaited",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "Buffer",
    "Capitalize",
    "ConstructorParameters",
    "DataView",
    "Date",
    "Error",
    "Exclude",
    "Extract",
    "Float32Array",
    "Float64Array",
    "Function",
    "InstanceType",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Iterable",
    "IterableIterator",
    "Iterator",
    "Lowercase",
    "Map",
    "NoInfer",
    "NonNullable",
    "Number",
    "Object",
    "Omit",
    "OmitThisParameter",
    "Parameters",
    "Partial",
    "Pick",
    "Promise",
    "PromiseLike",
    "Readonly",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "RegExp",
    "Required",
    "ReturnType",
    "Set",
    "String",
    "Symbol",
    "ThisParameterType",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Uncapitalize",
    "Uppercase",
    "WeakMap",
    "WeakSet",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Str(String),
    Punct(String),
    Newline,
}

/// Remove only the comment byte ranges produced by Oxc's lexer, replacing each
/// comment with a space so adjacent tokens never merge and regex literals
/// containing `//` are untouched.
pub(super) fn strip_oxc_comments(source: &str, span: Span, comments: &[Comment]) -> String {
    let start = span.start as usize;
    let end = (span.end as usize).min(source.len());
    if start >= end {
        return String::new();
    }
    let mut out = String::with_capacity(end - start);
    let mut cursor = start;
    for comment in comments {
        let c_start = comment.span.start as usize;
        let c_end = comment.span.end as usize;
        if c_end <= start {
            continue;
        }
        if c_start >= end {
            break;
        }
        let clipped_start = c_start.max(cursor);
        let clipped_end = c_end.min(end);
        if clipped_start > cursor {
            out.push_str(&source[cursor..clipped_start]);
        }
        out.push(' ');
        cursor = clipped_end;
    }
    if cursor < end {
        out.push_str(&source[cursor..end]);
    }
    out
}

/// Hash the comment-stripped, whitespace-normalized tokens of `span` using Oxc
/// comment spans so regex literals containing `//` are hashed accurately.
pub(super) fn span_tokens_hash(source: &str, span: Span, comments: &[Comment]) -> u64 {
    let stripped = strip_oxc_comments(source, span, comments);
    let mut buf = Vec::with_capacity(stripped.len());
    for tok in lex_stripped(&stripped, false) {
        buf.push(0);
        match tok {
            Tok::Word(s) | Tok::Str(s) | Tok::Punct(s) => buf.extend_from_slice(s.as_bytes()),
            Tok::Newline => {}
        }
    }
    xxh3_64(&buf)
}

/// Normalize a TypeScript signature fragment: strip Oxc comments, unify single
/// and double quotes, drop leading union/intersection bars, normalize member
/// separators inside `{ ... }` to `;`, and drop trailing commas/semicolons.
pub(super) fn normalize_ts_span(source: &str, span: Span, comments: &[Comment]) -> String {
    let stripped = strip_oxc_comments(source, span, comments);
    normalize_stripped_ts(&stripped)
}

/// Normalize a comment-free TypeScript fragment string.
pub(super) fn normalize_stripped_ts(input: &str) -> String {
    let raw = lex_stripped(input, true);
    let canonical = canonicalize_ts_tokens(&raw);
    let mut out = String::new();
    for (idx, tok) in canonical.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|i| canonical.get(i));
        if let Some(prev) = prev
            && needs_space(prev, tok)
        {
            out.push(' ');
        }
        match tok {
            Tok::Word(w) | Tok::Str(w) | Tok::Punct(w) => out.push_str(w),
            Tok::Newline => {}
        }
    }
    out
}

fn canonicalize_ts_tokens(raw: &[Tok]) -> Vec<Tok> {
    let no_nl = normalize_member_separators(raw);
    strip_edge_punctuation(&no_nl)
}

fn normalize_member_separators(raw: &[Tok]) -> Vec<Tok> {
    let mut no_nl: Vec<Tok> = Vec::with_capacity(raw.len());
    let mut brace_depth: usize = 0;

    for (idx, tok) in raw.iter().enumerate() {
        match tok {
            Tok::Newline => {
                // Convert newline between interface/type-literal members into `;`.
                if brace_depth > 0
                    && no_nl.last().is_some_and(ends_member)
                    && next_non_newline(raw, idx + 1).is_some_and(starts_member)
                {
                    no_nl.push(Tok::Punct(";".to_string()));
                }
            }
            Tok::Punct(p) if p == "{" => {
                brace_depth += 1;
                no_nl.push(tok.clone());
            }
            Tok::Punct(p) if p == "}" => {
                brace_depth = brace_depth.saturating_sub(1);
                no_nl.push(tok.clone());
            }
            Tok::Punct(p) if p == "," && brace_depth > 0 => {
                let before_close = matches!(
                    next_non_newline(raw, idx + 1),
                    Some(Tok::Punct(n)) if n == "}"
                );
                let sep = if before_close { "," } else { ";" };
                no_nl.push(Tok::Punct(sep.to_string()));
            }
            _ => no_nl.push(tok.clone()),
        }
    }
    no_nl
}

fn strip_edge_punctuation(no_nl: &[Tok]) -> Vec<Tok> {
    let mut out = Vec::with_capacity(no_nl.len());
    for (idx, tok) in no_nl.iter().enumerate() {
        let next = no_nl.get(idx + 1);
        let prev = out.last();
        if is_leading_union_or_intersection(tok, prev) || is_trailing_separator(tok, next) {
            continue;
        }
        out.push(tok.clone());
    }
    out
}

fn is_leading_union_or_intersection(tok: &Tok, prev: Option<&Tok>) -> bool {
    matches!(tok, Tok::Punct(p) if p == "|" || p == "&")
        && match prev {
            None => true,
            Some(Tok::Punct(s)) => {
                matches!(s.as_str(), "=" | "(" | ":" | "=>" | "<" | "," | "{" | ";")
            }
            _ => false,
        }
}

fn is_trailing_separator(tok: &Tok, next: Option<&Tok>) -> bool {
    matches!(tok, Tok::Punct(p) if p == "," || p == ";")
        && matches!(next, Some(Tok::Punct(n)) if matches!(n.as_str(), "}" | ")" | "]" | ">"))
}

fn next_non_newline(tokens: &[Tok], mut idx: usize) -> Option<&Tok> {
    while idx < tokens.len() {
        if tokens[idx] != Tok::Newline {
            return Some(&tokens[idx]);
        }
        idx += 1;
    }
    None
}

fn ends_member(tok: &Tok) -> bool {
    matches!(tok, Tok::Word(_) | Tok::Str(_))
        || matches!(tok, Tok::Punct(p) if matches!(p.as_str(), ")" | "]" | "}" | ">"))
}

fn starts_member(tok: &Tok) -> bool {
    matches!(tok, Tok::Word(_) | Tok::Str(_))
        || matches!(tok, Tok::Punct(p) if matches!(p.as_str(), "[" | "("))
}

fn lex_stripped(input: &str, track_newlines: bool) -> Vec<Tok> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            if track_newlines {
                tokens.push(Tok::Newline);
            }
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' || b == b'`' {
            let (lit, next_i) = scan_string_literal(input, i);
            tokens.push(Tok::Str(lit));
            i = next_i;
            continue;
        }
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'$'
                    || bytes[i] >= 0x80)
            {
                i += 1;
            }
            tokens.push(Tok::Word(input[start..i].to_string()));
            continue;
        }
        let rest = &input[i..];
        let multi = [
            "...", "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.",
        ];
        if let Some(op) = multi.iter().find(|op| rest.starts_with(**op)) {
            tokens.push(Tok::Punct((*op).to_string()));
            i += op.len();
            continue;
        }
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        tokens.push(Tok::Punct(input[i..i + ch_len].to_string()));
        i += ch_len;
    }

    tokens
}

fn scan_string_literal(input: &str, start: usize) -> (String, usize) {
    let bytes = input.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
        } else if bytes[i] == quote {
            i += 1;
            break;
        } else {
            i += 1;
        }
    }
    let raw = &input[start..i];
    if quote == b'\'' && raw.len() >= 2 && raw.ends_with('\'') {
        (normalize_single_quoted(&raw[1..raw.len() - 1]), i)
    } else {
        (raw.to_string(), i)
    }
}

fn normalize_single_quoted(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len() + 2);
    out.push('"');
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\'') => {
                    chars.next();
                    out.push('\'');
                }
                Some(next) => {
                    chars.next();
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else if ch == '"' {
            out.push_str("\\\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

fn needs_space(prev: &Tok, next: &Tok) -> bool {
    match (prev, next) {
        (Tok::Word(_) | Tok::Str(_), Tok::Word(_) | Tok::Str(_)) => true,
        (Tok::Punct(p), _)
            if matches!(p.as_str(), "," | ";" | ":" | "=>" | "=" | "|" | "&" | "{") =>
        {
            true
        }
        (_, Tok::Punct(n)) if matches!(n.as_str(), "=>" | "=" | "|" | "&" | "{" | "}") => {
            !matches!(prev, Tok::Punct(p) if p == "{")
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Type, value, and import-type reference collection
// ---------------------------------------------------------------------------

/// Type and value references collected from a signature.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SignatureRefs {
    /// Referenced type identifiers (excluding own generics and built-ins).
    pub(super) types: BTreeSet<String>,
    /// Value identifiers referenced by `typeof X` or enum member initializers.
    pub(super) values: BTreeSet<String>,
    /// Specifiers from inline `import("./t").T` type expressions.
    pub(super) import_type_specifiers: BTreeSet<String>,
}

impl SignatureRefs {
    pub(super) fn extend(&mut self, other: Self) {
        self.types.extend(other.types);
        self.values.extend(other.values);
        self.import_type_specifiers
            .extend(other.import_type_specifiers);
    }
}

struct TypeRefCollector<'a, 'b> {
    own_generics: &'a FxHashSet<&'b str>,
    refs: &'a mut SignatureRefs,
}

impl<'a> Visit<'a> for TypeRefCollector<'_, '_> {
    fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
        collect_ts_type_name(&it.type_name, self.own_generics, self.refs);
        oxc_ast_visit::walk::walk_ts_type_reference(self, it);
    }

    fn visit_ts_type_query(&mut self, it: &TSTypeQuery<'a>) {
        match &it.expr_name {
            TSTypeQueryExprName::IdentifierReference(id) => {
                self.refs.values.insert(id.name.to_string());
            }
            TSTypeQueryExprName::QualifiedName(q) => {
                collect_ts_type_name_as_value(&q.left, self.refs);
            }
            TSTypeQueryExprName::TSImportType(imp) => {
                record_import_type(imp, self.refs);
            }
            TSTypeQueryExprName::ThisExpression(_) => {}
        }
        oxc_ast_visit::walk::walk_ts_type_query(self, it);
    }

    fn visit_ts_import_type(&mut self, it: &TSImportType<'a>) {
        record_import_type(it, self.refs);
        oxc_ast_visit::walk::walk_ts_import_type(self, it);
    }
}

fn record_import_type(imp: &TSImportType<'_>, refs: &mut SignatureRefs) {
    if let Some(spec) = imp.source.value.as_str() {
        refs.import_type_specifiers.insert(spec.to_string());
    }
}

fn collect_ts_type_name_as_value(name: &TSTypeName<'_>, refs: &mut SignatureRefs) {
    match name {
        TSTypeName::IdentifierReference(id) => {
            refs.values.insert(id.name.to_string());
        }
        TSTypeName::QualifiedName(q) => collect_ts_type_name_as_value(&q.left, refs),
        TSTypeName::ThisExpression(_) => {}
    }
}

pub(super) fn collect_type_refs(
    ty: &TSType<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_type(ty);
}

pub(super) fn collect_type_refs_from_type_params(
    tp: &TSTypeParameterDeclaration<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_type_parameter_declaration(tp);
}

pub(super) fn collect_type_refs_from_signature(
    sig: &oxc_ast::ast::TSSignature<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_signature(sig);
}

pub(super) fn collect_type_refs_from_index_sig(
    sig: &oxc_ast::ast::TSIndexSignature<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_index_signature(sig);
}

pub(super) fn collect_ts_type_name(
    name: &TSTypeName<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    match name {
        TSTypeName::IdentifierReference(id) => {
            record_type_name(id.name.as_str(), own_generics, refs);
        }
        TSTypeName::QualifiedName(q) => {
            collect_ts_type_name(&q.left, own_generics, refs);
        }
        TSTypeName::ThisExpression(_) => {}
    }
}

pub(super) fn record_type_name(
    name: &str,
    own_generics: &FxHashSet<&str>,
    refs: &mut SignatureRefs,
) {
    if !own_generics.contains(name) && BUILTIN_TYPE_NAMES.binary_search(&name).is_err() {
        refs.types.insert(name.to_string());
    }
}

/// Collect all identifier references inside an expression or function body
/// (used for unannotated inferred exports and enum member initializers).
pub(super) fn collect_expr_ident_refs(expr: &Expression<'_>, out: &mut BTreeSet<String>) {
    struct IdentCollector<'a>(&'a mut BTreeSet<String>);
    impl<'a> Visit<'a> for IdentCollector<'_> {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            self.0.insert(it.name.to_string());
        }
    }
    IdentCollector(out).visit_expression(expr);
}

/// Collect all identifier references inside a function body.
pub(super) fn collect_body_ident_refs(
    body: &oxc_ast::ast::FunctionBody<'_>,
    out: &mut BTreeSet<String>,
) {
    struct IdentCollector<'a>(&'a mut BTreeSet<String>);
    impl<'a> Visit<'a> for IdentCollector<'_> {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            self.0.insert(it.name.to_string());
        }
    }
    IdentCollector(out).visit_function_body(body);
}

/// Detect whether `body` assigns to any `this.<prop>` field.
pub(super) fn has_this_property_assignment(body: &oxc_ast::ast::FunctionBody<'_>) -> bool {
    struct ThisFieldFinder(bool);
    impl<'a> Visit<'a> for ThisFieldFinder {
        fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
            if matches!(
                &it.left,
                AssignmentTarget::StaticMemberExpression(m) if matches!(m.object, Expression::ThisExpression(_))
            ) || matches!(
                &it.left,
                AssignmentTarget::ComputedMemberExpression(m) if matches!(m.object, Expression::ThisExpression(_))
            ) {
                self.0 = true;
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, it);
        }
    }
    let mut finder = ThisFieldFinder(false);
    finder.visit_function_body(body);
    finder.0
}

/// Detect any CommonJS export pattern anywhere in `program`: `module.exports =`,
/// `exports.x =`, `exports["x"] =`, `Object.defineProperty(exports, ...)`, or
/// nested `const f = module.exports = ...`.
pub(super) fn program_has_cjs_exports(program: &Program<'_>) -> bool {
    struct CjsFinder(bool);
    impl<'a> Visit<'a> for CjsFinder {
        fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
            if is_cjs_assignment_target(&it.left) {
                self.0 = true;
                return;
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, it);
        }

        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            if is_cjs_define_property(it) {
                self.0 = true;
                return;
            }
            oxc_ast_visit::walk::walk_call_expression(self, it);
        }
    }
    let mut finder = CjsFinder(false);
    finder.visit_program(program);
    finder.0
}

fn is_cjs_assignment_target(target: &AssignmentTarget<'_>) -> bool {
    match target {
        AssignmentTarget::StaticMemberExpression(m) => {
            is_exports_or_module_exports(&m.object, Some(m.property.name.as_str()))
        }
        AssignmentTarget::ComputedMemberExpression(m) => {
            is_exports_or_module_exports(&m.object, None)
        }
        _ => false,
    }
}

fn is_exports_or_module_exports(obj: &Expression<'_>, prop: Option<&str>) -> bool {
    match obj {
        Expression::Identifier(id) => {
            id.name == "exports" || (id.name == "module" && prop == Some("exports"))
        }
        Expression::StaticMemberExpression(inner) => {
            matches!(&inner.object, Expression::Identifier(id) if id.name == "module")
                && inner.property.name == "exports"
        }
        _ => false,
    }
}

fn is_cjs_define_property(call: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(callee) = &call.callee else {
        return false;
    };
    let is_obj_define = matches!(&callee.object, Expression::Identifier(id) if id.name == "Object")
        && matches!(
            callee.property.name.as_str(),
            "defineProperty" | "defineProperties" | "assign"
        );
    if !is_obj_define {
        return false;
    }
    call.arguments
        .first()
        .and_then(|arg| arg.as_expression())
        .is_some_and(|expr| is_exports_or_module_exports(expr, None))
}

/// Span helper for `Span` covering the entire source string.
pub(super) fn full_source_span(source: &str) -> Span {
    Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX))
}
