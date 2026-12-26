//! Lightweight, language-aware lexical scanner for non-JS client files.
//!
//! Skips comments and string/char literals using a compact per-extension
//! bitmask profile and emits normalized identifier tokens matching OpenAPI
//! operation IDs without any foreign-language AST parser.

use std::path::Path;

use rustc_hash::FxHashSet;

use super::normalize_operation_key;

fallow_types::flag_set! {
    /// Language-aware lexical rules selected by client file extension.
    struct LexProfile {
        /// `//` starts a line comment.
        SLASH_LINE_COMMENT,
        /// `/* ... */` block comments are supported.
        BLOCK_COMMENT,
        /// `/* ... */` block comments nest (Swift, Rust, Kotlin, Scala, Dart).
        NESTED_BLOCK_COMMENT,
        /// `#` starts a line comment (Python, Ruby, Shell, PHP, YAML, TOML).
        HASH_LINE_COMMENT,
        /// Backtick raw strings `` `...` `` (Go).
        BACKTICK_RAW_STRING,
        /// Rust raw strings `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`.
        RUST_RAW_STRING,
        /// Swift extended string delimiters `#"..."#`, `#"""..."""#`.
        SWIFT_EXTENDED_STRING,
        /// Single-quoted char literals `'x'`, `'"'`, `'\''`.
        CHAR_LITERAL,
        /// Single-quoted strings `'...'` and `'''...'''`.
        SINGLE_QUOTED_STRING,
        /// Regular `"..."` strings may span multiple lines (Rust, PHP).
        MULTILINE_DOUBLE_QUOTE,
        /// Triple-quoted `"""..."""` strings are raw without backslash escapes (Kotlin, Scala).
        RAW_TRIPLE_QUOTE,
        /// Python f-strings (`f"..."`, `rf'...'`, `f"""..."""`) with `{expr}` interpolations.
        PYTHON_F_STRING,
        /// Swift `\(expr)` and `\#(expr)` string interpolations.
        SWIFT_INTERPOLATION,
        /// Kotlin `${expr}` string template interpolations.
        KOTLIN_INTERPOLATION,
    }
}

impl LexProfile {
    fn for_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        Self::for_extension(ext.as_deref().unwrap_or(""))
    }

    fn for_extension(ext: &str) -> Self {
        match ext {
            "py" | "pyi" => Self::HASH_LINE_COMMENT
                .with(Self::SINGLE_QUOTED_STRING)
                .with(Self::PYTHON_F_STRING),
            "rb" | "sh" | "bash" | "zsh" | "pl" | "r" | "ex" | "exs" | "cr" | "nim" | "yaml"
            | "yml" | "toml" => Self::HASH_LINE_COMMENT.with(Self::SINGLE_QUOTED_STRING),
            "go" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::BACKTICK_RAW_STRING)
                .with(Self::CHAR_LITERAL),
            "rs" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::NESTED_BLOCK_COMMENT)
                .with(Self::RUST_RAW_STRING)
                .with(Self::CHAR_LITERAL)
                .with(Self::MULTILINE_DOUBLE_QUOTE),
            "swift" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::NESTED_BLOCK_COMMENT)
                .with(Self::SWIFT_EXTENDED_STRING)
                .with(Self::SWIFT_INTERPOLATION),
            "kt" | "kts" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::NESTED_BLOCK_COMMENT)
                .with(Self::CHAR_LITERAL)
                .with(Self::RAW_TRIPLE_QUOTE)
                .with(Self::KOTLIN_INTERPOLATION),
            "scala" | "sc" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::NESTED_BLOCK_COMMENT)
                .with(Self::CHAR_LITERAL)
                .with(Self::RAW_TRIPLE_QUOTE),
            "dart" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::NESTED_BLOCK_COMMENT)
                .with(Self::SINGLE_QUOTED_STRING),
            "php" => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::HASH_LINE_COMMENT)
                .with(Self::SINGLE_QUOTED_STRING)
                .with(Self::MULTILINE_DOUBLE_QUOTE),
            _ => Self::SLASH_LINE_COMMENT
                .with(Self::BLOCK_COMMENT)
                .with(Self::CHAR_LITERAL),
        }
    }
}

/// Maximum nested string interpolation depth before falling back to linear
/// scanning to prevent stack overflow on pathological inputs.
const MAX_INTERPOLATION_DEPTH: u8 = 32;

