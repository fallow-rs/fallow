//! Shared JSON path post-processing for output contracts.

use std::borrow::Cow;

use memchr::memmem::Finder;

/// Recursively strip a project-root prefix from all string values in a JSON
/// tree.
///
/// This keeps machine output relative to the analyzed root even when upstream
/// analysis stages temporarily carry absolute paths.
pub fn strip_root_prefix(value: &mut serde_json::Value, prefix: &str) {
    strip_with(value, &RootPrefix::new(prefix));
}

/// A root prefix, prepared once for the walk of one JSON tree.
///
/// A report holds many strings that name no path, for example the source
/// fragments of clone groups. The finder of the normalized prefix rejects
/// such a string with one substring search and no allocation.
pub struct RootPrefix<'a> {
    raw: &'a str,
    normalized: String,
    finder: Finder<'static>,
}

impl<'a> RootPrefix<'a> {
    pub fn new(raw: &'a str) -> Self {
        let normalized = raw.replace('\\', "/");
        let finder = Finder::new(normalized.as_bytes()).into_owned();
        Self {
            raw,
            normalized,
            finder,
        }
    }

    /// The byte index of the first match at or after `from`.
    fn find_from(&self, value: &str, from: usize) -> Option<usize> {
        self.finder
            .find(&value.as_bytes()[from..])
            .map(|offset| from + offset)
    }
}

fn strip_with(value: &mut serde_json::Value, prefix: &RootPrefix<'_>) {
    match value {
        serde_json::Value::String(s) => strip_root_prefix_from_string(s, prefix),
        serde_json::Value::Array(items) => {
            for item in items {
                strip_with(item, prefix);
            }
        }
        serde_json::Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if key == "shared_state" {
                    crate::shared_state::normalize_paths(value, prefix.raw);
                    continue;
                }
                if key == VERBATIM_KEY {
                    continue;
                }
                strip_with(value, prefix);
            }
        }
        _ => {}
    }
}

/// The one envelope member whose strings are not paths of the analyzed tree.
///
/// `request_outcomes` echoes what the user asked for (`requested`) and the
/// sentence the CLI printed (`message`), and its contract promises both
/// unchanged. Rewriting them would turn a `--sarif-file` under the root into a
/// path the consumer cannot open from its own working directory, and would
/// make the wire sentence differ from the stderr line it mirrors.
pub const VERBATIM_KEY: &str = "request_outcomes";

/// Strip `prefix` from a string value without allocating when the string needs
/// no change.
pub fn strip_root_prefix_str<'a>(value: &'a str, prefix: &RootPrefix<'_>) -> Cow<'a, str> {
    if let Some(rest) = value.strip_prefix(prefix.raw) {
        return Cow::Borrowed(rest);
    }

    // A JSON path keeps the brackets of a route such as `app/[id]/page.tsx`,
    // so only the separators change here, not the URI escapes.
    if !value.contains('\\') {
        if let Some(rest) = value.strip_prefix(prefix.normalized.as_str()) {
            return Cow::Borrowed(rest);
        }
        if let Some(stripped) = strip_embedded_root_prefixes(value, prefix) {
            return Cow::Owned(stripped);
        }
        return Cow::Borrowed(value);
    }
    let normalized = value.replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix(prefix.normalized.as_str()) {
        return Cow::Owned(rest.to_string());
    }
    if let Some(stripped) = strip_embedded_root_prefixes(&normalized, prefix) {
        return Cow::Owned(stripped);
    }
    Cow::Borrowed(value)
}

fn strip_root_prefix_from_string(value: &mut String, prefix: &RootPrefix<'_>) {
    match strip_root_prefix_str(value.as_str(), prefix) {
        Cow::Borrowed(rest) if rest.len() == value.len() => {}
        Cow::Borrowed(rest) => *value = rest.to_string(),
        Cow::Owned(updated) => *value = updated,
    }
}

