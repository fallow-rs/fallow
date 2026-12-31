//! Extraction of JSDoc `import(...)` type expressions and `@import` tags.

use fallow_types::extract::{ImportInfo, ImportedName};
use oxc_ast::Comment;

use crate::parse::{bare_jsdoc_tag_end, is_ident_char};

/// Scan JSDoc comments for `import('./path').Member` type expressions,
/// `typeof import('./path')` module types, and `@import` tags, and push them
/// onto `imports` as type-only imports.
///
/// JSDoc supports referencing types from other modules via `import()` expressions
/// embedded in tag annotations, e.g.:
///
/// ```js
/// /**
///  * @param foo {import('./types.js').Foo}
///  * @returns {import('./types').Bar}
///  */
/// ```
///
/// Without this scanner, the referenced export (`Foo`, `Bar`) is flagged as
/// unused because no ES `import` statement binds it. The synthesized
/// `ImportInfo` has `is_type_only: true` and an empty `local_name` so it does
/// not interfere with `compute_unused_import_bindings` (which skips imports
/// with empty local names) and does not add a cyclic-dependency edge.
///
/// All JSDoc tag contexts (`@param`, `@returns`, `@type`, `@typedef`,
/// `@callback`, etc.) use the same `{type}` annotation syntax, so scanning
/// type-bearing brace groups covers every call site without treating prose
/// examples as imports.
pub fn extract_jsdoc_import_types(
    imports: &mut Vec<ImportInfo>,
    comments: &[Comment],
    source: &str,
) {
    if comments.is_empty() {
        return;
    }

    let mut namespaces = Vec::new();
    for comment in comments {
        if !comment.is_jsdoc() {
            continue;
        }
        let content_span = comment.content_span();
        let start = content_span.start as usize;
        let end = (content_span.end as usize).min(source.len());
        if start >= end {
            continue;
        }
        let body = &source[start..end];
        scan_jsdoc_imports_in(body, imports);
        scan_jsdoc_import_tags_in(body, imports, &mut namespaces);
    }
    if !namespaces.is_empty() {
        push_jsdoc_namespace_members(imports, &namespaces, comments, source);
    }
}

/// A namespace binding from a JSDoc `@import * as ns from './mod'` tag.
pub struct JsdocNamespaceImport {
    pub local: String,
    pub source: String,
}

/// Push a type-only import for each `<ns>.<Member>` reference in the JSDoc
/// type expressions of the file, plus a side-effect import that keeps the
/// target module reachable when no member is used.
///
/// A namespace import credits every export of the target module. The binding
/// of a JSDoc `@import` tag exists only in JSDoc types, so the members that
/// the file reads are known, and only those members get credit.
fn push_jsdoc_namespace_members(
    imports: &mut Vec<ImportInfo>,
    namespaces: &[JsdocNamespaceImport],
    comments: &[Comment],
    source: &str,
) {
    let mut members: Vec<(usize, &str)> = Vec::new();
    for comment in comments.iter().filter(|comment| comment.is_jsdoc()) {
        let content_span = comment.content_span();
        let start = content_span.start as usize;
        let end = (content_span.end as usize).min(source.len());
        if start >= end {
            continue;
        }
        scan_jsdoc_namespace_members_in(&source[start..end], namespaces, &mut members);
    }
    for namespace in namespaces {
        imports.push(jsdoc_type_import(
            &namespace.source,
            ImportedName::SideEffect,
        ));
    }
    for (index, member) in members {
        imports.push(jsdoc_type_import(
            &namespaces[index].source,
            ImportedName::Named(member.to_string()),
        ));
    }
}