/// Tokenize identifier words in a non-JS client source file at `path`,
/// skipping comments and literals according to its file extension. Any
/// identifier whose normalized key matches `spec_ops` is inserted into
/// `referenced_ops`.
pub(super) fn scan_client_file_source(
    path: &Path,
    source: &str,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) {
    scan_client_source(source, LexProfile::for_path(path), spec_ops, referenced_ops);
}

fn scan_client_source(
    source: &str,
    profile: LexProfile,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if let Some(next) =
            try_skip_trivia_or_literal(source, i, profile, 0, spec_ops, referenced_ops)
        {
            i = next;
            continue;
        }
        if is_ident_start_byte(bytes[i]) {
            let end = scan_ascii_ident_end(bytes, i);
            record_if_matched(&source[i..end], spec_ops, referenced_ops);
            i = end;
            continue;
        }
        if !bytes[i].is_ascii() {
            i = scan_unicode_char(source, i, spec_ops, referenced_ops);
            continue;
        }
        i += 1;
    }
}

/// Scan an executable expression inside a string interpolation until the
/// matching closing delimiter at nesting depth 0.
#[expect(
    clippy::too_many_arguments,
    reason = "interpolation scanner tracks delimiters, nesting depth, and match sets"
)]
fn scan_interpolated_expr(
    source: &str,
    start: usize,
    (open_delim, close_delim): (u8, u8),
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = start;
    let mut depth: usize = 1;
    let mut paren_bracket_depth: usize = 0;
    let mut in_python_format_spec = false;
    let is_python_brace = profile.contains(LexProfile::PYTHON_F_STRING) && open_delim == b'{';

    while i < len {
        if !in_python_format_spec
            && interp_depth < MAX_INTERPOLATION_DEPTH
            && let Some(next) = try_skip_trivia_or_literal(
                source,
                i,
                profile,
                interp_depth,
                spec_ops,
                referenced_ops,
            )
        {
            i = next;
            continue;
        }
        let b = bytes[i];
        if in_python_format_spec && b == b'{' && interp_depth < MAX_INTERPOLATION_DEPTH {
            i = scan_interpolated_expr(
                source,
                i + 1,
                (b'{', b'}'),
                profile,
                interp_depth.saturating_add(1),
                spec_ops,
                referenced_ops,
            );
            continue;
        }
        if b == open_delim {
            depth += 1;
            i += 1;
            continue;
        }
        if b == close_delim {
            depth -= 1;
            i += 1;
            if depth == 0 {
                return i;
            }
            continue;
        }
        if is_python_brace
            && !in_python_format_spec
            && advance_python_brace_state(
                bytes,
                i,
                depth,
                &mut paren_bracket_depth,
                &mut in_python_format_spec,
            )
        {
            i += 1;
            continue;
        }
        i = if in_python_format_spec {
            i + 1
        } else {
            scan_ident_or_advance(source, i, spec_ops, referenced_ops)
        };
    }
    len
}

fn scan_ident_or_advance(
    source: &str,
    i: usize,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let b = bytes[i];
    if is_ident_start_byte(b) {
        let end = scan_ascii_ident_end(bytes, i);
        record_if_matched(&source[i..end], spec_ops, referenced_ops);
        return end;
    }
    if !b.is_ascii() {
        return scan_unicode_char(source, i, spec_ops, referenced_ops);
    }
    i + 1
}

fn advance_python_brace_state(
    bytes: &[u8],
    i: usize,
    brace_depth: usize,
    paren_bracket_depth: &mut usize,
    in_format_spec: &mut bool,
) -> bool {
    match bytes[i] {
        b'(' | b'[' => {
            *paren_bracket_depth += 1;
            true
        }
        b')' | b']' => {
            *paren_bracket_depth = paren_bracket_depth.saturating_sub(1);
            true
        }
        b':' if brace_depth == 1
            && *paren_bracket_depth == 0
            && bytes.get(i + 1) != Some(&b'=') =>
        {
            *in_format_spec = true;
            true
        }
        _ => false,
    }
}

fn record_if_matched(
    ident: &str,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) {
    let key = normalize_operation_key(ident);
    if !key.is_empty() && spec_ops.contains(&key) {
        referenced_ops.insert(key);
    }
}

