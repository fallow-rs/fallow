pub(super) fn scan_curly_section(
    source: &str,
    start: usize,
    opening_len: usize,
    closing_len: usize,
) -> Option<(&str, usize)> {
    debug_assert!(opening_len == 1 || opening_len == 2);
    debug_assert!(closing_len == 1 || closing_len == 2);

    scan_delimited_section(
        source,
        start,
        DelimitedSectionSpec {
            opening_len,
            closing_len,
            open_byte: b'{',
            close_byte: b'}',
        },
    )
}

pub(super) fn scan_bracket_section(source: &str, start: usize) -> Option<(&str, usize)> {
    scan_delimited_section(source, start, DelimitedSectionSpec::single(b'[', b']'))
}

/// Find the key after an each pattern. Comments may contain parentheses.
pub(super) fn each_key_start(source: &str, mut index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut state = DelimitedScanState::default();
    while let Some(&byte) = bytes.get(index) {
        if let Some(next) = state
            .consume_context(bytes, index, byte)
            .or_else(|| state.start_comment(bytes, index, byte))
        {
            index = next;
        } else if byte == b'(' {
            return Some(index);
        } else {
            index += 1;
        }
    }
    None
}

/// Scan a parenthesized section `(...)` starting at the `(` at `start`, returning
/// the inner text and the index just past the closing `)`. Quote- and
/// nesting-aware, so a `)` inside a string or a nested `(...)` does not close
/// early. Used for Vue SFC `<style>` `v-bind(expr)` extraction.
pub(super) fn scan_paren_section(source: &str, start: usize) -> Option<(&str, usize)> {
    scan_delimited_section(source, start, DelimitedSectionSpec::single(b'(', b')'))
}

#[derive(Clone, Copy)]
struct DelimitedSectionSpec {
    opening_len: usize,
    closing_len: usize,
    open_byte: u8,
    close_byte: u8,
}

impl DelimitedSectionSpec {
    const fn single(open_byte: u8, close_byte: u8) -> Self {
        Self {
            opening_len: 1,
            closing_len: 1,
            open_byte,
            close_byte,
        }
    }
}

fn scan_delimited_section(
    source: &str,
    start: usize,
    spec: DelimitedSectionSpec,
) -> Option<(&str, usize)> {
    debug_assert_eq!(source.as_bytes().get(start), Some(&spec.open_byte));

    let bytes = source.as_bytes();
    let mut index = start + spec.opening_len;
    let mut nested_delimiters = 0_u32;
    let mut state = DelimitedScanState::default();

    while index < bytes.len() {
        crate::cost::walk_step();
        let byte = bytes[index];

        if let Some(next_index) = state.consume_context(bytes, index, byte) {
            index = next_index;
            continue;
        }

        if let Some(next_index) = state.start_comment(bytes, index, byte) {
            index = next_index;
            continue;
        }

        match byte {
            b'\'' => {
                state = DelimitedScanState::Quote(b'\'');
            }
            b'"' => {
                state = DelimitedScanState::Quote(b'"');
            }
            b'`' => {
                state = DelimitedScanState::Quote(b'`');
            }
            b if b == spec.open_byte => nested_delimiters += 1,
            b if b == spec.close_byte => {
                if nested_delimiters == 0 {
                    if spec.closing_len == 1 {
                        return Some((&source[start + spec.opening_len..index], index + 1));
                    }
                    if bytes.get(index + 1) == Some(&spec.close_byte) {
                        return Some((&source[start + spec.opening_len..index], index + 2));
                    }
                } else {
                    nested_delimiters -= 1;
                }
            }
            _ => {}
        }

        index += 1;
    }

    None
}

#[derive(Default)]
enum DelimitedScanState {
    #[default]
    Code,
    Quote(u8),
    Escape(u8),
    LineComment,
    BlockComment,
}

impl DelimitedScanState {
    fn consume_context(&mut self, bytes: &[u8], index: usize, byte: u8) -> Option<usize> {
        match *self {
            Self::Code => return None,
            Self::LineComment if byte == b'\n' => *self = Self::Code,
            Self::BlockComment if byte == b'*' && bytes.get(index + 1) == Some(&b'/') => {
                *self = Self::Code;
                return Some(index + 2);
            }
            Self::Escape(quote) => *self = Self::Quote(quote),
            Self::Quote(quote) if byte == b'\\' => *self = Self::Escape(quote),
            Self::Quote(quote) if byte == quote => *self = Self::Code,
            _ => {}
        }
        Some(index + 1)
    }

