//! The Tailwind `@config` and `@plugin` at-rules of a stylesheet source.
//!
//! The scan reads the authored source, because the flat stylesheet of a Sass or
//! Less file has no at-rule without a block.

use super::markup_scan::{CssScanKind, preprocessor_source_of};

/// The JavaScript files that a stylesheet loads into Tailwind.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct TailwindDirectives {
    /// The `@config` paths. A path that Fallow cannot read is empty.
    pub(super) configs: Vec<String>,
    pub(super) has_plugin: bool,
}

impl TailwindDirectives {
    pub(super) fn of_file(source: &str, kind: CssScanKind) -> Self {
        let mut found = Self::default();
        if !(source.contains("@config") || source.contains("@plugin")) {
            return found;
        }
        match kind {
            CssScanKind::Css => found.scan(source, false),
            CssScanKind::Sfc => {
                if let Some(css) = fallow_extract::sfc_css::sfc_virtual_stylesheet(source) {
                    found.scan(&css, false);
                }
            }
            CssScanKind::Preprocessor | CssScanKind::CssInJs => {}
        }
        if let Some(preprocessor) = preprocessor_source_of(source, kind) {
            found.scan(&preprocessor, true);
        }
        found
    }

    /// Add the at-rules of `source` outside comments, strings and `url()`. Sass
    /// and Less also have `//` comments.
    fn scan(&mut self, source: &str, has_line_comments: bool) {
        let bytes = source.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if let Some(end) = comment_end(bytes, at, has_line_comments) {
                at = end;
                continue;
            }
            match bytes[at] {
                b'\\' => at += 2,
                b'"' | b'\'' => at = string_end(bytes, at),
                b'(' if is_url_function(bytes, at) => at = url_end(bytes, at),
                b'@' => {
                    let start = at + 1;
                    at = start;
                    while bytes.get(at).is_some_and(|byte| is_name_byte(*byte)) {
                        at += 1;
                    }
                    match &bytes[start..at] {
                        b"plugin" => self.has_plugin = true,
                        b"config" => {
                            at = prelude_start(bytes, at, has_line_comments);
                            self.configs
                                .push(quoted_path(source, at).unwrap_or_default().to_owned());
                        }
                        _ => {}
                    }
                }
                _ => at += 1,
            }
        }
    }
}

/// A byte of an at-rule name. An escape makes another name.
const fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'\\') || !byte.is_ascii()
}

fn comment_end(bytes: &[u8], at: usize, has_line_comments: bool) -> Option<usize> {
    let rest = &bytes[at..];
    if rest.starts_with(b"/*") {
        let end = rest[2..].windows(2).position(|pair| pair == b"*/");
        return Some(end.map_or(bytes.len(), |end| at + 2 + end + 2));
    }
    (has_line_comments && rest.starts_with(b"//")).then(|| {
        rest.iter()
            .position(|byte| matches!(byte, b'\n' | b'\r'))
            .map_or(bytes.len(), |end| at + end)
    })
}

/// The offset after the string that starts at `at`. A line break without an
/// escape ends a string that has no closing quote.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let quote = bytes[at];
    let mut end = at + 1;
    while let Some(&byte) = bytes.get(end) {
        match byte {
            b'\\' => end += 2,
            b'\n' | b'\r' => return end,
            _ if byte == quote => return end + 1,
            _ => end += 1,
        }
    }
    bytes.len()
}

fn is_url_function(bytes: &[u8], open: usize) -> bool {
    let Some(name) = open.checked_sub(3) else {
        return false;
    };
    bytes[name..open].eq_ignore_ascii_case(b"url")
        && !name
            .checked_sub(1)
            .is_some_and(|before| is_name_byte(bytes[before]))
}

/// The offset after an unquoted `url()`, or of the quote of a quoted one.
fn url_end(bytes: &[u8], open: usize) -> usize {
    let mut at = open + 1;
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    if matches!(bytes.get(at), Some(b'"' | b'\'')) {
        return at;
    }
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\\' => at += 2,
            b')' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

fn prelude_start(bytes: &[u8], mut at: usize, has_line_comments: bool) -> usize {
    loop {
        if bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        } else if let Some(end) = comment_end(bytes, at.min(bytes.len()), has_line_comments) {
            at = end;
        } else {
            return at;
        }
    }
}

/// The text of the string at `at`. `None` for another prelude, for a string
/// without a closing quote, and for a string with an escape.
fn quoted_path(source: &str, at: usize) -> Option<&str> {
    let bytes = source.as_bytes();
    let quote = *bytes.get(at).filter(|byte| matches!(byte, b'"' | b'\''))?;
    let end = string_end(bytes, at);
    let closing = end.checked_sub(1).filter(|closing| *closing > at)?;
    (bytes.get(closing) == Some(&quote))
        .then(|| &source[at + 1..closing])
        .filter(|path| !path.contains('\\'))
}
