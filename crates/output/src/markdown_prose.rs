//! Markdown escaping for finding descriptions in PR comments and reviews.

/// Render a complete CommonMark code span around an untrusted value. The
/// fence grows past the longest backtick run inside the value, so the span
/// cannot be closed early from within. A control character becomes a visible
/// escape (see [`fallow_types::display_text::display_text()`]), so the span stays on one line.
#[must_use]
pub fn markdown_code_span(value: &str) -> String {
    let value = &*crate::display_text(value);
    let longest_run = value
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest_run + 1);
    let needs_padding = value.starts_with('`')
        || value.ends_with('`')
        || (value.starts_with(' ') && value.ends_with(' ') && !value.chars().all(|c| c == ' '));
    if needs_padding {
        format!("{fence} {value} {fence}")
    } else {
        format!("{fence}{value}{fence}")
    }
}

/// [`markdown_code_span`] for a Markdown table cell: pipes are additionally
/// escaped so the value cannot terminate the cell, and line endings collapse
/// to spaces because any CommonMark line ending would split the table row.
#[must_use]
pub fn markdown_table_code_span(value: &str) -> String {
    markdown_code_span(&collapse_line_endings(value).replace('|', "\\|"))
}

/// Escape text that fallow writes for a Markdown table cell, and leave its
/// intentional inline markup alone: pipes are escaped, line endings collapse
/// to spaces, and other control characters become visible escapes.
///
/// Markdown and HTML in `value` stay live. Text that holds a name, a path or
/// a message of the analyzed project goes through [`markdown_table_prose`].
#[must_use]
pub fn markdown_table_text(value: &str) -> String {
    crate::display_text(&collapse_line_endings(value)).replace('|', "\\|")
}

