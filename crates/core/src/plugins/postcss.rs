//! `PostCSS` plugin.
//!
//! Detects `PostCSS` projects and marks config files as always used.
//! Parses config to extract plugin dependencies from object keys, `require()` calls,
//! and string array forms.
//!
//! A bundler such as Next.js loads `postcss.config.*` with its own copy of
//! `PostCSS`, so a project can have the config file without a declared `postcss`
//! package. The config file alone also activates the plugin.

use std::path::Path;

use super::config_parser;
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

    fn resolve_config(&self, config_path: &Path, source: &str, _root: &Path) -> PluginResult {
        let extension = config_path.extension().and_then(|ext| ext.to_str());
        let is_extensionless_rc = config_path
            .file_name()
            .is_some_and(|name| name == ".postcssrc");
        if is_extensionless_rc || matches!(extension, Some("yaml" | "yml")) {
            return resolve_yaml_config(source);
        }
        let (parse_source, parse_path) = if extension == Some("json") {
            (
                config_parser::wrap_json_as_expression(source),
                config_path.with_extension("js"),
            )
        } else {
            (source.to_string(), config_path.to_path_buf())
        };
        config_parser::with_config_ast(&parse_source, &parse_path, |ast| {
            let mut result = PluginResult::default();

            let imports = ast.imports();
            for imp in &imports {
                let dep = crate::resolve::extract_package_name(imp);
                result.referenced_dependencies.push(dep);
            }

            let plugin_keys = ast.object_keys(&["plugins"]);
            for key in &plugin_keys {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(key));
            }

            let require_deps = ast.require_strings("plugins");
            for dep in &require_deps {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(dep));
            }

            let plugin_strings = ast.shallow_strings("plugins");
            for plugin in &plugin_strings {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(plugin));
            }

            result
        })
        .unwrap_or_default()
    }
}

/// Credit plugin names from the `plugins` key of a YAML (or JSON) rc file.
fn resolve_yaml_config(source: &str) -> PluginResult {
    let mut result = PluginResult::default();
    let Ok(document) = fallow_config::yaml::parse(source) else {
        return result;
    };
    let Some(plugins) = document.root().get("plugins") else {
        return result;
    };
    let names: Vec<&str> = if let Some(mapping) = plugins.as_mapping() {
        mapping.str_keys().collect()
    } else if let Some(items) = plugins.as_sequence() {
        items.filter_map(|item| item.as_str()).collect()
    } else {
        Vec::new()
    };
    result
        .referenced_dependencies
        .extend(names.into_iter().map(crate::resolve::extract_package_name));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(file: &str, source: &str) -> Vec<String> {
        PostCssPlugin
            .resolve_config(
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
        let result = plugin.resolve_config(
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
        let result = plugin.resolve_config(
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
}
