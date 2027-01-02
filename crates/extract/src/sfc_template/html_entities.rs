//! HTML5 character reference decoding for SFC template attribute values.

use std::borrow::Cow;

/// Decode HTML5 character references inside an attribute value.
///
/// Follows the WHATWG HTML5 attribute-value rules:
/// - Numeric references (`&#45;`, `&#x27;`, `&#X2D;`) decode with an optional
///   trailing semicolon and remap C1 controls (`0x80..=0x9F`) and invalid
///   scalar values to the HTML5 replacement characters.
/// - Named references with a trailing semicolon (`&apos;`, `&quot;`, `&amp;`)
///   decode against a curated subset covering XML core, ASCII punctuation, and
///   common HTML4/HTML5 named references.
/// - Common legacy HTML4 named references without a trailing semicolon decode
///   only when the next byte is not `=` and not an ASCII alphanumeric character.
pub(super) fn decode_html_attribute(value: &str) -> Cow<'_, str> {
    if !value.contains('&') {
        return Cow::Borrowed(value);
    }
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut index = 0usize;
    let mut last_copied = 0usize;

    while index < bytes.len() {
        if bytes[index] != b'&' {
            index += 1;
            continue;
        }
        if let Some((decoded, end)) = decode_reference_at(value, index) {
            out.push_str(&value[last_copied..index]);
            out.push_str(&decoded);
            index = end;
            last_copied = end;
        } else {
            index += 1;
        }
    }

    if last_copied == 0 {
        return Cow::Borrowed(value);
    }
    out.push_str(&value[last_copied..]);
    Cow::Owned(out)
}

fn decode_reference_at(source: &str, start: usize) -> Option<(Cow<'static, str>, usize)> {
    let bytes = source.as_bytes();
    let next = *bytes.get(start + 1)?;
    if next == b'#' {
        let (ch, end) = decode_numeric_reference(bytes, start + 2)?;
        return Some((Cow::Owned(ch.to_string()), end));
    }
    if next.is_ascii_alphabetic() {
        return decode_named_reference(source, start + 1);
    }
    None
}