/// Normalize a path string to a valid URI: forward slashes and percent-encoded
/// brackets.
///
/// Brackets (`[`, `]`) are not valid in URI path segments per RFC 3986 and
/// cause SARIF / CodeClimate validation warnings for framework routes such as
/// Next.js dynamic segments.
#[must_use]
pub fn normalize_uri(path: &str) -> String {
    path.replace('\\', "/")
        .replace('[', "%5B")
        .replace(']', "%5D")
}

/// Percent-encode raw path segments per RFC 3986 for SARIF `artifactLocation.uri`.
///
/// Preserves `/` path separators (converting `\` to `/`) and percent-encodes
/// reserved, unsafe, and non-ASCII UTF-8 bytes such as `%`, `#`, `?`, spaces,
/// `[`, `]`, `;`, and `:`.
#[must_use]
pub fn encode_sarif_uri(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    if path
        .bytes()
        .all(|byte| byte == b'/' || is_sarif_uri_segment_byte(byte))
    {
        return path.to_owned();
    }

    let mut encoded = String::with_capacity(path.len() + 8);
    for byte in path.bytes() {
        if byte == b'/' || byte == b'\\' {
            encoded.push('/');
        } else if is_sarif_uri_segment_byte(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    encoded
}

/// Percent-decode an RFC 3986 SARIF URI once into a filesystem-style path.
///
/// Malformed percent sequences stay literal so the decoder never panics or
/// drops bytes.
#[must_use]
pub fn decode_sarif_uri(uri: &str) -> String {
    if !uri.contains('%') {
        return uri.to_owned();
    }
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_nibble(bytes[index + 1]), hex_nibble(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| uri.to_owned())
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

const fn is_sarif_uri_segment_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'_'
                | b'.'
                | b'~'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b'='
                | b'@'
        )
}

/// The filesystem path of a [`normalize_uri`] path: the brackets decoded.
///
/// [`normalize_uri`] does not escape `%`, so a file name that holds a
/// literal `%5B` or `%5D` does not round-trip. Such names are rare.
///
/// A diff and a review comment name the file as git does, so a CI finding
/// carries this form.
#[must_use]
pub fn uri_to_path(uri: &str) -> String {
    uri.replace("%5B", "[").replace("%5D", "]")
}

fn strip_embedded_root_prefixes(value: &str, prefix: &RootPrefix<'_>) -> Option<String> {
    let prefix_len = prefix.normalized.len();
    let mut index = prefix.find_from(value, 0)?;
    let mut output = String::with_capacity(value.len());
    let mut changed = false;
    let mut last = 0;

    loop {
        let can_strip = index > 0
            && value[..index]
                .chars()
                .next_back()
                .is_some_and(is_embedded_path_boundary);

        if can_strip {
            output.push_str(&value[last..index]);
            last = index + prefix_len;
            changed = true;
        }

        match prefix.find_from(value, index + prefix_len) {
            Some(next) => index = next,
            None => break,
        }
    }

    if changed {
        output.push_str(&value[last..]);
        Some(output)
    } else {
        None
    }
}

fn is_embedded_path_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | '[' | '{' | ':' | '=')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn strips_root_from_nested_strings() {
        let mut value = json!({
            "path": "/project/src/index.ts",
            "items": ["/project/src/a.ts", { "path": "/project/src/b.ts" }]
        });

        strip_root_prefix(&mut value, "/project/");

        assert_eq!(value["path"], "src/index.ts");
        assert_eq!(value["items"][0], "src/a.ts");
        assert_eq!(value["items"][1]["path"], "src/b.ts");
    }

    #[test]
    fn keeps_route_brackets_when_it_strips_a_windows_root() {
        let mut value = json!("C:\\repo\\app\\blog\\[id]\\page.tsx");

        strip_root_prefix(&mut value, "C:/repo/");

        assert_eq!(value, json!("app/blog/[id]/page.tsx"));
    }

    #[test]
    fn rewrites_embedded_path_strings() {
        let mut value = json!("See /project/src/a.ts and /project/src/b.ts");

        strip_root_prefix(&mut value, "/project/");

        assert_eq!(value, json!("See src/a.ts and src/b.ts"));
    }

    #[test]
    fn leaves_request_outcomes_verbatim_while_stripping_its_siblings() {
        let mut value = json!({
            "path": "/project/src/index.ts",
            "request_outcomes": {
                "sarif-file": {
                    "requested": "/project/out/results.sarif",
                    "message": "failed to write SARIF file '/project/out/results.sarif'"
                }
            }
        });

        strip_root_prefix(&mut value, "/project/");

        assert_eq!(value["path"], "src/index.ts");
        let entry = &value["request_outcomes"]["sarif-file"];
        assert_eq!(entry["requested"], "/project/out/results.sarif");
        assert_eq!(
            entry["message"],
            "failed to write SARIF file '/project/out/results.sarif'"
        );
    }

    #[test]
    fn strips_a_windows_root_from_a_forward_slash_path() {
        let mut value = json!("C:/repo/src/index.ts");

        strip_root_prefix(&mut value, "C:\\repo\\");

        assert_eq!(value, json!("src/index.ts"));
    }

    #[test]
    fn rewrites_embedded_windows_paths_with_forward_slashes() {
        let mut value = json!("See C:\\repo\\src\\a.ts and C:\\repo\\b.ts");

        strip_root_prefix(&mut value, "C:/repo/");

        assert_eq!(value, json!("See src/a.ts and b.ts"));
    }

    #[test]
    fn keeps_an_embedded_root_that_follows_no_boundary() {
        let mut value = json!("x/project/src/a.ts, (/project/src/b.ts)");

        strip_root_prefix(&mut value, "/project/");

        assert_eq!(value, json!("x/project/src/a.ts, (src/b.ts)"));
    }

    #[test]
    fn normalize_uri_rewrites_backslashes_and_brackets() {
        assert_eq!(
            normalize_uri("app\\[lang]\\posts\\[id].tsx"),
            "app/%5Blang%5D/posts/%5Bid%5D.tsx"
        );
    }

    #[test]
    fn encode_sarif_uri_encodes_rfc3986_segments_once_and_keeps_normalize_uri_untouched() {
        let cases = [
            (
                "src/#hash?query&equals=.ts",
                "src/%23hash%3Fquery&equals=.ts",
            ),
            ("src/what?query.ts", "src/what%3Fquery.ts"),
            ("src/percent%25.ts", "src/percent%2525.ts"),
            ("src/100% done.ts", "src/100%25%20done.ts"),
            ("src/space name.ts", "src/space%20name.ts"),
            (
                "src/\u{65e5}\u{672c}\u{8a9e}-\u{e9}.ts",
                "src/%E6%97%A5%E6%9C%AC%E8%AA%9E-%C3%A9.ts",
            ),
            ("src/[brackets].ts", "src/%5Bbrackets%5D.ts"),
            ("src/item;1:2.ts", "src/item%3B1%3A2.ts"),
            ("app\\[lang]\\my file.tsx", "app/%5Blang%5D/my%20file.tsx"),
        ];
        for (raw, expected) in cases {
            assert_eq!(encode_sarif_uri(raw), expected, "raw path: {raw}");
            assert_eq!(
                decode_sarif_uri(expected),
                raw.replace('\\', "/"),
                "round-trip decode: {expected}"
            );
        }
        assert_eq!(decode_sarif_uri("src/a%20b.ts"), "src/a b.ts");
        assert_eq!(decode_sarif_uri("src/a%2520b.ts"), "src/a%20b.ts");
        assert_eq!(decode_sarif_uri("src/100%done.ts"), "src/100%done.ts");
        assert_eq!(normalize_uri("src/space name.ts"), "src/space name.ts");
        assert_eq!(normalize_uri("src/percent%25.ts"), "src/percent%25.ts");
    }
}