/// Collect each `<ns>.<Member>` reference inside a JSDoc type brace group of
/// one comment body. `members` holds `(namespace index, member)` pairs
/// without duplicates.
fn scan_jsdoc_namespace_members_in<'a>(
    body: &'a str,
    namespaces: &[JsdocNamespaceImport],
    members: &mut Vec<(usize, &'a str)>,
) {
    let bytes = body.as_bytes();
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut scanned = 0;
    let mut pos = 0;
    while pos < bytes.len() {
        let starts_ident =
            (bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_' || bytes[pos] == b'$')
                && (pos == 0
                    || !(is_ident_char(bytes[pos - 1]) || matches!(bytes[pos - 1], b'$' | b'.')));
        if !starts_ident {
            pos += 1;
            continue;
        }
        let Some((ident, after)) = take_js_identifier(&body[pos..]) else {
            pos += 1;
            continue;
        };
        let ident_pos = pos;
        pos += ident.len();
        let Some(index) = namespaces
            .iter()
            .position(|namespace| namespace.local == ident)
        else {
            continue;
        };
        let Some((member, _)) = after.strip_prefix('.').and_then(take_js_identifier) else {
            continue;
        };
        advance_jsdoc_brace_stack(bytes, &mut brace_stack, &mut scanned, ident_pos);
        if !is_inside_jsdoc_type_brace_group(bytes, ident_pos, brace_stack.last().copied()) {
            continue;
        }
        let entry = (index, member);
        if !members.contains(&entry) {
            members.push(entry);
        }
        pos += 1 + member.len();
    }
}

const JSDOC_IMPORT_TAG: &str = "@import";

/// Parse a single JSDoc comment body for TypeScript `@import` tags and push
/// each imported binding as a type-only import.
///
/// ```js
/// /** @import { Foo, Bar as Baz } from './types' */
/// /** @import * as ns from './ns' */
/// /** @import Def from './def' */
/// ```
///
/// The tag must start a JSDoc line, and its clause can continue on the next
/// lines until the module specifier or the next tag. A tag that does not parse
/// as an import clause adds no import. A namespace binding goes to
/// `namespaces` and not to `imports`, because the caller credits only the
/// members that the file reads through it.
pub fn scan_jsdoc_import_tags_in(
    body: &str,
    imports: &mut Vec<ImportInfo>,
    namespaces: &mut Vec<JsdocNamespaceImport>,
) {
    let bytes = body.as_bytes();
    let mut cursor = 0;
    while let Some(rel) = body[cursor..].find(JSDOC_IMPORT_TAG) {
        let tag_pos = cursor + rel;
        cursor = tag_pos + JSDOC_IMPORT_TAG.len();
        let starts_line = strip_jsdoc_line_prefix(line_prefix_before(bytes, tag_pos)).is_empty();
        let ends_tag = bytes
            .get(cursor)
            .is_none_or(|&b| b.is_ascii_whitespace() || b == b'{' || b == b'*');
        if !starts_line || !ends_tag {
            continue;
        }
        let clause = jsdoc_import_tag_clause(&body[cursor..]);
        let Some(parsed) = parse_jsdoc_import_clause(&clause) else {
            continue;
        };
        if let Some(local) = parsed.namespace {
            namespaces.push(JsdocNamespaceImport {
                local: local.to_string(),
                source: parsed.source.to_string(),
            });
        } else if parsed.names.is_empty() {
            imports.push(jsdoc_type_import(parsed.source, ImportedName::SideEffect));
        }
        for name in parsed.names {
            imports.push(jsdoc_type_import(parsed.source, name));
        }
    }
}

/// Join the text after an `@import` tag into one line. Continuation lines lose
/// their JSDoc `*` prefix, and the clause stops before the next tag.
fn jsdoc_import_tag_clause(rest: &str) -> String {
    let mut lines = rest.split('\n');
    let mut clause = lines.next().unwrap_or_default().to_string();
    for line in lines {
        let line = strip_jsdoc_line_prefix(line);
        if line.starts_with('@') {
            break;
        }
        clause.push(' ');
        clause.push_str(line);
    }
    clause
}

/// The bindings and the module specifier of one JSDoc `@import` clause.
struct JsdocImportClause<'a> {
    /// Default and named bindings.
    names: Vec<ImportedName>,
    /// The local name of a `* as ns` binding.
    namespace: Option<&'a str>,
    source: &'a str,
}

