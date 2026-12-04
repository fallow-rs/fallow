//! Shared JSON path post-processing for output contracts.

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
struct RootPrefix<'a> {
    raw: &'a str,
    normalized: String,
    finder: Finder<'static>,
}

impl<'a> RootPrefix<'a> {
    fn new(raw: &'a str) -> Self {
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
const VERBATIM_KEY: &str = "request_outcomes";

fn strip_root_prefix_from_string(value: &mut String, prefix: &RootPrefix<'_>) {
    if let Some(rest) = value.strip_prefix(prefix.raw) {
        *value = rest.to_string();
        return;
    }

    // A JSON path keeps the brackets of a route such as `app/[id]/page.tsx`,
    // so only the separators change here, not the URI escapes.
    if !value.contains('\\') {
        // The value is its own normalized form, so it needs no copy.
        if let Some(rest) = value.strip_prefix(prefix.normalized.as_str()) {
            *value = rest.to_string();
        } else if let Some(stripped) = strip_embedded_root_prefixes(value, prefix) {
            *value = stripped;
        }
        return;
    }
    let normalized = value.replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix(prefix.normalized.as_str()) {
        *value = rest.to_string();
    } else if let Some(stripped) = strip_embedded_root_prefixes(&normalized, prefix) {
        *value = stripped;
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

/// The filesystem path of a [`normalize_uri`] path: the brackets decoded.
///
/// [`normalize_uri`] does not escape `%`, so a file name that holds a
/// literal `%5B` or `%5D` does not round-trip. Such names are rare.
///
/// A diff and a review comment name the file as git does, so a CI issue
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
    fn normalizes_windows_separators_before_stripping() {
        let mut value = json!("C:\\repo\\src\\index.ts");

        strip_root_prefix(&mut value, "C:/repo/");

        assert_eq!(value, json!("src/index.ts"));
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
    fn leaves_non_matching_strings_unchanged() {
        let mut value = json!("src/index.ts");

        strip_root_prefix(&mut value, "/project/");

        assert_eq!(value, json!("src/index.ts"));
    }

    #[test]
    fn normalize_uri_rewrites_backslashes_and_brackets() {
        assert_eq!(
            normalize_uri("app\\[lang]\\posts\\[id].tsx"),
            "app/%5Blang%5D/posts/%5Bid%5D.tsx"
        );
    }
}
