//! Files that the `@nuxtjs/i18n` module loads by convention.
//!
//! The module reads `i18n.config.*`, the locale files and the locale detector
//! from the `i18n/` directory. The options `restructureDir`, `langDir`,
//! `vueI18n` and `experimental.localeDetector` move them.

use std::path::Path;

use super::{
    PluginResult, SCRIPT_ENTRY_GLOB, add_default_used_export, config_parser, prefix_with_src_dir,
    script_entry_pattern,
};

const I18N_MODULE: &str = "@nuxtjs/i18n";
const DEFAULT_I18N_DIR: &str = "i18n";
const DEFAULT_LOCALES_DIR: &str = "locales";

/// Add the i18n files of the app in `app_dir` and of each local layer.
pub(super) fn add_i18n_entries(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    modules: &[String],
    app_dir: &Path,
    layers: &[&str],
) {
    if !modules.iter().any(|module| module == I18N_MODULE) {
        return;
    }
    let option = |path: &[&str]| ast.string(path);
    let i18n_dir =
        option(&["i18n", "restructureDir"]).unwrap_or_else(|| DEFAULT_I18N_DIR.to_string());
    let locales_dir =
        option(&["i18n", "langDir"]).unwrap_or_else(|| DEFAULT_LOCALES_DIR.to_string());
    let config = option(&["i18n", "vueI18n"]).unwrap_or_else(|| "i18n.config".to_string());
    let detector = option(&["i18n", "experimental", "localeDetector"])
        .unwrap_or_else(|| "localeDetector".to_string());
    let files = [
        format!(
            "{}/**/*.{{{SCRIPT_ENTRY_GLOB}}}",
            locales_dir.trim_end_matches('/')
        ),
        script_entry_pattern(&config),
        script_entry_pattern(&detector),
    ];

    for layer in std::iter::once(app_dir).chain(layers.iter().map(Path::new)) {
        // Version 8 of the module resolves the same options against the
        // project directory.
        for base in [layer.join(&i18n_dir), layer.to_path_buf()] {
            let is_i18n_dir = base != layer;
            for file in &files {
                let is_default_locales = file.starts_with(DEFAULT_LOCALES_DIR);
                if !is_i18n_dir && is_default_locales {
                    continue;
                }
                let pattern = prefix_with_src_dir(&base, file);
                add_default_used_export(result, &pattern);
                result.push_entry_pattern(pattern);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;

    fn patterns(source: &str) -> Vec<String> {
        super::super::NuxtPlugin
            .resolve_fixture(
                Path::new("/project/nuxt.config.ts"),
                source,
                Path::new("/project"),
            )
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .filter(|pattern| pattern.contains("i18n") || pattern.contains("lang"))
            .collect()
    }

    #[test]
    fn i18n_module_credits_the_convention_files() {
        assert_eq!(
            patterns(r#"export default defineNuxtConfig({ modules: ["@nuxtjs/i18n"] });"#),
            [
                "i18n/locales/**/*.{ts,js,mts,cts,mjs,cjs}",
                "i18n/i18n.config.{ts,js,mts,cts,mjs,cjs}",
                "i18n/localeDetector.{ts,js,mts,cts,mjs,cjs}",
                "i18n.config.{ts,js,mts,cts,mjs,cjs}",
            ]
        );
    }

    #[test]
    fn i18n_options_move_the_files() {
        let patterns = patterns(
            r#"export default defineNuxtConfig({
                modules: ["@nuxtjs/i18n"],
                i18n: { langDir: "lang/", vueI18n: "./i18n.options.ts" },
            });"#,
        );
        for pattern in [
            "i18n/lang/**/*.{ts,js,mts,cts,mjs,cjs}",
            "i18n/i18n.options.ts",
        ] {
            assert!(patterns.iter().any(|item| item == pattern), "{patterns:?}");
        }
    }

    #[test]
    fn i18n_files_get_no_credit_without_the_module() {
        assert!(patterns("export default defineNuxtConfig({ modules: [] });").is_empty());
    }
}