fn try_skip_trivia_or_literal(
    source: &str,
    i: usize,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> Option<usize> {
    let bytes = source.as_bytes();
    if let Some(next) = try_skip_comment(bytes, i, profile) {
        return Some(next);
    }
    try_skip_string_or_char(source, i, profile, interp_depth, spec_ops, referenced_ops)
}

fn try_skip_comment(bytes: &[u8], i: usize, profile: LexProfile) -> Option<usize> {
    let b = bytes[i];
    if profile.contains(LexProfile::SLASH_LINE_COMMENT)
        && b == b'/'
        && bytes.get(i + 1) == Some(&b'/')
    {
        return Some(skip_to_newline(bytes, i + 2));
    }
    if profile.contains(LexProfile::BLOCK_COMMENT) && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
        return Some(skip_block_comment(
            bytes,
            i + 2,
            profile.contains(LexProfile::NESTED_BLOCK_COMMENT),
        ));
    }
    if profile.contains(LexProfile::HASH_LINE_COMMENT) && b == b'#' {
        return Some(skip_to_newline(bytes, i + 1));
    }
    None
}

fn try_skip_string_or_char(
    source: &str,
    i: usize,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> Option<usize> {
    let bytes = source.as_bytes();
    let b = bytes[i];
    if profile.contains(LexProfile::PYTHON_F_STRING)
        && matches!(b, b'f' | b'F' | b'r' | b'R')
        && !prev_is_ident_continue(bytes, i)
        && let Some(next) =
            try_scan_python_f_string(source, i, profile, interp_depth, spec_ops, referenced_ops)
    {
        return Some(next);
    }
    if profile.contains(LexProfile::RUST_RAW_STRING)
        && matches!(b, b'r' | b'b' | b'c')
        && !prev_is_ident_continue(bytes, i)
        && let Some(next) = try_skip_rust_raw_string(bytes, i)
    {
        return Some(next);
    }
    if profile.contains(LexProfile::SWIFT_EXTENDED_STRING)
        && b == b'#'
        && let Some(next) = try_scan_swift_extended_string(
            source,
            i,
            profile,
            interp_depth,
            spec_ops,
            referenced_ops,
        )
    {
        return Some(next);
    }
    if profile.contains(LexProfile::BACKTICK_RAW_STRING) && b == b'`' {
        return Some(skip_backtick_string(bytes, i));
    }
    if b == b'"' {
        return Some(scan_quoted_string(
            source,
            i,
            b'"',
            profile,
            interp_depth,
            spec_ops,
            referenced_ops,
        ));
    }
    if profile.contains(LexProfile::SINGLE_QUOTED_STRING) && b == b'\'' {
        return Some(scan_quoted_string(
            source,
            i,
            b'\'',
            profile,
            interp_depth,
            spec_ops,
            referenced_ops,
        ));
    }
    if profile.contains(LexProfile::CHAR_LITERAL) && b == b'\'' {
        return try_skip_char_literal(bytes, i);
    }
    None
}

/// Scan a Python f-string (`f"..."`, `rf"..."`, `fr'...'`, `f"""..."""`) and
/// evaluate any `{expr}` interpolation expressions while ignoring literal text
/// and escaped braces (`{{`, `}}`).
fn try_scan_python_f_string(
    source: &str,
    start: usize,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> Option<usize> {
    let (body_start, quote, triple) = parse_python_f_string_open(source.as_bytes(), start)?;
    Some(scan_python_f_string_body(
        source,
        body_start,
        (quote, triple),
        profile,
        interp_depth,
        spec_ops,
        referenced_ops,
    ))
}

fn parse_python_f_string_open(bytes: &[u8], start: usize) -> Option<(usize, u8, bool)> {
    let mut i = start;
    let mut has_f = false;
    while i < bytes.len() && i - start < 2 && matches!(bytes[i], b'f' | b'F' | b'r' | b'R') {
        has_f |= matches!(bytes[i], b'f' | b'F');
        i += 1;
    }
    if !has_f {
        return None;
    }
    let quote = *bytes.get(i)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let triple = bytes.get(i + 1) == Some(&quote) && bytes.get(i + 2) == Some(&quote);
    let body_start = if triple { i + 3 } else { i + 1 };
    Some((body_start, quote, triple))
}

#[expect(
    clippy::too_many_arguments,
    reason = "f-string body scanner tracks quote metadata and recursion depth"
)]
fn scan_python_f_string_body(
    source: &str,
    mut pos: usize,
    (quote, triple): (u8, bool),
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let len = bytes.len();

    while pos < len {
        let ch = bytes[pos];
        if ch == b'\\' && matches!(bytes.get(pos + 1), Some(b'\\' | b'"' | b'\'')) {
            pos += 2;
            continue;
        }
        if ch == b'{' {
            pos = if bytes.get(pos + 1) == Some(&b'{') {
                pos + 2
            } else {
                scan_interpolated_expr(
                    source,
                    pos + 1,
                    (b'{', b'}'),
                    profile,
                    interp_depth.saturating_add(1),
                    spec_ops,
                    referenced_ops,
                )
            };
            continue;
        }
        if ch == b'}' && bytes.get(pos + 1) == Some(&b'}') {
            pos += 2;
            continue;
        }
        if let Some(end) = python_string_close_end(bytes, pos, quote, triple) {
            return end;
        }
        pos += 1;
    }
    len
}

