use std::ops::Range;

pub(super) struct Block {
    pub start: usize,
    pub attrs: Range<usize>,
    pub body: Range<usize>,
    pub end: usize,
    self_closing: bool,
}

#[derive(Clone, Copy)]
enum CloseKind {
    Plain,
    Slash { value_eq: Option<usize> },
}

#[derive(Clone, Copy)]
struct OpenEnd {
    end: usize,
    kind: CloseKind,
}

fn is_tag_name_boundary(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>')
}

/// Return the byte index of an `=` that binds the `/` at `slash_pos` into an
/// unquoted attribute value (`attr=val/`, `attr= val/`, or `attr= /`).
/// Stopping at `>` keeps the total work across all `/>` sites O(n).
fn unquoted_value_eq_before_slash(bytes: &[u8], slash_pos: usize) -> Option<usize> {
    let mut idx = slash_pos;
    if idx == 0 {
        return None;
    }
    let prev = bytes[idx - 1];
    if matches!(prev, b'"' | b'\'' | b'}' | b'>') {
        return None;
    }
    if !prev.is_ascii_whitespace() {
        while idx > 0 {
            let byte = bytes[idx - 1];
            if byte == b'=' {
                return Some(idx - 1);
            }
            if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b'}' | b'>') {
                break;
            }
            idx -= 1;
        }
        if idx == 0 || !bytes[idx - 1].is_ascii_whitespace() {
            return None;
        }
    }
    while idx > 0 && bytes[idx - 1].is_ascii_whitespace() {
        idx -= 1;
    }
    if idx > 0 && bytes[idx - 1] == b'=' {
        Some(idx - 1)
    } else {
        None
    }
}

/// Resolve quoted opening tags backwards so failed candidates never rescan a suffix.
///
/// A `>` inside a quoted value or a `{ ... }` attribute expression does not end
/// the tag. Astro allows `define:vars={{ f: () => 1 }}`, so each `{` takes the
/// tag end that follows its matching `}`. The brace stack keeps the scan linear.
fn openings(source: &str, prefix: &regex::Regex) -> Vec<Block> {
    let bytes = source.as_bytes();
    let mut tags: Vec<_> = prefix
        .find_iter(source)
        .filter(|m| {
            m.end() < bytes.len()
                && !bytes[m.start() + 1].is_ascii_uppercase()
                && is_tag_name_boundary(bytes[m.end()])
        })
        .map(|m| Block {
            start: m.start(),
            attrs: m.end()..m.end(),
            body: m.end()..m.end(),
            end: 0,
            self_closing: false,
        })
        .collect();
    if tags.is_empty() {
        return tags;
    }
    let mut pending = tags.len();
    let mut end: Option<OpenEnd> = None;
    let mut after_single: Option<OpenEnd> = None;
    let mut after_double: Option<OpenEnd> = None;
    let mut after_braces: Vec<Option<OpenEnd>> = Vec::new();
    for (pos, byte) in bytes.iter().copied().enumerate().rev() {
        let after = end;
        end = match byte {
            b'>' => {
                let kind = if pos > 0 && bytes[pos - 1] == b'/' {
                    CloseKind::Slash {
                        value_eq: unquoted_value_eq_before_slash(bytes, pos - 1),
                    }
                } else {
                    CloseKind::Plain
                };
                Some(OpenEnd { end: pos + 1, kind })
            }
            b'\'' => {
                let paired = after_single;
                after_single = after;
                paired
            }
            b'"' => {
                let paired = after_double;
                after_double = after;
                paired
            }
            b'}' => {
                after_braces.push(after);
                after
            }
            b'{' => after_braces.pop().unwrap_or(after),
            _ => end,
        };
        if pending > 0 && tags[pending - 1].attrs.start == pos {
            pending -= 1;
            if let Some(open_end) = end {
                let attrs_start = tags[pending].attrs.start;
                let self_closing = match open_end.kind {
                    CloseKind::Plain => false,
                    CloseKind::Slash { value_eq } => {
                        open_end.end >= attrs_start + 2
                            && value_eq.is_none_or(|eq| eq < attrs_start)
                    }
                };
                let attrs_end = if self_closing {
                    open_end.end - 2
                } else {
                    open_end.end - 1
                };
                tags[pending].attrs.end = attrs_end;
                tags[pending].body = open_end.end..open_end.end;
                tags[pending].end = open_end.end;
                tags[pending].self_closing = self_closing;
            }
        }
    }
    tags.retain(|tag| tag.end != 0);
    tags
}

