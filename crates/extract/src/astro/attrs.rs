//! The attributes of an Astro `<script>` or `<style>` tag.

use std::ops::Range;

pub(super) struct Attr<'a> {
    pub name: &'a str,
    pub value: AttrValue<'a>,
}

pub(super) enum AttrValue<'a> {
    /// `is:inline`
    Missing,
    /// `lang="scss"` or `lang=scss`, with the position of the text in the tag.
    Text(&'a str, usize),
    /// `lang={name}`, `` lang=`scss` ``, `{name}` or `{...attributes}`.
    Expression,
}

impl<'a> Attr<'a> {
    pub fn text(&self) -> Option<&'a str> {
        match self.value {
            AttrValue::Text(text, _) => Some(text),
            _ => None,
        }
    }
}

/// Read the attributes in source order. Text in a value never counts as an
/// attribute name. The names are case-sensitive, as in Astro.
pub(super) fn parse(source: &str) -> Vec<Attr<'_>> {
    let bytes = source.as_bytes();
    let mut attrs = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            byte if byte.is_ascii_whitespace() || byte == b'/' || byte == b'=' => at += 1,
            b'{' => {
                let end = super::brace_body_end(bytes, at);
                attrs.push(Attr {
                    name: &source[at + 1..end],
                    value: AttrValue::Expression,
                });
                at = end + 1;
            }
            _ => {
                let name = until(bytes, at, |byte| byte.is_ascii_whitespace() || byte == b'=');
                at = name.end;
                let equals = until(bytes, at, |byte| !byte.is_ascii_whitespace()).end;
                let mut value = AttrValue::Missing;
                if bytes.get(equals) == Some(&b'=') {
                    let start = until(bytes, equals + 1, |byte| !byte.is_ascii_whitespace()).end;
                    (value, at) = parse_value(source, start);
                }
                attrs.push(Attr {
                    name: &source[name],
                    value,
                });
            }
        }
    }
    attrs
}

/// Return the value at `start` and the position after it.
fn parse_value(source: &str, start: usize) -> (AttrValue<'_>, usize) {
    let bytes = source.as_bytes();
    match bytes.get(start) {
        None => (AttrValue::Missing, start),
        Some(b'{') => (
            AttrValue::Expression,
            super::brace_body_end(bytes, start) + 1,
        ),
        Some(b'`') => (
            AttrValue::Expression,
            until(bytes, start + 1, |byte| byte == b'`').end + 1,
        ),
        Some(&quote @ (b'"' | b'\'')) => {
            let text = until(bytes, start + 1, |byte| byte == quote);
            let end = text.end + 1;
            (AttrValue::Text(&source[text.clone()], text.start), end)
        }
        Some(_) => {
            let text = until(bytes, start, |byte| byte.is_ascii_whitespace());
            (AttrValue::Text(&source[text.clone()], text.start), text.end)
        }
    }
}

fn until(bytes: &[u8], start: usize, is_end: impl Fn(u8) -> bool) -> Range<usize> {
    let start = start.min(bytes.len());
    let len = bytes[start..].iter().position(|&byte| is_end(byte));
    start..len.map_or(bytes.len(), |len| start + len)
}