fn python_string_close_end(bytes: &[u8], pos: usize, quote: u8, triple: bool) -> Option<usize> {
    if triple {
        (pos + 2 < bytes.len()
            && bytes[pos] == quote
            && bytes[pos + 1] == quote
            && bytes[pos + 2] == quote)
            .then_some(pos + 3)
    } else {
        (bytes[pos] == quote || bytes[pos] == b'\n').then_some(pos + 1)
    }
}

fn prev_is_ident_continue(bytes: &[u8], i: usize) -> bool {
    i > 0 && is_ident_continue_byte(bytes[i - 1])
}

fn skip_to_newline(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(bytes: &[u8], mut i: usize, nested: bool) -> usize {
    let len = bytes.len();
    let mut depth: usize = 1;
    while i < len && depth > 0 {
        if nested && bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

fn skip_backtick_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Skip a Rust raw string (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`).
fn try_skip_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if matches!(bytes[i], b'b' | b'c') {
        if bytes.get(i + 1) != Some(&b'r') {
            return None;
        }
        i += 2;
    } else {
        i += 1;
    }
    let hash_start = i;
    while i < bytes.len() && bytes[i] == b'#' {
        i += 1;
    }
    let hashes = i - hash_start;
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    Some(skip_delimited_raw_string(bytes, i + 1, hashes, false))
}

/// Scan a Swift extended string (`#"..."#` or `#"""\n...\n"""#`), evaluating
/// `\#(...)` interpolations that match the delimiter hash count.
///
/// Swift multi-line extended strings require a newline immediately after the
/// opening triple quote, so `#"""#` is parsed as a single-line extended string
/// containing one quote character rather than an unclosed multi-line literal.
fn try_scan_swift_extended_string(
    source: &str,
    start: usize,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i] == b'#' {
        i += 1;
    }
    let hashes = i - start;
    if hashes == 0 || bytes.get(i) != Some(&b'"') {
        return None;
    }
    let triple = bytes.get(i + 1) == Some(&b'"')
        && bytes.get(i + 2) == Some(&b'"')
        && matches!(bytes.get(i + 3), Some(b'\n' | b'\r'));
    let body_start = if triple { i + 3 } else { i + 1 };
    let quote_len = if triple { 3 } else { 1 };
    let len = bytes.len();
    let mut pos = body_start;

    while pos < len {
        if profile.contains(LexProfile::SWIFT_INTERPOLATION)
            && bytes[pos] == b'\\'
            && pos + hashes + 1 < len
            && bytes[pos + 1..pos + 1 + hashes].iter().all(|&b| b == b'#')
            && bytes[pos + 1 + hashes] == b'('
        {
            pos = scan_interpolated_expr(
                source,
                pos + hashes + 2,
                (b'(', b')'),
                profile,
                interp_depth.saturating_add(1),
                spec_ops,
                referenced_ops,
            );
            continue;
        }
        if bytes[pos] == b'"' && matches_closing_delimiter(bytes, pos, quote_len, hashes) {
            return Some(pos + quote_len + hashes);
        }
        pos += 1;
    }
    Some(len)
}

fn skip_delimited_raw_string(bytes: &[u8], mut i: usize, hashes: usize, triple: bool) -> usize {
    let len = bytes.len();
    let quote_len = if triple { 3 } else { 1 };
    while i < len {
        if bytes[i] == b'"' && matches_closing_delimiter(bytes, i, quote_len, hashes) {
            return i + quote_len + hashes;
        }
        i += 1;
    }
    len
}

fn matches_closing_delimiter(bytes: &[u8], pos: usize, quote_len: usize, hashes: usize) -> bool {
    let end = pos + quote_len + hashes;
    if end > bytes.len() {
        return false;
    }
    bytes[pos..pos + quote_len].iter().all(|&b| b == b'"')
        && bytes[pos + quote_len..end].iter().all(|&b| b == b'#')
}

/// Skip a single-quoted char literal (`'x'`, `'"'`, `'\''`, `'\n'`, `'\u{1234}'`)
/// while leaving Rust lifetimes (`'a`, `'static`) untouched.
fn try_skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let next = *bytes.get(start + 1)?;
    if next == b'\'' || next == b'\n' {
        return None;
    }
    if next == b'\\' {
        let mut i = start + 3;
        let limit = (start + 12).min(len);
        while i < limit {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        return None;
    }
    if bytes.get(start + 2) == Some(&b'\'') {
        return Some(start + 3);
    }
    None
}

#[expect(
    clippy::too_many_arguments,
    reason = "string scanner tracks quote character, profile, and recursion depth"
)]
fn scan_quoted_string(
    source: &str,
    start: usize,
    quote: u8,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let multiline = quote == b'"' && profile.contains(LexProfile::MULTILINE_DOUBLE_QUOTE);
    let raw_triple = quote == b'"' && profile.contains(LexProfile::RAW_TRIPLE_QUOTE);
    let swift_interp = quote == b'"' && profile.contains(LexProfile::SWIFT_INTERPOLATION);
    let kotlin_interp = quote == b'"' && profile.contains(LexProfile::KOTLIN_INTERPOLATION);

    if start + 2 < len && bytes[start + 1] == quote && bytes[start + 2] == quote {
        return scan_triple_quoted_string(
            source,
            start + 3,
            quote,
            raw_triple,
            swift_interp,
            kotlin_interp,
            profile,
            interp_depth,
            spec_ops,
            referenced_ops,
        );
    }
    let mut i = start + 1;
    while i < len {
        let b = bytes[i];
        if b == b'\\' {
            if swift_interp && bytes.get(i + 1) == Some(&b'(') {
                i = scan_interpolated_expr(
                    source,
                    i + 2,
                    (b'(', b')'),
                    profile,
                    interp_depth.saturating_add(1),
                    spec_ops,
                    referenced_ops,
                );
                continue;
            }
            i += 2;
            continue;
        }
        if kotlin_interp && b == b'$' && bytes.get(i + 1) == Some(&b'{') {
            i = scan_interpolated_expr(
                source,
                i + 2,
                (b'{', b'}'),
                profile,
                interp_depth.saturating_add(1),
                spec_ops,
                referenced_ops,
            );
            continue;
        }
        if b == quote || (!multiline && b == b'\n') {
            return i + 1;
        }
        i += 1;
    }
    len
}

#[expect(
    clippy::too_many_arguments,
    reason = "string scanner passes language interpolation flags directly"
)]
fn scan_triple_quoted_string(
    source: &str,
    mut i: usize,
    quote: u8,
    raw: bool,
    swift_interp: bool,
    kotlin_interp: bool,
    profile: LexProfile,
    interp_depth: u8,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let len = bytes.len();
    while i + 2 < len {
        if !raw && bytes[i] == b'\\' {
            if swift_interp && bytes.get(i + 1) == Some(&b'(') {
                i = scan_interpolated_expr(
                    source,
                    i + 2,
                    (b'(', b')'),
                    profile,
                    interp_depth.saturating_add(1),
                    spec_ops,
                    referenced_ops,
                );
                continue;
            }
            i += 2;
            continue;
        }
        if kotlin_interp && bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'{') {
            i = scan_interpolated_expr(
                source,
                i + 2,
                (b'{', b'}'),
                profile,
                interp_depth.saturating_add(1),
                spec_ops,
                referenced_ops,
            );
            continue;
        }
        if bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
            return i + 3;
        }
        i += 1;
    }
    len
}

