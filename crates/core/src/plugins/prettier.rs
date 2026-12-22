//! Prettier plugin.
//!
//! Detects Prettier projects and marks config files as always used.
//! Parses prettier config to extract plugins as referenced dependencies.

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["prettier"];

const CONFIG_PATTERNS: &[&str] = &[
    ".prettierrc",
    ".prettierrc.{json,json5,yml,yaml,toml,js,cjs,mjs,ts,cts,mts}",
    "prettier.config.{js,cjs,mjs,ts,cts,mts}",
];

const ALWAYS_USED: &[&str] = &[
    ".prettierrc",
    ".prettierrc.{json,json5,yml,yaml,toml,js,cjs,mjs,ts,cts,mts}",
    "prettier.config.{js,cjs,mjs,ts,cts,mts}",
    ".prettierignore",
];

const TOOLING_DEPENDENCIES: &[&str] = &["prettier"];

/// Data-format prettier config flavors that carry a top-level `plugins` array.
#[derive(Clone, Copy)]
enum DataFormat {
    Yaml,
    Toml,
}

/// Extract the `plugins` of a YAML or TOML prettier config and of each entry in
/// `overrides`. Returns an empty vec on parse failure or when no `plugins` is a
/// string array, so a malformed config never panics analysis.
fn extract_data_format_plugins(format: DataFormat, source: &str) -> Vec<String> {
    match format {
        DataFormat::Yaml => fallow_config::yaml::parse(source).map_or_else(
            |_| Vec::new(),
            |document| {
                let root = document.root();
                let overrides = root.get("overrides").and_then(|node| node.as_sequence());
                std::iter::once(root)
                    .chain(
                        overrides
                            .into_iter()
                            .flatten()
                            .filter_map(|entry| entry.get("options")),
                    )
                    .filter_map(|options| options.get("plugins")?.as_sequence())
                    .flatten()
                    .filter_map(|plugin| plugin.as_str().map(str::to_string))
                    .collect()
            },
        ),
        DataFormat::Toml => fallow_config::toml_input::from_str::<toml::Value>(source).map_or_else(
            |_| Vec::new(),
            |root| {
                let overrides = root.get("overrides").and_then(toml::Value::as_array);
                std::iter::once(&root)
                    .chain(
                        overrides
                            .into_iter()
                            .flatten()
                            .filter_map(|entry| entry.get("options")),
                    )
                    .filter_map(|options| options.get("plugins")?.as_array())
                    .flatten()
                    .filter_map(|plugin| plugin.as_str().map(str::to_string))
                    .collect()
            },
        ),
    }
}

