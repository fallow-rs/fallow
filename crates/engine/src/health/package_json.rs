//! Package.json probes used by health CSS analytics.

use std::path::Path;

use fallow_config::ResolvedConfig;
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_bounded};
use rustc_hash::FxHashSet;

/// Returns `true` when the project's root `package.json` declares a Tailwind
/// dependency (`tailwindcss` or any `@tailwindcss/*`).
pub(super) fn project_uses_tailwind(root: &Path) -> bool {
    let Some(json) = root_package_json(root) else {
        return false;
    };
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .any(|key| {
            json.get(key)
                .and_then(serde_json::Value::as_object)
                .is_some_and(|deps| {
                    deps.keys()
                        .any(|k| k == "tailwindcss" || k.starts_with("@tailwindcss/"))
                })
        })
}

/// Project-root-relative CSS/SCSS paths published as package entry surfaces.
pub(super) fn published_css_paths(config: &ResolvedConfig) -> FxHashSet<String> {
    let mut published = FxHashSet::default();
    let Some(json) = root_package_json(&config.root) else {
        return published;
    };
    let normalize = |s: &str| s.trim_start_matches("./").replace('\\', "/");
    let is_css = |s: &str| {
        matches!(
            Path::new(s)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("css" | "scss")
        )
    };
    for key in ["style", "main", "sass", "module"] {
        if let Some(s) = json.get(key).and_then(serde_json::Value::as_str)
            && is_css(s)
        {
            published.insert(normalize(s));
        }
    }
    let mut stack = vec![
        json.get("exports")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    ];
    while let Some(node) = stack.pop() {
        match node {
            serde_json::Value::String(s) if is_css(&s) => {
                published.insert(normalize(&s));
            }
            serde_json::Value::Array(items) => stack.extend(items),
            serde_json::Value::Object(map) => stack.extend(map.into_values()),
            _ => {}
        }
    }
    published
}

/// True when a theme token can have a reader that Fallow does not see: a
/// stylesheet has one, or a root `tailwind.config.*` lists plugins.
pub(super) fn project_uses_tailwind_plugin(has_opaque_theme_reader: bool, root: &Path) -> bool {
    if has_opaque_theme_reader {
        return true;
    }
    for name in [
        "tailwind.config.js",
        "tailwind.config.ts",
        "tailwind.config.mjs",
        "tailwind.config.cjs",
        "tailwind.config.mts",
        "tailwind.config.cts",
    ] {
        match read_to_string_bounded(&root.join(name), DEFAULT_MAX_READ_BYTES) {
            Ok(text) if text_has_nonempty_plugins_array(&text) => return true,
            // A config that exists but cannot be read can declare a plugin.
            Err(refusal) if !refusal.is_not_found() => return true,
            _ => {}
        }
    }
    false
}

fn root_package_json(root: &Path) -> Option<serde_json::Value> {
    let text = read_to_string_bounded(&root.join("package.json"), DEFAULT_MAX_READ_BYTES).ok()?;
    serde_json::from_str(&text).ok()
}

/// True when a `tailwind.config.*` text declares a non-empty `plugins` array.
fn text_has_nonempty_plugins_array(text: &str) -> bool {
    let bytes = text.as_bytes();
    let skip_ws = |mut k: usize| {
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        k
    };
    let mut from = 0;
    while let Some(rel) = text[from..].find("plugins") {
        let mut k = skip_ws(from + rel + "plugins".len());
        if k < bytes.len() && bytes[k] == b':' {
            k = skip_ws(k + 1);
            if k < bytes.len() && bytes[k] == b'[' {
                k = skip_ws(k + 1);
                if k < bytes.len() && bytes[k] != b']' {
                    return true;
                }
            }
        }
        from += rel + "plugins".len();
    }
    false
}
