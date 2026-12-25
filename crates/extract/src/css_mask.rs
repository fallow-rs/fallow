//! Byte-preserving masks for the CSS Modules class scan.
//!
//! Each mask replaces bytes with ASCII spaces (`0x20`) of equal byte length.
//! Byte offsets in the masked string thus stay equal to the offsets in the
//! original source.

use std::path::Path;
use std::sync::LazyLock;

/// Regex to find a Sass module member call such as `math.div(` or
/// `utils.bar(`. Group 1 is the `.` between the namespace and the member.
/// A selector never puts `(` right after a class name, so `div.active` and
/// `a.link:hover` do not match (issue #3839).
static SCSS_NAMESPACED_CALL_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"[a-zA-Z_][a-zA-Z0-9_-]*(\.)[a-zA-Z_][a-zA-Z0-9_-]*\s*\(")
});

/// Regex to find a namespaced mixin include such as `@include utils.baz`,
/// also without an argument list. Group 1 is the `.` between the namespace and
/// the mixin name (issue #3839).
static SCSS_NAMESPACED_INCLUDE_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"@include\s+[a-zA-Z_][a-zA-Z0-9_-]*(\.)[a-zA-Z_][a-zA-Z0-9_-]*")
});

/// Regex to find the indented Sass include shorthand such as `+utils.baz`
/// at the start of a line. Group 1 is the `.` between the namespace and the
/// mixin name. Only `.sass` files use this form. In CSS and SCSS, a line that
/// starts with `+` is an adjacent sibling combinator, as in `+p.intro`.
static SASS_NAMESPACED_INCLUDE_SHORTHAND_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"(?m)^[ \t]*\+[ \t]*[a-zA-Z_][a-zA-Z0-9_-]*(\.)[a-zA-Z_][a-zA-Z0-9_-]*")
});

/// Regex to find the argument of a view transition pseudo-element such as
/// `::view-transition-new(.demo)`. Group 1 is the argument. Its `.name`
/// tokens are view transition class names, not element classes, so CSS
/// Modules do not export them (issue #3840).
static VIEW_TRANSITION_ARGUMENT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"::view-transition-[a-z-]+\(([^)]*)\)"));

/// Strings, URLs and block comments are masked. A brace in a Sass interpolation
/// or a silent comment does not open a CSS rule.
pub fn is_indented_stylesheet(masked: &str) -> bool {
    !masked.lines().any(|line| {
        let code = line.split_once("//").map_or(line, |(code, _)| code);
        code.match_indices('{')
            .any(|(i, _)| i == 0 || code.as_bytes()[i - 1] != b'#')
    })
}

/// Mask every regex match in `src` with ASCII spaces (`0x20`) of equal byte
/// length, so byte offsets in the returned string correspond 1:1 to byte
/// offsets in the original.
///
/// Used to neutralise CSS comments, quoted strings, `url(...)`, and at-rule
/// preludes before scanning for `.class` selectors, while preserving the
/// original-source positions that callers need to populate `ExportInfo.span`
/// (issue #549). The `regex` crate guarantees match boundaries respect UTF-8
/// char boundaries, so the masked buffer is always valid UTF-8.
pub fn mask_with_whitespace(src: &str, re: &regex::Regex) -> String {
    let mut out = String::with_capacity(src.len());
    let mut cursor = 0;
    for m in re.find_iter(src) {
        out.push_str(&src[cursor..m.start()]);
        out.extend(std::iter::repeat_n(' ', m.len()));
        cursor = m.end();
    }
    out.push_str(&src[cursor..]);
    out
}

/// Mask each block comment, and each `// ...` comment when `line_comments` is
/// set. A comment marker in a string or in an unquoted `url(...)` is text, so
/// `@import "https://example.com/a.css"` stays as it is.
pub fn mask_comments(src: &str, line_comments: bool) -> String {
    let bytes = src.as_bytes();
    let find =
        |from: usize, end: &[u8]| memchr::memmem::find(&bytes[from..], end).map(|at| from + at);
    let mut out = String::with_capacity(src.len());
    let mut copied = 0;
    let mut at = 0;
    // A failed search is not repeated for a later opener that it also covers,
    // so many unclosed openers do not make the scan quadratic.
    let mut has_comment_end = true;
    let mut unclosed_url_until = 0;
    while let Some(next) = bytes[at..]
        .iter()
        .position(|byte| matches!(byte, b'"' | b'\'' | b'/' | b'('))
    {
        at += next;
        let comment_end = match (bytes[at], bytes.get(at + 1)) {
            (b'/', Some(b'*')) if has_comment_end => {
                let end = find(at + 2, b"*/");
                has_comment_end = end.is_some();
                end.map(|end| end + 2)
            }
            (b'/', Some(b'/')) if line_comments => Some(find(at, b"\n").unwrap_or(bytes.len())),
            _ => None,
        };
        if let Some(end) = comment_end {
            out.push_str(&src[copied..at]);
            out.extend(std::iter::repeat_n(' ', end - at));
            copied = end;
            at = end;
            continue;
        }
        at = match bytes[at] {
            quote @ (b'"' | b'\'') => string_end(bytes, at + 1, quote),
            b'(' if at >= unclosed_url_until && opens_unquoted_url(bytes, at) => {
                match unquoted_url_end(bytes, at + 1) {
                    Ok(end) => end,
                    Err(line_end) => {
                        unclosed_url_until = line_end;
                        at + 1
                    }
                }
            }
            _ => at + 1,
        };
    }
    out.push_str(&src[copied..]);
    out
}