fn decode_numeric_reference(bytes: &[u8], start: usize) -> Option<(char, usize)> {
    let first = *bytes.get(start)?;
    let (radix, mut index) = if matches!(first, b'x' | b'X') {
        (16u32, start + 1)
    } else {
        (10u32, start)
    };
    let digits_start = index;
    let mut value: u32 = 0;
    while let Some(&byte) = bytes.get(index) {
        let Some(digit) = (byte as char).to_digit(radix) else {
            break;
        };
        value = value.saturating_mul(radix).saturating_add(digit);
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    if bytes.get(index) == Some(&b';') {
        index += 1;
    }
    Some((html5_numeric_char(value), index))
}

/// Map a parsed numeric character reference to its HTML5 replacement character.
fn html5_numeric_char(code: u32) -> char {
    match code {
        0x00 | 0xD800..=0xDFFF => '\u{FFFD}',
        0x80..=0x9F => C1_REPLACEMENTS[(code - 0x80) as usize],
        cp if cp > 0x10_FFFF => '\u{FFFD}',
        cp => char::from_u32(cp).unwrap_or('\u{FFFD}'),
    }
}

/// WHATWG HTML5 numeric character reference table for `0x80..=0x9F`.
const C1_REPLACEMENTS: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

fn decode_named_reference(source: &str, name_start: usize) -> Option<(Cow<'static, str>, usize)> {
    let bytes = source.as_bytes();
    let mut end = name_start;
    while end < bytes.len() && end - name_start < MAX_ENTITY_NAME_LEN {
        let byte = bytes[end];
        if byte == b';' {
            let name = &source[name_start..end];
            if let Ok(pos) = NAMED_ENTITIES.binary_search_by_key(&name, |(k, _)| *k) {
                return Some((Cow::Borrowed(NAMED_ENTITIES[pos].1), end + 1));
            }
            break;
        }
        if !byte.is_ascii_alphanumeric() {
            break;
        }
        end += 1;
    }

    // Legacy semicolon-less named references in attribute values decode only
    // when not followed by `=` or an ASCII alphanumeric character.
    let candidate = &source[name_start..end];
    for len in (2..=candidate.len().min(MAX_LEGACY_ENTITY_LEN)).rev() {
        let prefix = &candidate[..len];
        let next = bytes.get(name_start + len).copied();
        if next.is_some_and(|b| b == b'=' || b.is_ascii_alphanumeric()) {
            continue;
        }
        if let Ok(pos) = LEGACY_NAMED_ENTITIES.binary_search_by_key(&prefix, |(k, _)| *k) {
            return Some((
                Cow::Borrowed(LEGACY_NAMED_ENTITIES[pos].1),
                name_start + len,
            ));
        }
    }
    None
}

const MAX_ENTITY_NAME_LEN: usize = 20;
const MAX_LEGACY_ENTITY_LEN: usize = 6;

/// Sorted HTML5 named character references (XML core, ASCII punctuation, and
/// common HTML4/HTML5 entities).
const NAMED_ENTITIES: &[(&str, &str)] = &[
    ("AMP", "&"),
    ("COPY", "\u{00A9}"),
    ("DiacriticalGrave", "`"),
    ("GT", ">"),
    ("Hat", "^"),
    ("LT", "<"),
    ("NewLine", "\n"),
    ("NonBreakingSpace", "\u{00A0}"),
    ("QUOT", "\""),
    ("REG", "\u{00AE}"),
    ("TRADE", "\u{2122}"),
    ("Tab", "\t"),
    ("VerticalLine", "|"),
    ("amp", "&"),
    ("apos", "'"),
    ("ast", "*"),
    ("bsol", "\\"),
    ("bull", "\u{2022}"),
    ("cent", "\u{00A2}"),
    ("colon", ":"),
    ("comma", ","),
    ("commat", "@"),
    ("copy", "\u{00A9}"),
    ("dash", "\u{2010}"),
    ("deg", "\u{00B0}"),
    ("divide", "\u{00F7}"),
    ("dollar", "$"),
    ("equals", "="),
    ("euro", "\u{20AC}"),
    ("excl", "!"),
    ("grave", "`"),
    ("gt", ">"),
    ("hellip", "\u{2026}"),
    ("hyphen", "\u{2010}"),
    ("laquo", "\u{00AB}"),
    ("lbrace", "{"),
    ("lbrack", "["),
    ("lcub", "{"),
    ("ldquo", "\u{201C}"),
    ("lowbar", "_"),
    ("lpar", "("),
    ("lsqb", "["),
    ("lsquo", "\u{2018}"),
    ("lt", "<"),
    ("mdash", "\u{2014}"),
    ("midast", "*"),
    ("middot", "\u{00B7}"),
    ("minus", "\u{2212}"),
    ("nbsp", "\u{00A0}"),
    ("ndash", "\u{2013}"),
    ("num", "#"),
    ("para", "\u{00B6}"),
    ("percnt", "%"),
    ("period", "."),
    ("plus", "+"),
    ("plusmn", "\u{00B1}"),
    ("pound", "\u{00A3}"),
    ("quest", "?"),
    ("quot", "\""),
    ("raquo", "\u{00BB}"),
    ("rbrace", "}"),
    ("rbrack", "]"),
    ("rcub", "}"),
    ("rdquo", "\u{201D}"),
    ("reg", "\u{00AE}"),
    ("rpar", ")"),
    ("rsqb", "]"),
    ("rsquo", "\u{2019}"),
    ("sect", "\u{00A7}"),
    ("semi", ";"),
    ("sol", "/"),
    ("tilde", "\u{02DC}"),
    ("times", "\u{00D7}"),
    ("trade", "\u{2122}"),
    ("verbar", "|"),
    ("vert", "|"),
    ("yen", "\u{00A5}"),
];

/// Sorted HTML4 named references that HTML5 decodes without a semicolon.
const LEGACY_NAMED_ENTITIES: &[(&str, &str)] = &[
    ("AMP", "&"),
    ("COPY", "\u{00A9}"),
    ("GT", ">"),
    ("LT", "<"),
    ("QUOT", "\""),
    ("REG", "\u{00AE}"),
    ("amp", "&"),
    ("cent", "\u{00A2}"),
    ("copy", "\u{00A9}"),
    ("deg", "\u{00B0}"),
    ("divide", "\u{00F7}"),
    ("gt", ">"),
    ("laquo", "\u{00AB}"),
    ("lt", "<"),
    ("middot", "\u{00B7}"),
    ("nbsp", "\u{00A0}"),
    ("para", "\u{00B6}"),
    ("plusmn", "\u{00B1}"),
    ("pound", "\u{00A3}"),
    ("quot", "\""),
    ("raquo", "\u{00BB}"),
    ("reg", "\u{00AE}"),
    ("sect", "\u{00A7}"),
    ("times", "\u{00D7}"),
    ("yen", "\u{00A5}"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_tables_are_strictly_sorted() {
        for pair in NAMED_ENTITIES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "NAMED_ENTITIES out of order: {:?} >= {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        for pair in LEGACY_NAMED_ENTITIES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "LEGACY_NAMED_ENTITIES out of order: {:?} >= {:?}",
                pair[0].0,
                pair[1].0
            );
        }
    }

    #[test]
    fn decodes_named_and_numeric_attribute_references() {
        assert_eq!(decode_html_attribute("button"), "button");
        assert!(matches!(decode_html_attribute("button"), Cow::Borrowed(_)));
        assert_eq!(decode_html_attribute("&apos;button&apos;"), "'button'");
        assert_eq!(decode_html_attribute("&quot;button&quot;"), "\"button\"");
        assert_eq!(decode_html_attribute("&#39;button&#39;"), "'button'");
        assert_eq!(decode_html_attribute("&#x27;button&#X27;"), "'button'");
        assert_eq!(decode_html_attribute("r&amp;d"), "r&d");
        assert_eq!(decode_html_attribute("row&#45;label"), "row-label");
        assert_eq!(decode_html_attribute("row&#x2d;label"), "row-label");
        assert_eq!(
            decode_html_attribute("a &lt; b &amp;&amp; c &gt; d"),
            "a < b && c > d"
        );
    }

    #[test]
    fn respects_html5_attribute_semicolon_and_invalid_codepoint_rules() {
        // Legacy named reference before `=` or alphanumeric stays literal in attributes.
        assert_eq!(decode_html_attribute("?a=1&copy=2"), "?a=1&copy=2");
        assert_eq!(decode_html_attribute("r&d"), "r&d");
        assert_eq!(decode_html_attribute("a&unknown;b"), "a&unknown;b");
        assert_eq!(decode_html_attribute("&#0;"), "\u{FFFD}");
        assert_eq!(decode_html_attribute("&#xD800;"), "\u{FFFD}");
        assert_eq!(decode_html_attribute("&#x110000;"), "\u{FFFD}");
        assert_eq!(decode_html_attribute("&#x80;"), "\u{20AC}");
    }
}
