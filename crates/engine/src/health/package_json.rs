//! Package.json probes used by health CSS analytics.

use std::path::Path;

use fallow_config::ResolvedConfig;
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_bounded};
use rustc_hash::FxHashSet;

/// Returns `true` when the project's root `package.json` declares a Tailwind
/// dependency (`tailwindcss` or any `@tailwindcss/*`).
pub(super) fn project_uses_tailwind(root: &Path) -> bool {
    root_declares(root, |name| {
        name == "tailwindcss" || name.starts_with("@tailwindcss/")
    })
}

/// Returns `true` when the project's root `package.json` declares the Nuxt
/// module that loads a Tailwind config by its file name.
pub(super) fn project_uses_nuxt_tailwind(root: &Path) -> bool {
    root_declares(root, |name| name == "@nuxtjs/tailwindcss")
}

fn root_declares(root: &Path, is_wanted: impl Fn(&str) -> bool) -> bool {
    let Some(json) = root_package_json(root) else {
        return false;
    };
    [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ]
    .iter()
    .filter_map(|key| json.get(key)?.as_object())
    .any(|deps| deps.keys().any(|name| is_wanted(name)))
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

fn root_package_json(root: &Path) -> Option<serde_json::Value> {
    let text = read_to_string_bounded(&root.join("package.json"), DEFAULT_MAX_READ_BYTES).ok()?;
    serde_json::from_str(&text).ok()
}
