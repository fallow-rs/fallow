//! The `imports.dirs` option of a Nuxt config.

use super::{
    ConfigDirs, PluginResult, config_parser, has_glob_syntax, is_local_path, prefix_with_src_dir,
};

pub(super) fn add_nuxt_import_dirs(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    dirs: &ConfigDirs<'_>,
) {
    for dir in ast.string_array(&["imports", "dirs"]) {
        // Nuxt resolves a relative directory against the source directory.
        let below_src_dir = (!is_local_path(&dir) || dir.starts_with('.'))
            .then(|| imports_dir_pattern(&prefix_with_src_dir(&dirs.own.src_dir, &dir)));
        let normalized = dirs.path(&dir).map(|path| imports_dir_pattern(&path));
        for pattern in below_src_dir.into_iter().chain(normalized) {
            result.push_entry_pattern(pattern);
        }
    }
}

const SCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];

/// The files that a directory option for auto imports selects: the script files
/// that match the value, and those directly in each directory that matches it.
/// For `<dir>/*`, `unimport` 3 loads both, and later versions load only the
/// first group.
pub(in crate::plugins) fn imports_dir_pattern(normalized: &str) -> String {
    let normalized = normalized.trim_end_matches('/');
    let extensions = SCRIPT_EXTENSIONS.join(",");
    if normalized.is_empty() {
        return format!("*.{{{extensions}}}");
    }
    let (parent, name) = normalized
        .rfind('/')
        .map_or(("", normalized), |slash| normalized.split_at(slash + 1));
    if names_files(normalized, name) {
        normalized.to_string()
    } else if has_glob_syntax(name) && name != "**" {
        format!("{parent}{{{name},{name}/*}}.{{{extensions}}}")
    } else {
        format!("{normalized}/*.{{{extensions}}}")
    }
}

fn names_files(value: &str, name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        has_glob_syntax(value) || SCRIPT_EXTENSIONS.contains(&extension)
    })
}

#[cfg(test)]
mod tests {
    use super::imports_dir_pattern;
    use crate::plugins::{CompiledPathRule, PathRule};

    #[test]
    fn an_import_directory_selects_the_files_that_unimport_loads() {
        for (value, loaded, other) in [
            ("app/stores", &["app/stores/a.ts"][..], "app/stores/b/a.ts"),
            ("app/stores.v2", &["app/stores.v2/a.ts"], "app/stores/a.ts"),
            ("app/store.ts", &["app/store.ts"], "app/store.js"),
            (
                "app/stores/**",
                &["app/stores/a.ts", "app/stores/b/c/a.ts"],
                "app/a.ts",
            ),
            (
                "app/stores/*",
                &["app/stores/a.ts", "app/stores/b/a.ts"],
                "app/stores/b/c/a.ts",
            ),
            (
                "app/{use,with}*",
                &["app/useA.ts", "app/withB/a.ts"],
                "app/other/a.ts",
            ),
            (
                "app/stores/*/index.{ts,js}",
                &["app/stores/a/index.ts"],
                "app/stores/a/b.ts",
            ),
        ] {
            let rule = PathRule::new(imports_dir_pattern(value));
            let rule = CompiledPathRule::for_entry_rule(&rule, "test").expect("valid pattern");
            for path in loaded {
                assert!(rule.matches(path), "{value}: {path}");
            }
            assert!(!rule.matches(other), "{value}: {other}");
        }
    }
}
