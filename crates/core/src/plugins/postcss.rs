//! `PostCSS` plugin.
//!
//! Detects `PostCSS` projects and marks config files as always used.
//! Parses config to extract plugin dependencies from object keys, `require()` calls,
//! and string array forms.
//!
//! A bundler such as Next.js loads `postcss.config.*` with its own copy of
//! `PostCSS`, so a project can have the config file without a declared `postcss`
//! package. The config file alone also activates the plugin.

use crate::plugins::config_parser::ParsedConfigAst;
use std::path::Path;

use super::config_modules::{config_dir, credit_module, read_data_config};
use super::registry::find_config_file;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["postcss"];

/// Script configs, which export the config object as `default`.
const JS_CONFIG_PATTERNS: &[&str] = &[
    "postcss.config.{ts,cts,mts,js,cjs,mjs}",
    ".postcssrc.{ts,cts,mts,js,cjs,mjs}",
];

/// The script configs plus the data-only rc files. `.postcssrc` has no
/// extension and is parsed as YAML by `postcss-load-config`, which also covers
/// JSON content.
const CONFIG_PATTERNS: &[&str] = &[
    "postcss.config.{ts,cts,mts,js,cjs,mjs}",
    ".postcssrc.{ts,cts,mts,js,cjs,mjs}",
    ".postcssrc",
    ".postcssrc.{json,yaml,yml}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const CONFIG_EXPORTS: &[&str] = &["default"];

const TOOLING_DEPENDENCIES: &[&str] = &["postcss", "postcss-cli"];

/// Built-in plugin for `PostCSS` configs.
pub struct PostCssPlugin;

impl Plugin for PostCssPlugin {
    fn name(&self) -> &'static str {
        "postcss"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        deps.iter()
            .any(|dep| ENABLERS.iter().any(|enabler| dep == enabler))
            || find_config_file(CONFIG_PATTERNS.iter().copied(), &[root]).is_some()
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        JS_CONFIG_PATTERNS
            .iter()
            .map(|pattern| (*pattern, CONFIG_EXPORTS))
            .collect()
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("postcss")
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);

        let modules = read_data_config(ast, |ast| {
            let mut found = Vec::new();
            for key in ["parser", "syntax", "stringifier"] {
                if let Some(module) = ast.string(&[key]) {
                    found.push(module);
                }
            }
            found.extend(ast.object_keys(&["plugins"]));
            found.extend(ast.require_strings("plugins"));
            found.extend(ast.shallow_strings("plugins"));
            found
        });

        for module in modules {
            credit_module(&mut result, dir, &module);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(file: &str, source: &str) -> Vec<String> {
        PostCssPlugin
            .resolve_fixture(
                std::path::Path::new("/project").join(file).as_path(),
                source,
                std::path::Path::new("/project"),
            )
            .referenced_dependencies
    }

    #[test]
    fn used_exports_only_covers_script_configs() {
        let exports = PostCssPlugin.used_exports();
        assert_eq!(
            exports,
            vec![
                ("postcss.config.{ts,cts,mts,js,cjs,mjs}", &["default"][..]),
                (".postcssrc.{ts,cts,mts,js,cjs,mjs}", &["default"][..]),
            ]
        );
    }

    #[test]
    fn postcssrc_json_credits_plugins() {
        let deps = resolve(
            ".postcssrc.json",
            r#"{"plugins": {"postcss-preset-env": {}}}"#,
        );
        assert!(deps.contains(&"postcss-preset-env".to_string()));
    }

    #[test]
    fn extensionless_postcssrc_is_yaml_or_json() {
        let yaml = resolve(".postcssrc", "plugins:\n  postcss-nested: {}\n");
        assert!(yaml.contains(&"postcss-nested".to_string()));
        let json = resolve(".postcssrc", r#"{"plugins":{"postcss-preset-env":{}}}"#);
        assert!(json.contains(&"postcss-preset-env".to_string()));
        for file in [".postcssrc.yaml", ".postcssrc.yml"] {
            let deps = resolve(file, "plugins:\n  - autoprefixer\n");
            assert!(deps.contains(&"autoprefixer".to_string()), "{file}");
        }
    }

    #[test]
    fn postcssrc_js_credits_plugins() {
        let deps = resolve(
            ".postcssrc.js",
            "module.exports = { plugins: { autoprefixer: {} } };",
        );
        assert!(deps.contains(&"autoprefixer".to_string()));
    }

    #[test]
    fn malformed_yaml_rc_is_empty() {
        assert!(resolve(".postcssrc", "plugins: [unclosed").is_empty());
    }

    #[test]
    fn resolve_config_string_array_plugins() {
        let source = r#"
            module.exports = {
                plugins: ["autoprefixer", ["postcss-preset-env", { stage: 3 }]]
            };
        "#;
        let plugin = PostCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("postcss.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"autoprefixer".to_string()));
        assert!(deps.contains(&"postcss-preset-env".to_string()));
    }

    #[test]
    fn resolve_config_object_and_require() {
        let source = r"
            module.exports = {
                plugins: {
                    autoprefixer: {},
                    tailwindcss: {}
                }
            };
        ";
        let plugin = PostCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("postcss.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"autoprefixer".to_string()));
        assert!(deps.contains(&"tailwindcss".to_string()));
    }

    #[test]
    fn config_file_enables_plugin_without_postcss_dependency() {
        let _scope = crate::discover::project_read::ListingScope::open();
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = PostCssPlugin;
        assert!(!plugin.is_enabled_with_deps(&["next".to_string()], dir.path()));
        assert!(plugin.is_enabled_with_deps(&["postcss".to_string()], dir.path()));

        let config_dir = tempfile::tempdir().expect("config dir");
        std::fs::write(
            config_dir.path().join("postcss.config.mjs"),
            "export default {};\n",
        )
        .expect("write");
        assert!(plugin.is_enabled_with_deps(&["next".to_string()], config_dir.path()));
    }

    #[test]
    fn credits_parser_syntax_stringifier_and_local_plugin_file() {
        let result = PostCssPlugin.resolve_fixture(
            Path::new("/project/postcss.config.js"),
            "module.exports = { parser: 'postcss-scss', syntax: 'postcss-sugarss', stringifier: 'midas', plugins: { autoprefixer: {}, './css/plugin.js': {} } };",
            Path::new("/project"),
        );
        for dep in ["postcss-scss", "postcss-sugarss", "midas", "autoprefixer"] {
            assert!(
                result.referenced_dependencies.contains(&dep.to_string()),
                "missing {dep}: {:?}",
                result.referenced_dependencies
            );
        }
        assert_eq!(result.setup_files, [Path::new("/project/css/plugin.js")]);
    }
}