/// Parse `<bindings> from '<specifier>'`. Returns `None` when the clause is
/// not a valid import clause.
fn parse_jsdoc_import_clause(clause: &str) -> Option<JsdocImportClause<'_>> {
    let mut names = Vec::new();
    let mut namespace = None;
    let mut rest = clause.trim_start();
    if let Some((ident, after)) = take_js_identifier(rest)
        && ident != "from"
    {
        names.push(ImportedName::Default);
        rest = after.trim_start();
        match rest.strip_prefix(',') {
            Some(after_comma) => rest = after_comma.trim_start(),
            None => {
                return parse_jsdoc_import_from(rest).map(|source| JsdocImportClause {
                    names,
                    namespace,
                    source,
                });
            }
        }
    }
    if let Some(after_star) = rest.strip_prefix('*') {
        let after_as = after_star.trim_start().strip_prefix("as")?;
        let (local, after_ns) = take_js_identifier(after_as.trim_start())?;
        namespace = Some(local);
        rest = after_ns;
    } else if let Some(after_brace) = rest.strip_prefix('{') {
        let close = after_brace.find('}')?;
        for specifier in after_brace[..close].split(',') {
            if let Some(name) = jsdoc_import_specifier_name(specifier) {
                names.push(name);
            }
        }
        rest = &after_brace[close + 1..];
    } else if names.is_empty() {
        return None;
    }
    parse_jsdoc_import_from(rest.trim_start()).map(|source| JsdocImportClause {
        names,
        namespace,
        source,
    })
}

/// Read the imported name of one `{ ... }` entry: `A`, `A as B`, `type A`,
/// `'a-b' as B` or `default as B`.
fn jsdoc_import_specifier_name(specifier: &str) -> Option<ImportedName> {
    let specifier = specifier.trim();
    let specifier = specifier
        .strip_prefix("type")
        .filter(|after| after.starts_with(char::is_whitespace))
        .map_or(specifier, str::trim_start);
    let name = match specifier.as_bytes().first()? {
        quote @ (b'\'' | b'"') => {
            let inner = &specifier[1..];
            &inner[..inner.find(*quote as char)?]
        }
        _ => take_js_identifier(specifier)?.0,
    };
    if name == "default" {
        return Some(ImportedName::Default);
    }
    Some(ImportedName::Named(name.to_string()))
}

/// Parse `from '<specifier>'` and return the non-empty specifier.
fn parse_jsdoc_import_from(rest: &str) -> Option<&str> {
    let (keyword, after) = take_js_identifier(rest)?;
    if keyword != "from" {
        return None;
    }
    let after = after.trim_start();
    let quote = after.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let inner = &after[1..];
    let source = &inner[..inner.find(quote)?];
    (!source.is_empty()).then_some(source)
}

/// Split a leading JavaScript identifier (ASCII letters, digits, `_`, `$`)
/// from `text`.
fn take_js_identifier(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    if !bytes
        .first()
        .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_' || b == b'$')
    {
        return None;
    }
    let end = bytes
        .iter()
        .position(|&b| !(is_ident_char(b) || b == b'$'))
        .unwrap_or(bytes.len());
    Some(text.split_at(end))
}

/// Parse a single JSDoc comment body for `import('...').Member` and
/// `typeof import('...')` expressions.
///
/// Matches both single and double quoted path literals and extracts the first
/// identifier segment after `)\.` as the imported member name. Nested member
/// access (`import('./x').ns.Foo`) yields `ns` as the imported name, which is
/// correct for fallow's syntactic analysis since the resolver still adds the
/// edge to the target module.
///
/// A `typeof import('...')` without a member qualifier gives the type of the
/// whole module. Literal bracket keys (`(typeof import('./x'))['a' | 'b']`)
/// credit those keys, and every other unqualified `typeof import('...')` form
/// credits the namespace and default exports of the target module.
pub fn scan_jsdoc_imports_in(body: &str, imports: &mut Vec<ImportInfo>) {
    let bytes = body.as_bytes();
    let mut cursor = 0;
    // Brace-nesting stack (byte offsets of currently-open `{`) maintained
    // incrementally as the cursor advances, so each `import(` occurrence reuses
    // the enclosing-brace position instead of rescanning the whole prefix from
    // offset 0 (issue #1843).
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut scanned = 0;
    while let Some(rel) = body[cursor..].find("import(") {
        let import_pos = cursor + rel;
        advance_jsdoc_brace_stack(bytes, &mut brace_stack, &mut scanned, import_pos);
        let open_brace = brace_stack.last().copied();
        let typeof_info = open_brace
            .and_then(|brace| preceding_jsdoc_typeof_parens(bytes, brace + 1, import_pos));
        let expr_start = typeof_info.map_or(import_pos, |(_, start)| start);
        if !is_inside_jsdoc_type_brace_group(bytes, expr_start, open_brace) {
            cursor = import_pos + "import(".len();
            continue;
        }
        let typeof_parens = typeof_info.map(|(parens, _)| parens);
        let open = import_pos + "import(".len();
        match locate_jsdoc_import_path(body, bytes, open) {
            JsdocImportScan::Stop => break,
            JsdocImportScan::Skip(next) => {
                cursor = next;
            }
            JsdocImportScan::Found { path, after_paren } => {
                cursor =
                    resolve_jsdoc_import(body, bytes, after_paren, path, typeof_parens, imports);
            }
        }
    }
}