pub(super) fn scan(
    source: &str,
    prefix: &regex::Regex,
    closing: Option<&regex::Regex>,
) -> Vec<Block> {
    let mut tags = openings(source, prefix);
    let closes: Vec<_> = closing
        .into_iter()
        .flat_map(|regex| regex.find_iter(source))
        .collect();
    let mut cursor = 0;
    tags.retain_mut(|tag| {
        if tag.start < cursor {
            return false;
        }
        if !tag.self_closing && closing.is_some() {
            let index = closes.partition_point(|m| m.start() < tag.end);
            let Some(close) = closes.get(index) else {
                return false;
            };
            tag.body.end = close.start();
            tag.end = close.end();
        }
        cursor = tag.end;
        true
    });
    tags
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::scan;
    use crate::astro::{SCRIPT_CLOSE_RE, SCRIPT_PREFIX_RE, STYLE_CLOSE_RE, STYLE_PREFIX_RE};

    #[test]
    fn self_closing_script_and_style_tags_do_not_consume_later_closing_tags() {
        let source = concat!(
            r#"<script is:inline src="/init.js" />"#,
            "\n<main>{label}</main>\n",
            "<script>import './boot';</script>\n",
            "<style is:inline />\n",
            "<style>.box { color: red; }</style>",
        );

        let scripts = scan(source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(scripts.len(), 2);
        assert_eq!(
            &source[scripts[0].start..scripts[0].end],
            r#"<script is:inline src="/init.js" />"#
        );
        assert_eq!(
            &source[scripts[0].attrs.clone()],
            r#" is:inline src="/init.js" "#
        );
        assert!(source[scripts[0].body.clone()].is_empty());
        assert_eq!(&source[scripts[1].body.clone()], "import './boot';");

        let styles = scan(source, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE));
        assert_eq!(styles.len(), 2);
        assert!(source[styles[0].body.clone()].is_empty());
        assert_eq!(&source[styles[1].body.clone()], ".box { color: red; }");
    }

    #[test]
    fn self_closing_forms_vs_slashes_in_attribute_values() {
        let source = concat!(
            "<script/>",
            r#"<script src="./a.ts"/>"#,
            "<script define:vars={{ x }}/>",
            "<script is:inline/>",
            "<script data-path=assets />",
            r#"<script data-dir="/dir/">const a = 1;</script>"#,
            "<script data-url=https://example.com/>const b = 2;</script>",
            "<script data-path= assets/>const c = 3;</script>",
            "<script data-path= />const d = 4;</script>",
        );

        let blocks = scan(source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(blocks.len(), 9);
        assert_eq!(&source[blocks[0].attrs.clone()], "");
        assert!(source[blocks[0].body.clone()].is_empty());
        assert_eq!(&source[blocks[1].attrs.clone()], r#" src="./a.ts""#);
        assert!(source[blocks[1].body.clone()].is_empty());
        assert_eq!(&source[blocks[2].attrs.clone()], " define:vars={{ x }}");
        assert!(source[blocks[2].body.clone()].is_empty());
        assert_eq!(&source[blocks[3].attrs.clone()], " is:inline");
        assert!(source[blocks[3].body.clone()].is_empty());
        assert_eq!(&source[blocks[4].attrs.clone()], " data-path=assets ");
        assert!(source[blocks[4].body.clone()].is_empty());
        assert_eq!(&source[blocks[5].body.clone()], "const a = 1;");
        assert_eq!(&source[blocks[6].body.clone()], "const b = 2;");
        assert_eq!(&source[blocks[7].body.clone()], "const c = 3;");
        assert_eq!(&source[blocks[8].body.clone()], "const d = 4;");
    }

    #[test]
    fn greater_than_inside_attribute_expressions_does_not_end_the_tag() {
        let source = concat!(
            "<script is:inline define:vars={{ f: () => 1 }} />\n",
            "<p>{label}</p>\n",
            "<script define:vars={{ big: count > 1, nested: { a: '>' } }}>const a = 1;</script>\n",
            "<script>const b = 2;</script>",
        );

        let blocks = scan(source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(blocks.len(), 3);
        assert_eq!(
            &source[blocks[0].attrs.clone()],
            " is:inline define:vars={{ f: () => 1 }} "
        );
        assert!(source[blocks[0].body.clone()].is_empty());
        assert_eq!(
            &source[blocks[1].attrs.clone()],
            " define:vars={{ big: count > 1, nested: { a: '>' } }}"
        );
        assert_eq!(&source[blocks[1].body.clone()], "const a = 1;");
        assert_eq!(&source[blocks[2].body.clone()], "const b = 2;");
    }

    #[test]
    fn component_and_custom_element_tags_are_not_scanned_as_native_blocks() {
        let source = concat!(
            "<script.Card />\n",
            "<style.Card />\n",
            "<Script src=\"./c.js\" />\n",
            "<Style />\n",
            "<script-widget />\n",
            "<style-widget />\n",
        );

        assert!(scan(source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE)).is_empty());
        assert!(scan(source, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE)).is_empty());
    }

    #[test]
    fn leading_whitespace_before_compact_self_closing_tags_does_not_underflow() {
        let compact = "\n<script/>";
        let blocks = scan(compact, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(blocks.len(), 1);
        assert_eq!(&compact[blocks[0].start..blocks[0].end], "<script/>");
        assert!(compact[blocks[0].attrs.clone()].is_empty());
        assert!(compact[blocks[0].body.clone()].is_empty());

        let with_other_tag = "\n<br/>\n<script>const x = 1;</script>";
        let blocks = scan(with_other_tag, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(blocks.len(), 1);
        assert_eq!(&with_other_tag[blocks[0].body.clone()], "const x = 1;");
    }

    #[test]
    fn repeated_script_prefixes_before_self_closing_suffix_stay_fast() {
        use std::time::{Duration, Instant};

        let repeated = "<script/".repeat(20_000);
        let source = format!("<script>const s = \"{repeated}a/>\";</script>");
        let start = Instant::now();
        let blocks = scan(&source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE));
        assert_eq!(blocks.len(), 1);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "repeated script prefixes exceeded extraction budget"
        );
    }
}