fn scan_ascii_ident_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() && is_ident_continue_byte(bytes[i]) {
        i += 1;
    }
    i
}

fn scan_unicode_char(
    source: &str,
    start: usize,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) -> usize {
    let Some(ch) = source[start..].chars().next() else {
        return start + 1;
    };
    if !ch.is_alphabetic() && ch != '_' {
        return start + ch.len_utf8();
    }
    let mut end = start + ch.len_utf8();
    while let Some(c) = source[end..].chars().next() {
        if c.is_alphanumeric() || c == '_' {
            end += c.len_utf8();
        } else {
            break;
        }
    }
    record_if_matched(&source[start..end], spec_ops, referenced_ops);
    end
}

const fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

const fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(names: &[&str]) -> FxHashSet<String> {
        names
            .iter()
            .map(|name| normalize_operation_key(name))
            .collect()
    }

    fn scan(source: &str, ext: &str, spec_names: &[&str]) -> FxHashSet<String> {
        let spec_ops = ops(spec_names);
        let mut referenced = FxHashSet::default();
        scan_client_source(
            source,
            LexProfile::for_extension(ext),
            &spec_ops,
            &mut referenced,
        );
        referenced
    }

    #[test]
    fn go_non_nested_block_comment_does_not_swallow_following_calls() {
        let src = r"
            /* proxies /v1/* to the API */
            c.GetUser(ctx)
        ";
        let found = scan(src, "go", &["getUser"]);
        assert!(found.contains(&normalize_operation_key("getUser")));
    }

    #[test]
    fn go_backtick_raw_string_with_slash_star_does_not_open_comment() {
        let src = "mux.Handle(`/api/*`, h)\nc.GetUser(ctx)\n";
        let found = scan(src, "go", &["getUser"]);
        assert!(found.contains(&normalize_operation_key("getUser")));
    }

    #[test]
    fn go_backtick_raw_string_with_double_slash_does_not_open_line_comment() {
        let src = "c.Do(`https://x.io`, c.GetUser(ctx))\n";
        let found = scan(src, "go", &["getUser"]);
        assert!(found.contains(&normalize_operation_key("getUser")));
    }

    #[test]
    fn python_floor_division_is_not_treated_as_line_comment() {
        let src = "n = total // client.get_page_size()\n";
        let found = scan(src, "py", &["getPageSize"]);
        assert!(found.contains(&normalize_operation_key("getPageSize")));
    }

    #[test]
    fn rust_char_literal_double_quote_does_not_open_string() {
        let src = r#"if ch == '"' { c.get_user() }"#;
        let found = scan(src, "rs", &["getUser"]);
        assert!(found.contains(&normalize_operation_key("getUser")));
    }

    #[test]
    fn rust_raw_string_is_not_treated_as_hash_comment() {
        let src = r##"let b = r#"{}"#; c.create_order(b);"##;
        let found = scan(src, "rs", &["createOrder"]);
        assert!(found.contains(&normalize_operation_key("createOrder")));
    }

    #[test]
    fn rust_multiline_double_quoted_string_does_not_leak_content() {
        let src = "let msg = \"line1\ndelete_legacy_account\n\";\nc.create_order();\n";
        let found = scan(src, "rs", &["createOrder", "deleteLegacyAccount"]);
        assert!(found.contains(&normalize_operation_key("createOrder")));
        assert!(!found.contains(&normalize_operation_key("deleteLegacyAccount")));
    }

    #[test]
    fn php_single_quoted_url_does_not_open_line_comment() {
        let src = "$client->request('https://api.example.com', $client->getUserProfile());\n";
        let found = scan(src, "php", &["getUserProfile"]);
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
    }

    #[test]
    fn swift_single_quote_extended_string_does_not_open_multiline_literal() {
        let src = r##"let q = #"""#; client.getUserProfile()"##;
        let found = scan(src, "swift", &["getUserProfile"]);
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
    }

    #[test]
    fn kotlin_raw_triple_quoted_string_trailing_backslash_closes_normally() {
        let src = "val p = \"\"\"C:\\\"\"\"; client.getUserProfile()\n";
        let found = scan(src, "kt", &["getUserProfile"]);
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
    }

    #[test]
    fn swift_nested_block_comments_and_extended_strings_work() {
        let src = r##"
            // client.deleteLegacyAccount()
            /*
               /* nested comment */
               client.listInvoices()
            */
            let pattern = #"https://example.com/deleteLegacyAccount"#
            let profile = try await client.getUserProfile(id: userId)
        "##;
        let found = scan(
            src,
            "swift",
            &["getUserProfile", "deleteLegacyAccount", "listInvoices"],
        );
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
        assert!(!found.contains(&normalize_operation_key("deleteLegacyAccount")));
        assert!(!found.contains(&normalize_operation_key("listInvoices")));
    }

    #[test]
    fn rust_attributes_and_lifetimes_preserve_following_calls() {
        let src = r#"
            #[cfg(feature = "api")] fn run<'a>(client: &'a Client) { client.create_order(); }
        "#;
        let found = scan(src, "rs", &["createOrder"]);
        assert!(found.contains(&normalize_operation_key("createOrder")));
    }

    #[test]
    fn python_f_string_interpolations_credit_calls_but_ignore_literal_text() {
        let src = r#"
            plain = "{api.delete_legacy_account()}"
            escaped = f"{{api.list_invoices()}}"
            nested_str = f"{api.get_user_profile('delete_legacy_account')}"
            raw_f = rf"path\{api.create_order()}"
        "#;
        let found = scan(
            src,
            "py",
            &[
                "getUserProfile",
                "createOrder",
                "deleteLegacyAccount",
                "listInvoices",
            ],
        );
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
        assert!(found.contains(&normalize_operation_key("createOrder")));
        assert!(!found.contains(&normalize_operation_key("deleteLegacyAccount")));
        assert!(!found.contains(&normalize_operation_key("listInvoices")));
    }

    #[test]
    fn swift_string_interpolations_credit_calls_but_ignore_literal_text() {
        let src = r##"
            let plain = "deleteLegacyAccount"
            let escaped = "\\(api.listInvoices())"
            let msg = "profile: \(api.getUserProfile(id: "deleteLegacyAccount"))"
            let ext = #"literal \(api.listInvoices()) and \#(api.createOrder())"#
        "##;
        let found = scan(
            src,
            "swift",
            &[
                "getUserProfile",
                "createOrder",
                "deleteLegacyAccount",
                "listInvoices",
            ],
        );
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
        assert!(found.contains(&normalize_operation_key("createOrder")));
        assert!(!found.contains(&normalize_operation_key("deleteLegacyAccount")));
        assert!(!found.contains(&normalize_operation_key("listInvoices")));
    }

    #[test]
    fn kotlin_string_interpolations_credit_calls_but_ignore_literal_text() {
        let src = r#"
            val plain = "deleteLegacyAccount"
            val escaped = "\${api.listInvoices()}"
            val msg = "profile: ${api.getUserProfile("deleteLegacyAccount")}"
            val raw = """order: ${api.createOrder()}"""
        "#;
        let found = scan(
            src,
            "kt",
            &[
                "getUserProfile",
                "createOrder",
                "deleteLegacyAccount",
                "listInvoices",
            ],
        );
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
        assert!(found.contains(&normalize_operation_key("createOrder")));
        assert!(!found.contains(&normalize_operation_key("deleteLegacyAccount")));
        assert!(!found.contains(&normalize_operation_key("listInvoices")));
    }

    #[test]
    fn python_f_string_format_spec_hash_and_nested_replacement_fields() {
        let src = concat!(
            r#"msg = f"{"#,
            r#"42:#x} {api.get_user_profile()}""#,
            "\n",
            r#"nested = f"{42:{api.create_order():#x}}""#,
            "\n"
        );
        let found = scan(src, "py", &["getUserProfile", "createOrder"]);
        assert!(found.contains(&normalize_operation_key("getUserProfile")));
        assert!(found.contains(&normalize_operation_key("createOrder")));
    }

    #[test]
    fn deeply_nested_interpolated_strings_do_not_overflow_stack() {
        let mut src = String::new();
        for _ in 0..80 {
            src.push_str(r#"f"{"#);
        }
        src.push_str("api.get_user_profile()");
        for _ in 0..80 {
            src.push_str(r#"}" "#);
        }
        src.push_str("\napi.create_order()\n");
        let found = scan(&src, "py", &["getUserProfile", "createOrder"]);
        assert!(found.contains(&normalize_operation_key("createOrder")));
    }
}