/// If `typeof` directly precedes `import(` inside the enclosing brace group
/// (separated by JSDoc spacing), return the count of `(` directly wrapping
/// that `typeof` expression and the byte offset where the expression starts.
fn preceding_jsdoc_typeof_parens(
    bytes: &[u8],
    min_pos: usize,
    import_pos: usize,
) -> Option<(usize, usize)> {
    let end = skip_jsdoc_spacing_back(bytes, min_pos, import_pos);
    // Require at least one separator byte so `typeofimport(` does not match.
    if end == import_pos {
        return None;
    }
    let keyword_start = end.checked_sub(b"typeof".len())?;
    if keyword_start < min_pos || &bytes[keyword_start..end] != b"typeof" {
        return None;
    }
    if keyword_start > min_pos {
        let before = bytes[keyword_start - 1];
        if is_ident_char(before) || before == b'$' {
            return None;
        }
    }
    // Count wrapping `(` before `typeof` so `(typeof import('./a'))['k']`
    // can match its closing `)` before `[`.
    let mut parens = 0;
    let mut pos = keyword_start;
    loop {
        let next = skip_jsdoc_spacing_back(bytes, min_pos, pos);
        if next > min_pos && bytes[next - 1] == b'(' {
            parens += 1;
            pos = next - 1;
        } else {
            break;
        }
    }
    Some((parens, pos))
}

