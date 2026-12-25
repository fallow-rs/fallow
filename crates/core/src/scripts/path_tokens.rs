//! Syntax checks that tell a path word of a command from other text.

/// Whether each `}` in `token` closes an earlier `{` and no `{` stays open. A
/// brace in a character class (`[}]`) is a literal character. A `]` that is the
/// first character of a class (`[!]}]`) does not close it.
///
/// The word splitter cuts JSON text such as `{file: "a/b"},` into words, and
/// a word with an unbalanced brace is a part of that text, not a path or a
/// brace pattern.
fn has_balanced_braces(token: &str) -> bool {
    let mut open = 0usize;
    let mut chars = token.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '[' => {
                chars.next_if(|next| matches!(next, '!' | '^'));
                chars.next_if_eq(&']');
                chars.by_ref().find(|next| *next == ']');
            }
            '{' => open += 1,
            '}' if open == 0 => return false,
            '}' => open -= 1,
            _ => {}
        }
    }
    open == 0
}

/// Reject tokens whose syntax precludes a Unix path (GHA expressions,
/// backslash escapes, malformed `[...]`, unbalanced braces). Used as a pre-filter before
/// globset compilation and as a shared single-source-of-truth negative
/// guard for sibling script extractors. Lenient: passes bare names
/// without extensions (e.g. `deploy.log`, `Makefile`).
pub fn could_be_file_path(token: &str) -> bool {
    if token.contains("${{") || !has_balanced_braces(token) {
        return false;
    }

    if token.contains('\\') {
        return false;
    }

    if let Some(open) = token.find('[') {
        let after_open = &token[open + 1..];
        let close_offset = after_open.find(']');
        if !matches!(close_offset, Some(offset) if offset > 0) {
            return false;
        }
        // A path separator inside one bracket group is a JS array literal
        // (`['a/b']` after quote stripping), not a route segment like `[id]`.
        if close_offset.is_some_and(|offset| after_open[..offset].contains('/')) {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::could_be_file_path;

    /// Issue #7225: the word splitter cuts `{dockerfile: "apps/web/Dockerfile"},`
    /// into words, and the last word is not a valid entry glob.
    #[test]
    fn unbalanced_braces_are_not_a_path() {
        assert!(!could_be_file_path("apps/web/Dockerfile},"));
        assert!(!could_be_file_path("{apps/web/Dockerfile"));
        assert!(could_be_file_path("src/{a,b}.ts"));
        assert!(could_be_file_path("src/{a,{b,c}}.ts"));
        assert!(could_be_file_path("src/[!}]a.ts"));
        assert!(could_be_file_path("src/[!]}]a.ts"));
    }
}
