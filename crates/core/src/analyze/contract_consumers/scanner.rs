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
            "py" | "pyi" | "rb" | "sh" | "bash" | "zsh" | "pl" | "r" | "ex" | "exs" | "cr"
            | "nim" | "yaml" | "yml" | "toml" => {
                Self::HASH_LINE_COMMENT.with(Self::SINGLE_QUOTED_STRING)
            }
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
                .with(Self::SWIFT_EXTENDED_STRING),
            "kt" | "kts" | "scala" | "sc" => Self::SLASH_LINE_COMMENT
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
        if let Some(next) = try_skip_trivia_or_literal(bytes, i, profile) {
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

fn try_skip_trivia_or_literal(bytes: &[u8], i: usize, profile: LexProfile) -> Option<usize> {
    if let Some(next) = try_skip_comment(bytes, i, profile) {
        return Some(next);
    }
    try_skip_string_or_char(bytes, i, profile)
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

fn try_skip_string_or_char(bytes: &[u8], i: usize, profile: LexProfile) -> Option<usize> {
    let b = bytes[i];
    if profile.contains(LexProfile::RUST_RAW_STRING)
        && matches!(b, b'r' | b'b' | b'c')
        && !prev_is_ident_continue(bytes, i)
        && let Some(next) = try_skip_rust_raw_string(bytes, i)
    {
        return Some(next);
    }
    if profile.contains(LexProfile::SWIFT_EXTENDED_STRING)
        && b == b'#'
        && let Some(next) = try_skip_swift_extended_string(bytes, i)
    {
        return Some(next);
    }
    if profile.contains(LexProfile::BACKTICK_RAW_STRING) && b == b'`' {
        return Some(skip_backtick_string(bytes, i));
    }
    if b == b'"' {
        return Some(skip_quoted_string(
            bytes,
            i,
            b'"',
            profile.contains(LexProfile::MULTILINE_DOUBLE_QUOTE),
            profile.contains(LexProfile::RAW_TRIPLE_QUOTE),
        ));
    }
    if profile.contains(LexProfile::SINGLE_QUOTED_STRING) && b == b'\'' {
        return Some(skip_quoted_string(bytes, i, b'\'', false, false));
    }
    if profile.contains(LexProfile::CHAR_LITERAL) && b == b'\'' {
        return try_skip_char_literal(bytes, i);
    }
    None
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

/// Skip a Swift extended string (`#"..."#` or `#"""\n...\n"""#`).
///
/// Swift multi-line extended strings require a newline immediately after the
/// opening triple quote, so `#"""#` is parsed as a single-line extended string
/// containing one quote character rather than an unclosed multi-line literal.
fn try_skip_swift_extended_string(bytes: &[u8], start: usize) -> Option<usize> {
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
    Some(skip_delimited_raw_string(bytes, body_start, hashes, triple))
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

fn skip_quoted_string(
    bytes: &[u8],
    start: usize,
    quote: u8,
    multiline: bool,
    raw_triple: bool,
) -> usize {
    let len = bytes.len();
    if start + 2 < len && bytes[start + 1] == quote && bytes[start + 2] == quote {
        return skip_triple_quoted_string(bytes, start + 3, quote, raw_triple);
    }
    let mut i = start + 1;
    while i < len {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == quote || (!multiline && b == b'\n') {
            return i + 1;
        }
        i += 1;
    }
    len
}

fn skip_triple_quoted_string(bytes: &[u8], mut i: usize, quote: u8, raw: bool) -> usize {
    let len = bytes.len();
    while i + 2 < len {
        if !raw && bytes[i] == b'\\' {
            i += 2;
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
}