/// Walk backward from `pos` (stopping at `min_pos`), skipping ASCII whitespace
/// and leading `*` markers on JSDoc continuation lines.
fn skip_jsdoc_spacing_back(bytes: &[u8], min_pos: usize, mut pos: usize) -> usize {
    while pos > min_pos {
        match bytes[pos - 1] {
            b' ' | b'\t' | b'\r' | b'\n' => pos -= 1,
            b'*' => {
                // Only treat `*` as JSDoc line decoration when preceded solely
                // by horizontal whitespace back to a newline.
                let mut line_pos = pos - 1;
                while line_pos > min_pos && matches!(bytes[line_pos - 1], b' ' | b'\t' | b'\r') {
                    line_pos -= 1;
                }
                if line_pos > min_pos && bytes[line_pos - 1] == b'\n' {
                    pos = line_pos - 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    pos
}

/// Walk forward from `pos`, skipping ASCII whitespace and leading `*` markers
/// on JSDoc continuation lines.
fn skip_jsdoc_spacing_forward(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() {
        match bytes[pos] {
            b' ' | b'\t' | b'\r' => pos += 1,
            b'\n' => {
                pos += 1;
                while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'\r') {
                    pos += 1;
                }
                if pos < bytes.len() && bytes[pos] == b'*' {
                    pos += 1;
                }
            }
            _ => break,
        }
    }
    pos
}

/// Parse an indexed access `["a"]` or `['a' | 'b']` after `typeof import(...)`
/// (with up to `max_parens` closing `)` before `[`). Returns the deduplicated
/// literal keys and the cursor just after `]`, or `None` when the index is not
/// a string literal or union of string literals.
fn parse_jsdoc_indexed_keys<'a>(
    body: &'a str,
    bytes: &[u8],
    after_paren: usize,
    max_parens: usize,
) -> Option<(Vec<&'a str>, usize)> {
    let mut pos = skip_jsdoc_spacing_forward(bytes, after_paren);
    let mut consumed_parens = 0;
    while consumed_parens < max_parens && pos < bytes.len() && bytes[pos] == b')' {
        consumed_parens += 1;
        pos = skip_jsdoc_spacing_forward(bytes, pos + 1);
    }
    if pos >= bytes.len() || bytes[pos] != b'[' {
        return None;
    }
    pos = skip_jsdoc_spacing_forward(bytes, pos + 1);
    if bytes.get(pos) == Some(&b'|') {
        pos = skip_jsdoc_spacing_forward(bytes, pos + 1);
    }
    let mut keys = Vec::new();
    loop {
        let quote = *bytes.get(pos)?;
        if quote != b'\'' && quote != b'"' {
            return None;
        }
        let key_start = pos + 1;
        let rel_close = body[key_start..].find(quote as char)?;
        let key = &body[key_start..key_start + rel_close];
        if key.is_empty() {
            return None;
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
        pos = skip_jsdoc_spacing_forward(bytes, key_start + rel_close + 1);
        match bytes.get(pos).copied() {
            Some(b'|') => {
                pos = skip_jsdoc_spacing_forward(bytes, pos + 1);
            }
            Some(b']') => return Some((keys, pos + 1)),
            _ => return None,
        }
    }
}

/// Outcome of locating the path literal and closing paren of one JSDoc
/// `import(...)` occurrence.
enum JsdocImportScan<'a> {
    /// Malformed or truncated; abandon the whole scan.
    Stop,
    /// Not a recoverable import here; resume scanning from this cursor.
    Skip(usize),
    /// A non-empty path was parsed; `after_paren` is the cursor past the `)`.
    Found { path: &'a str, after_paren: usize },
}

/// Parse the quoted path literal following `import(` at `open` and locate the
/// closing paren, returning where the caller should resume.
fn locate_jsdoc_import_path<'a>(body: &'a str, bytes: &[u8], open: usize) -> JsdocImportScan<'a> {
    if open >= bytes.len() {
        return JsdocImportScan::Stop;
    }
    let mut i = open;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return JsdocImportScan::Stop;
    }
    let quote = bytes[i];
    if quote != b'\'' && quote != b'"' {
        return JsdocImportScan::Skip(open);
    }
    let path_start = i + 1;
    let Some(rel_close) = body[path_start..].find(quote as char) else {
        return JsdocImportScan::Stop;
    };
    let path_end = path_start + rel_close;
    let path = &body[path_start..path_end];
    if path.is_empty() {
        return JsdocImportScan::Skip(path_end + 1);
    }
    let mut j = path_end + 1;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b')' {
        return JsdocImportScan::Skip(path_end + 1);
    }
    j = skip_jsdoc_spacing_forward(bytes, j + 1);
    JsdocImportScan::Found {
        path,
        after_paren: j,
    }
}

/// Resolve the imported name after the `)` (member access -> `Named`,
/// unqualified `typeof import(...)` -> indexed keys or whole-module
/// `Namespace` + `Default`, otherwise `SideEffect`), push the `ImportInfo`
/// records, and return the next scan cursor.
fn resolve_jsdoc_import(
    body: &str,
    bytes: &[u8],
    after_paren: usize,
    path: &str,
    typeof_parens: Option<usize>,
    imports: &mut Vec<ImportInfo>,
) -> usize {
    let mut j = after_paren;
    if j < bytes.len() && bytes[j] == b'.' {
        j += 1;
        let name_start = j;
        while j < bytes.len() && is_ident_char(bytes[j]) {
            j += 1;
        }
        if name_start == j {
            return after_paren;
        }
        let member = &body[name_start..j];
        imports.push(jsdoc_type_import(
            path,
            ImportedName::Named(member.to_string()),
        ));
        return j;
    }

    if let Some(max_parens) = typeof_parens {
        if let Some((keys, next_cursor)) =
            parse_jsdoc_indexed_keys(body, bytes, after_paren, max_parens)
        {
            for key in keys {
                imports.push(jsdoc_type_import(
                    path,
                    ImportedName::Named(key.to_string()),
                ));
            }
            return next_cursor;
        }
        // The namespace record credits each named export, and the default
        // record credits the default export, matching TypeScript's
        // `typeof import(...)` whole-module use in `import_type_uses`.
        imports.push(jsdoc_type_import(path, ImportedName::Namespace).with_type_only_star(true));
        imports.push(jsdoc_type_import(path, ImportedName::Default).with_type_only_star(true));
        return after_paren;
    }

    imports.push(jsdoc_type_import(path, ImportedName::SideEffect));
    after_paren
}