/// The position after the string that starts at `start`. A string also ends at
/// the end of the line, so an apostrophe in plain text hides one line at most.
fn string_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut at = start;
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'\\' => at += 1,
            b'\n' => break,
            _ if byte == quote => break,
            _ => {}
        }
    }
    at.min(bytes.len())
}

/// Whether the `(` at `open` starts a `url(` value without quotes.
fn opens_unquoted_url(bytes: &[u8], open: usize) -> bool {
    open >= 3
        && bytes[open - 3..open].eq_ignore_ascii_case(b"url")
        && bytes[open + 1..]
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_some_and(|byte| !matches!(byte, b'"' | b'\''))
}

/// The position after an unquoted `url(...)` value, or the end of the line as
/// the error when the line does not close it.
fn unquoted_url_end(bytes: &[u8], start: usize) -> Result<usize, usize> {
    let end = memchr::memchr2(b')', b'\n', &bytes[start..]).map(|at| start + at);
    match end {
        Some(end) if bytes[end] == b')' => Ok(end + 1),
        _ => Err(end.unwrap_or(bytes.len())),
    }
}

/// Mask capture group 1 of every match of `re` in `src` with ASCII spaces of
/// equal byte length. The rest of each match stays, so byte offsets and
/// parentheses are kept.
fn mask_capture_with_whitespace(src: &str, re: &regex::Regex) -> String {
    let mut out = String::with_capacity(src.len());
    let mut cursor = 0;
    for cap in re.captures_iter(src) {
        let Some(group) = cap.get(1) else {
            continue;
        };
        out.push_str(&src[cursor..group.start()]);
        out.extend(std::iter::repeat_n(' ', group.len()));
        cursor = group.end();
    }
    out.push_str(&src[cursor..]);
    out
}

/// Mask the `.` of Sass module members such as `math.div(...)` and
/// `@include utils.baz`, so the class scan does not read the member name as a
/// class (issue #3839).
pub fn mask_sass_module_members(src: &str) -> String {
    let masked = mask_capture_with_whitespace(src, &SCSS_NAMESPACED_CALL_RE);
    mask_capture_with_whitespace(&masked, &SCSS_NAMESPACED_INCLUDE_RE)
}

/// Mask the `.` of the `+utils.baz` include shorthand when `path` is an
/// indented `.sass` file, so the class scan does not read the mixin name as a
/// class. Other files stay as they are, because there a line that starts with
/// `+` is an adjacent sibling combinator, as in `+p.intro`.
pub fn mask_sass_shorthand(src: String, path: &Path) -> String {
    if path.extension().is_some_and(|ext| ext == "sass") {
        mask_capture_with_whitespace(&src, &SASS_NAMESPACED_INCLUDE_SHORTHAND_RE)
    } else {
        src
    }
}

/// Mask the argument of `::view-transition-*()` pseudo-elements, so the class
/// scan does not read a view transition class as an element class (issue
/// #3840).
pub fn mask_view_transition_arguments(src: &str) -> String {
    mask_capture_with_whitespace(src, &VIEW_TRANSITION_ARGUMENT_RE)
}

#[cfg(test)]
mod tests {
    use super::*;

    static COMMENT_RE: LazyLock<regex::Regex> =
        LazyLock::new(|| crate::static_regex(r"(?s)/\*.*?\*/"));

    #[test]
    fn mask_with_whitespace_preserves_byte_length() {
        let src = "/* hello */ .foo { }";
        let masked = mask_with_whitespace(src, &COMMENT_RE);
        assert_eq!(masked.len(), src.len());
        assert!(masked.is_char_boundary(src.len()));
    }

    #[test]
    fn a_comment_marker_in_a_string_or_a_url_is_text() {
        let src = r#"@import "https://a.test/x.css"; // it's a "note
@import url(https://a.test/y.css); /* "off */ .a{content:'/*'} @use '../b'; .c{content:"\"//"} /* open"#;
        let masked = mask_comments(src, true);
        assert_eq!(masked.len(), src.len());
        for kept in [
            r#"@import "https://a.test/x.css";"#,
            "@import url(https://a.test/y.css);",
            ".a{content:'/*'} @use '../b';",
            r#".c{content:"\"//"} /* open"#,
        ] {
            assert_eq!(masked.find(kept), src.find(kept), "{kept}");
        }
        assert!(!masked.contains("note") && !masked.contains("off"));
        assert!(mask_comments("a // b", false).contains("// b"));
    }

    /// A scan that searches again for each unclosed opener needs minutes here.
    #[test]
    #[cfg_attr(miri, ignore = "a large input is slow under Miri")]
    fn many_unclosed_openers_take_linear_time() {
        for opener in ["/* ", "url(a "] {
            let src = opener.repeat(1_000_000);
            let started = std::time::Instant::now();
            assert_eq!(mask_comments(&src, true), src);
            assert!(started.elapsed().as_secs() < 10, "{opener}");
        }
    }

    #[test]
    fn mask_with_whitespace_preserves_offsets_around_multibyte() {
        let src = "/* \u{2713} */ .foo { }";
        let foo_offset = src.find(".foo").expect("`.foo` present");
        let masked = mask_with_whitespace(src, &COMMENT_RE);
        assert_eq!(masked.len(), src.len());
        assert_eq!(masked.find(".foo"), Some(foo_offset));
    }
}