define_plugin! {
    struct PrettierPlugin => "prettier",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "prettier",
    script_config_binaries: &["prettier"],
    resolve_config(ast, _root) {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = PluginResult::default();

        if let Some(ext) = config_path.extension().and_then(|e| e.to_str()) {
            match ext {
                "yml" | "yaml" => {
                    for plugin in extract_data_format_plugins(DataFormat::Yaml, source) {
                        result
                            .referenced_dependencies
                            .push(crate::resolve::extract_package_name(&plugin));
                    }
                    return result;
                }
                "toml" => {
                    for plugin in extract_data_format_plugins(DataFormat::Toml, source) {
                        result
                            .referenced_dependencies
                            .push(crate::resolve::extract_package_name(&plugin));
                    }
                    return result;
                }
                _ => {}
            }
        }

        // Prettier reads a `.prettierrc` file without an extension as YAML,
        // which also covers JSON. A string names a shared config package.
        if config_path.extension().is_none() {
            if let Some(config_package) = fallow_config::yaml::parse(source)
                .ok()
                .and_then(|document| document.root().as_str().map(str::to_owned))
            {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(&config_package));
                return result;
            }
            for plugin in extract_data_format_plugins(DataFormat::Yaml, source) {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(&plugin));
            }
            return result;
        }

        let is_json = config_path.extension().is_some_and(|ext| ext == "json");
        if is_json
            && let Ok(serde_json::Value::String(config_package)) =
                serde_json::from_str::<serde_json::Value>(source)
        {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&config_package));
            return result;
        }

        let imports = ast.imports();
        for imp in &imports {
            let dep = crate::resolve::extract_package_name(imp);
            result.referenced_dependencies.push(dep);
        }

        let plugins = ast
            .shallow_strings("plugins")
            .into_iter()
            .chain(ast.array_nested_string_or_array(&["overrides"], &["options", "plugins"]));
        for plugin in plugins {

            let dep = crate::resolve::extract_package_name(&plugin);
            result.referenced_dependencies.push(dep);
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn extensionless_prettierrc_reads_yaml() {
        let result = PrettierPlugin.resolve_fixture(
            Path::new(".prettierrc"),
            "plugins:\n  - prettier-plugin-yaml-form\n",
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            vec!["prettier-plugin-yaml-form"]
        );
    }

    #[test]
    fn override_plugins_are_credited_in_each_format() {
        for (file, source) in [
            (
                ".prettierrc",
                r#"{"overrides":[{"files":"*.astro","options":{"plugins":["prettier-plugin-astro"]}}]}"#,
            ),
            (
                ".prettierrc.json",
                r#"{"overrides":[{"files":"*.astro","options":{"plugins":["prettier-plugin-astro"]}}]}"#,
            ),
            (
                ".prettierrc.yaml",
                "overrides:\n  - files: '*.astro'\n    options:\n      plugins: [prettier-plugin-astro]\n",
            ),
            (
                ".prettierrc.toml",
                "[[overrides]]\nfiles = '*.astro'\n[overrides.options]\nplugins = ['prettier-plugin-astro']\n",
            ),
            (
                "prettier.config.js",
                "export default { overrides: [{ files: '*.astro', options: { plugins: ['prettier-plugin-astro'] } }] };",
            ),
        ] {
            let result =
                PrettierPlugin.resolve_fixture(Path::new(file), source, Path::new("/project"));
            assert_eq!(
                result.referenced_dependencies,
                ["prettier-plugin-astro"],
                "{file}"
            );
        }
    }

    #[test]
    fn config_patterns_match_mts_configs() {
        let matchers: Vec<globset::GlobMatcher> = PrettierPlugin
            .config_patterns()
            .iter()
            .map(|pattern| {
                globset::Glob::new(pattern)
                    .expect("valid pattern")
                    .compile_matcher()
            })
            .collect();
        for file in ["prettier.config.mts", ".prettierrc.mts"] {
            assert!(matchers.iter().any(|m| m.is_match(file)), "{file}");
        }
    }

    #[test]
    fn resolve_config_json_plugins() {
        let source = r#"{"plugins": ["prettier-plugin-svelte", "prettier-plugin-tailwindcss"]}"#;
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc"), source, Path::new("/project"));

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"prettier-plugin-svelte".to_string()));
        assert!(deps.contains(&"prettier-plugin-tailwindcss".to_string()));
    }

    #[test]
    fn resolve_config_js_plugins() {
        let source = r#"
            export default {
                plugins: ["prettier-plugin-svelte"]
            };
        "#;
        let plugin = PrettierPlugin;
        let result = plugin.resolve_fixture(
            Path::new("prettier.config.js"),
            source,
            Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"prettier-plugin-svelte".to_string())
        );
    }

    #[test]
    fn resolve_config_empty() {
        let source = r#"{"singleQuote": true}"#;
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc"), source, Path::new("/project"));

        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_package_json_string_config() {
        let source = r#""@scope/prettier-config""#;
        let plugin = PrettierPlugin;
        let result = plugin.resolve_fixture(
            Path::new("prettier.config.json"),
            source,
            Path::new("/project"),
        );

        assert_eq!(
            result.referenced_dependencies,
            vec!["@scope/prettier-config".to_string()]
        );
    }

    #[test]
    fn resolve_config_yaml_plugins() {
        let source = "plugins:\n  - prettier-plugin-svelte\n  - prettier-plugin-tailwindcss\n";
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc.yaml"), source, Path::new("/project"));

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"prettier-plugin-svelte".to_string()));
        assert!(deps.contains(&"prettier-plugin-tailwindcss".to_string()));
    }

    #[test]
    fn resolve_config_toml_plugins() {
        let source = "plugins = [\"prettier-plugin-tailwindcss\", \"@ianvs/prettier-plugin-sort-imports\"]\n";
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc.toml"), source, Path::new("/project"));

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"prettier-plugin-tailwindcss".to_string()));
        assert!(deps.contains(&"@ianvs/prettier-plugin-sort-imports".to_string()));
    }

    #[test]
    fn resolve_config_yaml_no_plugins_is_empty() {
        let source = "singleQuote: true\nsemi: false\n";
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc.yaml"), source, Path::new("/project"));

        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_malformed_yaml_does_not_panic() {
        let source = "plugins: [unterminated\n";
        let plugin = PrettierPlugin;
        let result =
            plugin.resolve_fixture(Path::new(".prettierrc.yaml"), source, Path::new("/project"));

        assert!(result.referenced_dependencies.is_empty());
    }
}
