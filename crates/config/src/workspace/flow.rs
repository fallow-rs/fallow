use std::io::Read as _;
use std::path::Path;

/// Check whether the project root declares Flow configuration or Flow packages.
pub(super) fn project_uses_flow(root: &Path) -> bool {
    if root.join(".flowconfig").is_file() {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    const FLOW_PACKAGES: &[&str] = &[
        "@babel/plugin-transform-flow-strip-types",
        "@babel/preset-flow",
        "babel-preset-flow",
        "flow-bin",
        "flow-remove-types",
    ];
    for section in ["dependencies", "devDependencies", "peerDependencies"] {
        if let Some(deps) = manifest.get(section).and_then(serde_json::Value::as_object)
            && FLOW_PACKAGES.iter().any(|pkg| deps.contains_key(*pkg))
        {
            return true;
        }
    }
    false
}

/// Check whether a degraded JavaScript file uses Flow syntax.
pub(super) fn is_flow_source_file(path: &Path, project_flow: bool) -> bool {
    let is_js_ext = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| matches!(ext, "js" | "jsx" | "mjs" | "cjs"));
    if !is_js_ext {
        return false;
    }
    if project_flow {
        return true;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    // Read raw bytes instead of `read_to_string` so a multibyte UTF-8 sequence
    // split across the 4096-byte boundary does not drop the header check.
    let mut bytes = Vec::with_capacity(4096);
    let _ = file.take(4096).read_to_end(&mut bytes);
    let header = String::from_utf8_lossy(&bytes);
    has_flow_pragma(&header)
}

/// Check whether the leading comments of `source` contain a `@flow` pragma.
fn has_flow_pragma(source: &str) -> bool {
    let mut rest = source.trim_start_matches('\u{feff}');
    if let Some(after_shebang) = rest.strip_prefix("#!") {
        rest = after_shebang
            .find('\n')
            .map_or("", |idx| &after_shebang[idx + 1..]);
    }
    loop {
        rest = rest.trim_start();
        if let Some(after_line) = rest.strip_prefix("//") {
            let (comment, tail) = after_line.find('\n').map_or((after_line, ""), |idx| {
                (&after_line[..idx], &after_line[idx + 1..])
            });
            if contains_flow_token(comment) {
                return true;
            }
            rest = tail;
        } else if let Some(after_open) = rest.strip_prefix("/*") {
            let Some(end) = after_open.find("*/") else {
                return contains_flow_token(after_open);
            };
            if contains_flow_token(&after_open[..end]) {
                return true;
            }
            rest = &after_open[end + 2..];
        } else {
            return false;
        }
    }
}

fn contains_flow_token(comment: &str) -> bool {
    let bytes = comment.as_bytes();
    let mut pos = 0;
    while let Some(rel) = comment[pos..].find("@flow") {
        let start = pos + rel;
        let end = start + "@flow".len();
        let before_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len()
            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-');
        if before_ok && after_ok {
            return true;
        }
        pos = end;
    }
    false
}
