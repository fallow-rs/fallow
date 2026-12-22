//! The `imports.dirs` option of a Nuxt config.

use std::path::Path;

use super::{
    PluginResult, config_parser, has_glob_syntax, is_local_path, normalize_nuxt_path,
    prefix_with_src_dir,
};

pub(super) fn add_nuxt_import_dirs(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    src_dir: &Path,
) {
    let config_path = ast.path;
    for dir in ast.string_array(&["imports", "dirs"]) {
        // Nuxt resolves a relative directory against the source directory.
        let below_src_dir = (!is_local_path(&dir) || dir.starts_with('.'))
            .then(|| imports_dir_pattern(&prefix_with_src_dir(src_dir, &dir)));
        let normalized = normalize_nuxt_path(&dir, config_path, root, src_dir)
            .map(|normalized| imports_dir_pattern(&normalized));
        for pattern in below_src_dir.iter().chain(&normalized) {
            result.push_entry_pattern(pattern.clone());
        }
    }
}

pub(super) fn imports_dir_pattern(normalized: &str) -> String {
    let normalized = normalized.trim_end_matches('/');
    if normalized.is_empty() {
        return "*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}".to_string();
    }

    if has_glob_syntax(normalized) {
        if path_looks_like_file_pattern(normalized) {
            normalized.to_string()
        } else {
            format!("{normalized}/*.{{ts,tsx,js,jsx,mts,cts,mjs,cjs}}")
        }
    } else {
        format!("{normalized}/*.{{ts,tsx,js,jsx,mts,cts,mjs,cjs}}")
    }
}

fn path_looks_like_file_pattern(pattern: &str) -> bool {
    pattern
        .rsplit('/')
        .next()
        .is_some_and(|segment| segment.contains('.'))
}
