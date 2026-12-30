//! The packages that `parserOptions` of an ESLint config names.
//!
//! An outer parser such as `vue-eslint-parser` loads `parserOptions.parser` and
//! `parserOptions.templateTokenizer`, and `@babel/eslint-parser` passes
//! `parserOptions.babelOptions` to Babel. An eslintrc file holds
//! `parserOptions` at the top and in `overrides`; a flat config holds it in
//! `languageOptions`.

use oxc_ast::ast::ObjectExpression;

use super::super::config_parser;
use super::flat_compat::collect_strings;
use super::settings::{
    exported_config_objects, map_values, property_values, resolve_eslint_parser_setting_name,
    value_objects,
};

pub(super) fn parser_option_dependencies(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) -> Vec<String> {
    ast.read(|program| {
        let mut dependencies = Vec::new();
        for config in exported_config_objects(program, &["languageOptions", "parserOptions"]) {
            let mut holders = value_objects(&property_values(config, "languageOptions"));
            holders.push(config);
            for holder in holders {
                for options in value_objects(&property_values(holder, "parserOptions")) {
                    add_dependencies(options, &mut dependencies);
                }
            }
        }
        Some(dependencies)
    })
    .unwrap_or_default()
}

fn add_dependencies<'a>(options: &'a ObjectExpression<'a>, dependencies: &mut Vec<String>) {
    // `parser` is one package or a map by `<script lang>`, and
    // `templateTokenizer` is a map by `<template lang>`.
    let mut names = Vec::new();
    for key in ["parser", "templateTokenizer"] {
        for value in property_values(options, key) {
            collect_strings(value, &mut names);
            for by_lang in map_values(value) {
                collect_strings(by_lang, &mut names);
            }
        }
    }
    dependencies.extend(
        names
            .iter()
            .filter_map(|name| resolve_eslint_parser_setting_name(name)),
    );
    for babel in value_objects(&property_values(options, "babelOptions")) {
        dependencies.extend(fallow_extract::collect_babel_options_packages(babel));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;

    fn dependencies(path: &str, source: &str) -> Vec<String> {
        let mut dependencies = super::super::EslintPlugin
            .resolve_fixture(Path::new(path), source, Path::new("/project"))
            .referenced_dependencies;
        dependencies.sort();
        dependencies.dedup();
        dependencies
    }

    #[test]
    fn eslintrc_credits_the_string_parser_of_parser_options() {
        for (path, source) in [
            (
                "eslintConfig.config.json",
                r#"{ "parserOptions": { "parser": "@babel/eslint-parser" } }"#,
            ),
            (
                ".eslintrc.js",
                r#"module.exports = { parserOptions: { parser: "@babel/eslint-parser" } };"#,
            ),
            (
                ".eslintrc.yml",
                "parserOptions:\n  parser: '@babel/eslint-parser'\n",
            ),
            (
                ".eslintrc.js",
                r#"module.exports = {
                    overrides: [
                        { files: ["*.vue"], parserOptions: { parser: "@babel/eslint-parser" } },
                    ],
                };"#,
            ),
        ] {
            assert_eq!(
                dependencies(path, source),
                ["@babel/eslint-parser"],
                "{source}"
            );
        }
    }

    #[test]
    fn parser_map_by_script_lang_credits_each_package() {
        let dependencies = dependencies(
            ".eslintrc.json",
            r#"{
                "parserOptions": {
                    "parser": {
                        "ts": "@typescript-eslint/parser",
                        "js": "espree",
                        "<template>": "./tools/template-parser.js"
                    }
                }
            }"#,
        );
        assert_eq!(dependencies, ["@typescript-eslint/parser", "espree"]);
    }

    #[test]
    fn flat_config_credits_parser_options_of_language_options() {
        let dependencies = dependencies(
            "eslint.config.mjs",
            r#"
            const base = { languageOptions: { parserOptions: { parser: "babel-eslint" } } };
            export default [
                {
                    ...(isLegacy && base),
                    settings: {},
                },
                {
                    languageOptions: {
                        parserOptions: {
                            parser: isTs ? "@typescript-eslint/parser" : "@babel/eslint-parser",
                        },
                    },
                },
            ];
            "#,
        );
        assert_eq!(
            dependencies,
            [
                "@babel/eslint-parser",
                "@typescript-eslint/parser",
                "babel-eslint"
            ]
        );
    }

    #[test]
    fn a_condition_or_a_spread_at_any_level_credits_each_branch() {
        for source in [
            r#"module.exports = { parserOptions: { ecmaVersion: 2022, ...(ts ? { parser: "a" } : { parser: "b" }) } };"#,
            r#"module.exports = { parserOptions: { parser: ts ? { ts: "a" } : "b" } };"#,
            r#"module.exports = { parserOptions: { parser: { js: "a", ...(ts && { ts: "b" }) } } };"#,
            r#"module.exports = { parserOptions: ts ? { parser: "a" } : { parser: "b" } };"#,
            r#"export default [{ languageOptions: ts ? { parserOptions: { parser: "a" } } : { parserOptions: { parser: "b" } } }];"#,
        ] {
            let path = if source.starts_with("export") {
                "eslint.config.mjs"
            } else {
                ".eslintrc.js"
            };
            assert_eq!(dependencies(path, source), ["a", "b"], "{source}");
        }
        assert_eq!(
            dependencies(
                ".eslintrc.js",
                r#"module.exports = { parserOptions: { babelOptions: env
                    ? { presets: ["@babel/preset-react"] }
                    : { presets: ["@babel/preset-env"] } } };"#,
            ),
            ["@babel/preset-env", "@babel/preset-react"],
        );
    }

    #[test]
    fn a_later_property_replaces_the_parser_of_an_earlier_spread() {
        for (path, source) in [
            (
                ".eslintrc.js",
                r#"module.exports = {
                    ...(isOld && { root: true, parserOptions: { parser: "old" } }),
                    parserOptions: { parser: "new" },
                };"#,
            ),
            (
                ".eslintrc.js",
                r#"module.exports = { parserOptions: {
                    ...(isOld && { parser: "old" }),
                    parser: "new",
                } };"#,
            ),
            (
                "eslint.config.mjs",
                r#"export default [{
                    ...(isOld && { languageOptions: { parserOptions: { parser: "old" } } }),
                    languageOptions: { parserOptions: { parser: "new" } },
                }];"#,
            ),
        ] {
            assert_eq!(dependencies(path, source), ["new"], "{source}");
        }
    }

    #[test]
    fn a_later_property_keeps_the_overrides_of_an_earlier_spread() {
        let base = r#"{ parserOptions: { parser: "old" }, overrides: [
            { files: ["*.vue"], parserOptions: { parser: "vue-parser" } },
        ] }"#;
        for spread in [
            format!("const base = {base}; module.exports = {{ ...base,"),
            format!("module.exports = {{ ...(isVue ? {base} : {{}}),"),
        ] {
            let source = format!("{spread} parserOptions: {{ parser: \"new\" }} }};");
            assert_eq!(
                dependencies(".eslintrc.js", &source),
                ["new", "vue-parser"],
                "{source}"
            );
        }
    }

    #[test]
    fn later_overrides_replace_the_overrides_of_an_earlier_spread() {
        let source = r#"module.exports = {
            ...(isOld && { overrides: [{ parserOptions: { parser: "old" } }] }),
            parserOptions: { parser: (isVue && "vue-parser") || "new" },
            overrides: [],
        };"#;
        assert_eq!(dependencies(".eslintrc.js", source), ["new", "vue-parser"]);
    }

    #[test]
    fn template_tokenizers_of_parser_options_are_credited() {
        let dependencies = dependencies(
            ".eslintrc.json",
            r#"{ "parserOptions": { "templateTokenizer": {
                "pug": "vue-eslint-parser-template-tokenizer-pug"
            } } }"#,
        );
        assert_eq!(dependencies, ["vue-eslint-parser-template-tokenizer-pug"]);
    }

    #[test]
    fn babel_options_of_parser_options_credit_presets_and_plugins() {
        for (path, source) in [
            (
                ".eslintrc.json",
                r#"{ "parserOptions": { "babelOptions": {
                    "presets": ["@babel/preset-react"],
                    "plugins": [["@babel/plugin-proposal-decorators", { "legacy": true }]]
                } } }"#,
            ),
            (
                "eslint.config.mjs",
                r#"export default [{ languageOptions: { parserOptions: { babelOptions: {
                    presets: ["@babel/preset-react"],
                    plugins: [["@babel/plugin-proposal-decorators", { legacy: true }]],
                } } } }];"#,
            ),
        ] {
            assert_eq!(
                dependencies(path, source),
                ["@babel/plugin-proposal-decorators", "@babel/preset-react"],
                "{source}"
            );
        }
    }

    #[test]
    fn parser_options_without_a_package_name_credit_nothing() {
        for source in [
            r#"module.exports = { parserOptions: { parser: false, sourceType: "module" } };"#,
            r#"module.exports = { parserOptions: { parser: "./parser.js" } };"#,
            r#"module.exports = { parserOptions: { babelOptions: { presets: ["./preset.js"] } } };"#,
            r#"module.exports = { rules: { parser: "a", babelOptions: { presets: ["b"] } } };"#,
            r#"module.exports = { parser: undefined, babelOptions: { presets: ["c"] } };"#,
        ] {
            let dependencies = dependencies(".eslintrc.js", source);
            assert!(dependencies.is_empty(), "{source}: {dependencies:?}");
        }
    }
}