fn collapse_line_endings(value: &str) -> String {
    value.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// Escape a finding description for a Markdown table cell or paragraph.
///
/// A balanced code span in the text stays a code span. A name in single
/// quotes (`'lodash'`) becomes a code span. Outside the spans, only the
/// characters that can start Markdown or HTML get a backslash, so `(`, `)`,
/// `!`, `#`, `>` and `=` stay as they are. Pipes are escaped and line endings
/// collapse to spaces, so the text is safe in a table cell. Another control
/// character becomes a visible escape.
///
/// A backslash does not stop a mention or an issue link: GitHub looks for
/// `@name` and `#12` after it removes the backslashes. The text therefore gets
/// a zero-width space (`&#8203;`) after such an `@` or `#`.
#[must_use]
pub fn markdown_table_prose(value: &str) -> String {
    let value = collapse_line_endings(value.trim());
    let value = &*crate::display_text(&value);
    let mut out = String::with_capacity(value.len() + 8);
    let mut rest = value;
    while !rest.is_empty() {
        if let Some((span, after)) = split_code_span(rest) {
            out.push_str(&span.replace('|', "\\|"));
            rest = after;
            continue;
        }
        if let Some((name, after)) = split_quoted_name(rest, out.chars().last()) {
            out.push_str(&markdown_table_code_span(name));
            rest = after;
            continue;
        }
        let mut chars = rest.chars();
        let ch = chars.next().unwrap_or_default();
        let next = chars.clone().next();
        if prose_needs_escape(ch, &out, next) {
            out.push('\\');
        }
        out.push(ch);
        if starts_reference(ch, next) {
            out.push_str(REFERENCE_BREAK);
        }
        rest = chars.as_str();
    }
    out
}

/// The visible form of a zero-width space. It breaks a reference and does not
/// change how the text looks.
pub const REFERENCE_BREAK: &str = "&#8203;";

/// Whether `ch` and `next` start a reference that a code host makes a link:
/// `#12` links an issue, and `@name` mentions a user or starts the domain of
/// an e-mail autolink.
pub fn starts_reference(ch: char, next: Option<char>) -> bool {
    match ch {
        '#' => next.is_some_and(|c| c.is_ascii_digit()),
        '@' => next.is_some_and(char::is_alphanumeric),
        _ => false,
    }
}

/// The text with each balanced code span replaced by its content, for a
/// plain-text surface such as a workflow annotation: ``Changing `<` to `<=` ``
/// becomes `Changing < to <=`.
#[must_use]
pub fn unwrap_code_spans(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while !rest.is_empty() {
        if let Some((span, after)) = split_code_span(rest) {
            let fence = span.bytes().take_while(|byte| *byte == b'`').count();
            let inner = &span[fence..span.len() - fence];
            let padded = inner.len() > 2 && inner.starts_with(' ') && inner.ends_with(' ');
            out.push_str(if padded {
                &inner[1..inner.len() - 1]
            } else {
                inner
            });
            rest = after;
            continue;
        }
        let mut chars = rest.chars();
        out.extend(chars.next());
        rest = chars.as_str();
    }
    out
}

/// A code span at the start of `text`: a run of backticks, the content, and a
/// closing run of the same length. `None` when the run has no closing match,
/// so a lone backtick is escaped as text.
fn split_code_span(text: &str) -> Option<(&str, &str)> {
    let fence_len = text.bytes().take_while(|byte| *byte == b'`').count();
    if fence_len == 0 {
        return None;
    }
    let fence = &text[..fence_len];
    let mut search = fence_len;
    while let Some(found) = text[search..].find(fence) {
        let start = search + found;
        let end = start + fence_len;
        let longer = text[end..].starts_with('`');
        if !longer && start > fence_len {
            return Some((&text[..end], &text[end..]));
        }
        search = end + text[end..].bytes().take_while(|byte| *byte == b'`').count();
    }
    None
}

/// A name in single quotes at the start of `text`, such as `'lodash'` or
/// `'./missing-module'`. The quote must open after a space or the start of
/// the text and close before a space, punctuation or the end, and the name
/// has no space, so an apostrophe (`other's`) never matches.
fn split_quoted_name(text: &str, previous: Option<char>) -> Option<(&str, &str)> {
    let inner = text.strip_prefix('\'')?;
    if previous.is_some_and(|ch| !(ch.is_whitespace() || ch == '(')) {
        return None;
    }
    let close = inner.find('\'')?;
    let name = &inner[..close];
    let after = &inner[close + 1..];
    let closes_cleanly = after
        .chars()
        .next()
        .is_none_or(|ch| ch.is_whitespace() || ",.;:)".contains(ch));
    let plain = !name.is_empty() && !name.contains(char::is_whitespace) && !name.contains('`');
    (closes_cleanly && plain).then_some((name, after))
}

/// Whether `text` ends with `word` as a whole word.
fn ends_with_word(text: &str, word: &str) -> bool {
    text.strip_suffix(word)
        .is_some_and(|before| before.chars().last().is_none_or(|ch| !ch.is_alphanumeric()))
}

/// `written` is the escaped text so far, so a rule can look back.
fn prose_needs_escape(ch: char, written: &str, next: Option<char>) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let previous = written.chars().last();
    match ch {
        '\\' | '`' | '*' | '[' | ']' | '|' | '~' => true,
        // Intraword underscores never start emphasis.
        '_' => !(word(previous) && word(next)),
        // Only a tag start, a closing tag, a comment or a declaration is HTML.
        '<' => next.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')),
        '&' => next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '#'),
        // `https://` and `www.` start an autolink. Escaping the `/` or the `.`
        // keeps the text and drops the link.
        '/' => previous == Some(':') && next == Some('/'),
        '.' => ends_with_word(written, "www"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        markdown_code_span, markdown_table_code_span, markdown_table_prose, markdown_table_text,
        unwrap_code_spans,
    };

    #[test]
    fn markdown_code_span_grows_fence_past_inner_backticks() {
        assert_eq!(markdown_code_span("plain"), "`plain`");
        assert_eq!(markdown_code_span("has`tick"), "``has`tick``");
        assert_eq!(markdown_code_span("`leading"), "`` `leading ``");
    }

    #[test]
    fn markdown_table_code_span_escapes_pipes() {
        assert_eq!(markdown_table_code_span("a|b"), "`a\\|b`");
        assert_eq!(markdown_table_code_span("x`|y"), "``x`\\|y``");
    }

    #[test]
    fn markdown_table_code_span_collapses_line_endings() {
        assert_eq!(markdown_table_code_span("a\r\nb\rc\nd"), "`a b c d`");
    }

    #[test]
    fn markdown_table_text_neutralizes_pipes_and_line_endings() {
        assert_eq!(markdown_table_text("a|b"), "a\\|b");
        assert_eq!(markdown_table_text("a\r\nb\rc\nd"), "a b c d");
    }

    #[test]
    fn unwrap_code_spans_keeps_the_code_and_drops_the_fences() {
        assert_eq!(
            unwrap_code_spans("Changing `<` to `<=` in `f`. Mutant `ab`."),
            "Changing < to <= in f. Mutant ab."
        );
        assert_eq!(unwrap_code_spans("to ``` `` ``` in g"), "to `` in g");
        assert_eq!(unwrap_code_spans("a lone ` tick"), "a lone ` tick");
    }

    #[test]
    fn prose_keeps_code_spans_and_quotes_names_as_code() {
        assert_eq!(
            markdown_table_prose("event `dead` in 'Child' (remove it)"),
            "event `dead` in `Child` (remove it)"
        );
        assert_eq!(
            markdown_table_prose("Changing `<` to `<=` in `clamp`"),
            "Changing `<` to `<=` in `clamp`"
        );
        assert_eq!(
            markdown_table_prose("Barrel's export 'a b' stays"),
            "Barrel's export 'a b' stays"
        );
        assert_eq!(markdown_table_prose("x ``a`b`` y"), "x ``a`b`` y");
    }

    #[test]
    fn prose_escapes_only_markup_that_can_start() {
        assert_eq!(markdown_table_prose("a <= b -> c"), "a <= b -> c");
        assert_eq!(markdown_table_prose("<img src=x>"), r"\<img src=x>");
        assert_eq!(markdown_table_prose("</b> <!-- x"), r"\</b> \<!-- x");
        assert_eq!(
            markdown_table_prose("[a](u) *b* ~c~"),
            r"\[a\](u) \*b\* \~c\~"
        );
        assert_eq!(
            markdown_table_prose("&#42; &amp; a & b"),
            r"\&#&#8203;42; \&amp; a & b"
        );
        assert_eq!(
            markdown_table_prose("snake_case _lead"),
            r"snake_case \_lead"
        );
        assert_eq!(markdown_table_prose("a lone ` tick"), r"a lone \` tick");
        assert_eq!(
            markdown_table_prose("see https://x.io and www.x.io, not awww.x"),
            r"see https:\//x.io and www\.x.io, not awww.x"
        );
    }

    #[test]
    fn prose_breaks_mentions_and_issue_links() {
        assert_eq!(
            markdown_table_prose("see #12, repo#12 and #x"),
            "see #&#8203;12, repo#&#8203;12 and #x"
        );
        assert_eq!(
            markdown_table_prose("ask @team, mail a@b, or '@types/node' or `@x`"),
            "ask @&#8203;team, mail a@&#8203;b, or `@types/node` or `@x`"
        );
        assert_eq!(markdown_table_prose("a @ b # c"), "a @ b # c");
    }

    #[test]
    fn text_and_prose_show_control_characters() {
        assert_eq!(markdown_table_text("a\u{1b}[31m|b"), r"a\u{001B}[31m\|b");
        assert_eq!(
            markdown_table_prose("a\u{1b}(b\u{202e}c"),
            r"a\\u{001B}(b\\u{202E}c"
        );
    }

    #[test]
    fn prose_is_safe_in_a_table_cell() {
        assert_eq!(markdown_table_prose("a | b"), r"a \| b");
        assert_eq!(markdown_table_prose("`a|b`"), r"`a\|b`");
        assert_eq!(
            markdown_table_prose(" first\r\nsecond\rthird\n"),
            "first second third"
        );
        assert_eq!(markdown_table_prose("é🦀\tx"), "é🦀\tx");
    }
}