/// Build a type-only `ImportInfo` for a JSDoc `import('...')` reference or
/// `@import` tag. Spans are defaulted because JSDoc imports carry no real
/// source position.
fn jsdoc_type_import(source: &str, imported_name: ImportedName) -> ImportInfo {
    ImportInfo::new(source.to_string(), imported_name, String::new())
        .with_type_only(true)
        .with_jsdoc(true)
}

/// Returns true when byte index `pos` falls inside a JSDoc type-expression
/// brace group. Prose examples can contain ordinary JavaScript braces, so the
/// enclosing brace must be tied to a JSDoc type tag. `open_brace` is the
/// innermost enclosing `{` offset (or `None` when `pos` is at brace depth zero),
/// supplied by the caller's incrementally-maintained brace stack.
fn is_inside_jsdoc_type_brace_group(body: &[u8], pos: usize, open_brace: Option<usize>) -> bool {
    let Some(open_brace) = open_brace else {
        return false;
    };

    let prefix = line_prefix_before(body, open_brace);
    if jsdoc_line_prefix_has_type_tag(prefix) {
        return true;
    }

    strip_jsdoc_line_prefix(prefix).is_empty()
        && preceding_jsdoc_line_has_type_tag(body, open_brace)
        && has_only_jsdoc_spacing_between(body, open_brace + 1, pos)
}

/// Advance the incrementally-maintained JSDoc brace stack from `*scanned` up to
/// (but not including) `up_to`, pushing the offset of every `{` and popping on
/// every `}`. Afterwards `stack.last()` is the innermost enclosing brace of
/// `up_to`, identical to a fresh scan of `body[..up_to]` but amortized across
/// every `import(` occurrence in the comment (issue #1843).
///
/// `up_to` must not regress (the caller's `import(` cursor only moves forward);
/// a non-advancing call is a no-op.
pub fn advance_jsdoc_brace_stack(
    body: &[u8],
    stack: &mut Vec<usize>,
    scanned: &mut usize,
    up_to: usize,
) {
    let up_to = up_to.min(body.len());
    while *scanned < up_to {
        match body[*scanned] {
            b'{' => stack.push(*scanned),
            b'}' => {
                stack.pop();
            }
            _ => {}
        }
        *scanned += 1;
    }
}

fn line_prefix_before(body: &[u8], pos: usize) -> &str {
    let start = body[..pos]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |idx| idx + 1);
    std::str::from_utf8(&body[start..pos]).unwrap_or_default()
}

fn strip_jsdoc_line_prefix(prefix: &str) -> &str {
    let trimmed = prefix.trim_start();
    trimmed
        .strip_prefix('*')
        .map_or(trimmed, |rest| rest.trim_start())
}

fn jsdoc_line_prefix_has_type_tag(prefix: &str) -> bool {
    const TYPE_TAGS: [&str; 17] = [
        "@arg",
        "@argument",
        "@augments",
        "@callback",
        "@enum",
        "@extends",
        "@implements",
        "@param",
        "@property",
        "@prop",
        "@return",
        "@returns",
        "@satisfies",
        "@template",
        "@this",
        "@type",
        "@typedef",
    ];

    let prefix = strip_jsdoc_line_prefix(prefix);
    TYPE_TAGS
        .iter()
        .any(|tag| bare_jsdoc_tag_end(prefix, tag).is_some())
}

fn preceding_jsdoc_line_has_type_tag(body: &[u8], pos: usize) -> bool {
    let Some(line_end) = body[..pos].iter().rposition(|&b| b == b'\n') else {
        return false;
    };

    let line_start = body[..line_end]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |idx| idx + 1);

    std::str::from_utf8(&body[line_start..line_end]).is_ok_and(jsdoc_line_prefix_has_type_tag)
}

fn has_only_jsdoc_spacing_between(body: &[u8], start: usize, end: usize) -> bool {
    let mut at_line_start = true;
    let mut i = start.min(body.len());
    let end = end.min(body.len());
    while i < end {
        match body[i] {
            b'\n' => {
                at_line_start = true;
                i += 1;
            }
            b'\r' | b'\t' | b' ' => {
                i += 1;
            }
            b'*' if at_line_start => {
                at_line_start = false;
                i += 1;
            }
            _ => return false,
        }
    }
    true
}