    fn start_comment(&mut self, bytes: &[u8], index: usize, byte: u8) -> Option<usize> {
        if byte != b'/' {
            return None;
        }
        *self = match bytes.get(index + 1)? {
            b'/' => Self::LineComment,
            b'*' => Self::BlockComment,
            _ => return None,
        };
        Some(index + 2)
    }
}

/// Whether the `<` at `start` opens markup. The HTML tokenizer treats a `<`
/// that is not followed by an ASCII letter, `/`, `!`, or `?` as text, so
/// `a < b` in template text does not start a tag.
pub(super) fn is_html_tag_start(source: &str, start: usize) -> bool {
    let bytes = source.as_bytes();
    bytes.get(start) == Some(&b'<')
        && bytes
            .get(start + 1)
            .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?'))
}

pub(super) fn scan_html_tag(source: &str, start: usize) -> Option<(&str, usize)> {
    debug_assert_eq!(source.as_bytes().get(start), Some(&b'<'));

    let bytes = source.as_bytes();
    let mut index = start + 1;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    while index < bytes.len() {
        crate::cost::walk_step();
        let byte = bytes[index];
        if escape {
            escape = false;
            index += 1;
            continue;
        }

        if in_single {
            if byte == b'\\' {
                escape = true;
            } else if byte == b'\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }

        if in_double {
            if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                in_double = false;
            }
            index += 1;
            continue;
        }

        if byte == b'{' {
            let (_, next_index) = scan_curly_section(source, index, 1, 1)?;
            index = next_index;
            continue;
        }

        match byte {
            b'\'' => {
                in_single = true;
                index += 1;
            }
            b'"' => {
                in_double = true;
                index += 1;
            }
            b'>' => return Some((&source[start..=index], index + 1)),
            _ => index += 1,
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{scan_bracket_section, scan_curly_section, scan_html_tag};

    #[test]
    fn scans_svelte_brace_section_with_nested_literals() {
        let source = "{handler({ key: `}` })}";
        let (inner, next_index) = scan_curly_section(source, 0, 1, 1).expect("brace section");
        assert_eq!(inner, "handler({ key: `}` })");
        assert_eq!(next_index, source.len());
    }

    #[test]
    fn scans_vue_interpolation_with_nested_comments() {
        let source = "{{ format(/* } */ value) }}";
        let (inner, next_index) = scan_curly_section(source, 0, 2, 2).expect("interpolation");
        assert_eq!(inner, " format(/* } */ value) ");
        assert_eq!(next_index, source.len());
    }

    #[test]
    fn scans_curly_sections_with_quoted_braces() {
        let source = r#"{format("}")}"#;
        let (inner, next_index) = scan_curly_section(source, 0, 1, 1).expect("expression");
        assert_eq!(inner, r#"format("}")"#);
        assert_eq!(next_index, source.len());
    }

    #[test]
    fn scans_curly_sections_with_ternary_empty_string_branch() {
        let source = "{cond ? inTernary() : ''}</p>";
        let (inner, next_index) = scan_curly_section(source, 0, 1, 1).expect("expression");
        assert_eq!(inner, "cond ? inTernary() : ''");
        assert_eq!(next_index, "{cond ? inTernary() : ''}".len());
    }

    #[test]
    fn scans_bracket_sections_with_nested_indexing() {
        let source = r#"[fieldMap[current["name"]]]"#;
        let (inner, next_index) = scan_bracket_section(source, 0).expect("bracket section");
        assert_eq!(inner, r#"fieldMap[current["name"]]"#);
        assert_eq!(next_index, source.len());
    }

    #[test]
    fn scans_html_tags_with_quoted_angle_brackets() {
        let source = r#"<Comp title="a > b" data-id='x>y'>"#;
        let (tag, next_index) = scan_html_tag(source, 0).expect("tag");
        assert_eq!(tag, source);
        assert_eq!(next_index, source.len());
    }

    #[test]
    fn scans_html_tags_with_braced_expressions() {
        let source = r"<button disabled={count > limit}>{label}</button>";
        let (tag, next_index) = scan_html_tag(source, 0).expect("tag");
        assert_eq!(tag, r"<button disabled={count > limit}>");
        assert_eq!(next_index, r"<button disabled={count > limit}>".len());
    }
}
